//! The supervisor of the workers (docs/specs/WB-010-tasks.md 10.2 to 10.6). Only `std` threads: no
//! slow disk, copy or worker delays a heartbeat.

// It panics when the reader of stderr is gone, and a panic ends the daemon: use `log!`.
#![deny(clippy::print_stderr)]

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::net::SocketAddr;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use time::OffsetDateTime;
use uuid::Uuid;
use wb_domain::event::{EvidenceCreatedPayload, TaskRejectedReason};
use wb_domain::policy::PolicySnapshot;
use wb_domain::redact::Redactor;
use wb_domain::values::{AgentFrameworkId, IsolationProfile};
use wb_proto::pb;

use crate::Failure;
use crate::adapters::{Adapter, Adapters};
use crate::container::{self, Leftover, Name, Socket};
use crate::evidence::{self, Evidence, Refused};
use crate::failpoint::{self, Feed};
use crate::grants::{self, Source};
use crate::identity::Kind;
use crate::limits::Cgroups;
use crate::profile;
use crate::sandbox::{self, Launch};
use crate::spool::{Gauge, Spool, WorkerStream};
use crate::workspace::{self, Attempt, Deny};

/// One line on stderr; a reader that is gone is ignored.
macro_rules! log {
    ($($line:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), "wb-daemon: {}", format_args!($($line)*));
    }};
}

mod admit;
mod attempt;
mod contained;
pub(crate) mod deny;
mod frames;
mod journal;
mod network;
#[cfg(test)]
mod testing;
mod tree;

use journal::{Ended, Entry, Journal, Open, Record};

/// The most a stop waits (10.6).
pub const STOP_LIMIT: Duration = Duration::from_secs(60);
const FEED_EVERY: Duration = Duration::from_millis(100);
/// Leftovers of an attempt are tried again at this pace.
const RETRY_EVERY: Duration = Duration::from_secs(60);
/// A full spool is tried again at this pace for the daemon's own events.
const RETRY_FULL: Duration = Duration::from_secs(1);

pub struct Setup {
    pub data: PathBuf,
    pub node_id: Uuid,
    /// Who may give work to this node. Read from `node.toml`; `Unknown` refuses everything.
    pub kind: Kind,
    pub boot_id: Uuid,
    pub max_workers: u32,
    /// Absolute.
    pub worker: PathBuf,
    pub adapters: Arc<Adapters>,
    pub spool: Arc<Mutex<Spool>>,
    pub gauge: Arc<Gauge>,
    /// `None` in every normal build.
    pub feed: Option<Feed>,
}

/// The adapters, the files of an attempt and the test switches, so that the supervisor can be
/// tested without them.
trait Parts: Send + Sync {
    fn checked(&self) -> bool;
    fn adapter(&self, framework: &AgentFrameworkId) -> Option<Adapter>;
    fn variables(&self) -> Vec<(String, PathBuf)>;
    fn workspace(&self, work: &Path, name: &str) -> io::Result<Box<dyn Space>>;
    /// Deletes one entry of `work/`, `run/` first, until `until` at the latest.
    fn delete_leftover(&self, work: &Path, name: &OsStr, until: Instant) -> io::Result<()>;
    /// `run/` of a recovered attempt: it holds the prompts.
    fn delete_run_of(&self, work: &Path, name: &str, until: Instant) -> io::Result<()>;
    /// The `.part-*` files that a crash left in the artifacts of one execution.
    fn delete_parts(&self, artifacts: &Path, execution: Uuid) -> io::Result<()>;
    fn stream(&self, spool: &Mutex<Spool>, stream: Uuid, worker: Uuid)
    -> io::Result<Box<dyn Sink>>;
    /// The test switch that skips isolation is on. Never in a normal build.
    fn isolation_off(&self) -> bool {
        self.launcher().is_none()
    }
    fn may_skip(&self, binary: &Path) -> bool;
    /// The daemon's own program, resolved, which starts the sandbox. `None`: the isolation is
    /// skipped (test builds), and the worker is started directly.
    fn launcher(&self) -> Option<PathBuf>;
    /// The last probe of the profile passed.
    fn proven(&self) -> bool;
    /// The sandbox itself failed: the profile is out at once, and the probe runs again. `reason`
    /// is a word for `status`.
    fn withdraw(&self, reason: &'static str);
    /// `sandbox::check` of a launch. `Err`: the step that would fail.
    fn takes(&self, launch: &Launch, worker: &Path) -> Result<(), &'static str>;
    /// The delegated subtree; `None`: the limits are watched (section 6).
    fn cgroups(&self) -> Option<&Cgroups>;
    /// Where the processes are listed; `None`: not on this system, and nothing is watched.
    fn proc(&self) -> Option<&Path>;
    /// The two blocked targets of `Start` without a sandbox. `None` in a normal build.
    fn targets(&self, attempt: &Path) -> Option<(PathBuf, SocketAddr)>;
    /// [`grants::check`] with the home folder of the daemon.
    fn consent(
        &self,
        data: &Path,
        project: Uuid,
        snapshot: &PolicySnapshot,
        repo: Option<&Path>,
    ) -> Result<Option<Source>, &'static str>;
    /// The process table, for the search of the worker `worker`.
    fn table(&self, worker: Uuid) -> tree::Table;
    /// The whole tree of an attempt (10.6). False when something of it is left.
    fn kill(
        &self,
        table: &mut tree::Table,
        out: &Path,
        worker: Option<&tree::Worker>,
        roots: &mut tree::Roots,
    ) -> bool;
    /// The worker alone.
    fn kill_worker(&self, child: &mut Child);
    fn write_record(&self, data: &Path, worker: Uuid, record: &Record) -> io::Result<()>;

    // The profile `container` (WB-010 part D). The bodies here are the real ones.

    /// `[container]` of `daemon.toml`: the runtime of new containers and of the cleaning round.
    fn runtime(&self) -> Option<Socket> {
        None
    }
    /// The last probe of `container` passed.
    fn contained(&self) -> bool {
        profile::contained().is_some()
    }
    /// The adapter of an image that passed.
    fn image(&self, framework: &AgentFrameworkId) -> Option<Adapter> {
        profile::offered(framework)
    }
    /// [`Parts::withdraw`] for `container`.
    fn withdraw_contained(&self, reason: &'static str) {
        profile::withdraw_contained(reason);
    }
    /// The launcher mode of `daemon` for one container.
    fn contain(&self, launch: &container::Launch, daemon: &Path) -> Command {
        launch.command(daemon)
    }
    fn state(&self, at: &Socket, node: Uuid, name: &Name) -> io::Result<container::State> {
        container::state(at, node, name)
    }
    fn kill_container(&self, at: &Socket, node: Uuid, name: &Name) -> io::Result<()> {
        container::kill(at, node, name)
    }
    fn remove_container(&self, at: &Socket, node: Uuid, name: &Name) -> io::Result<()> {
        container::remove(at, node, name)
    }
    fn containers(&self, at: &Socket, node: Uuid) -> io::Result<Vec<Leftover>> {
        container::leftovers(at, node)
    }
}

/// The stream of one worker: `spool::WorkerStream`.
trait Sink: Send {
    fn append(&mut self, events: &[pb::PlatformEvent]) -> io::Result<()>;
    fn append_rest(&mut self, events: &[pb::PlatformEvent]) -> io::Result<()>;
    fn last(&self) -> u64;
}

impl Sink for WorkerStream {
    fn append(&mut self, events: &[pb::PlatformEvent]) -> io::Result<()> {
        WorkerStream::append(self, events)
    }

    fn append_rest(&mut self, events: &[pb::PlatformEvent]) -> io::Result<()> {
        WorkerStream::append_rest(self, events)
    }

    fn last(&self) -> u64 {
        WorkerStream::last(self)
    }
}

/// The workspace of one attempt.
trait Space: Send {
    /// `held`: the folder at `source`, open. Then `source` is not resolved again.
    fn copy_repo(
        &self,
        source: &Path,
        held: Option<OwnedFd>,
        deny: &Deny,
        log: &dyn Fn(&str),
        stopped: &dyn Fn() -> bool,
    ) -> io::Result<u64>;
    fn move_config(&self, names: &[String]) -> io::Result<()>;
    fn evidence(
        &self,
        artifacts: &Path,
        execution: Uuid,
        redactor: Arc<Redactor>,
        max_bytes: u64,
    ) -> io::Result<Box<dyn Copier>>;
    /// The empty files in `home/` that a container gets its own ones bound over (part D, 1.3).
    fn home_files(&self, files: &[PathBuf]) -> io::Result<()>;
    /// A stop: `run/`, `home/`, `tmp/` and `out/` (not `repo/`), until `until` at the latest.
    fn delete_run(&self, until: Instant) -> io::Result<()>;
    fn delete(self: Box<Self>) -> io::Result<()>;
}

trait Copier {
    fn collect(
        &mut self,
        declared: &EvidenceCreatedPayload,
        stopped: &dyn Fn() -> bool,
    ) -> Result<(), Refused>;
}

impl Space for Attempt {
    fn copy_repo(
        &self,
        source: &Path,
        held: Option<OwnedFd>,
        deny: &Deny,
        log: &dyn Fn(&str),
        stopped: &dyn Fn() -> bool,
    ) -> io::Result<u64> {
        let env = |name: &str| std::env::var_os(name);
        Attempt::copy_repo(self, source, held, deny, &env, log, stopped)
    }

    fn move_config(&self, names: &[String]) -> io::Result<()> {
        Attempt::move_config(self, names)
    }

    fn evidence(
        &self,
        artifacts: &Path,
        execution: Uuid,
        redactor: Arc<Redactor>,
        max_bytes: u64,
    ) -> io::Result<Box<dyn Copier>> {
        failpoint::stop(failpoint::Stop::Evidence);
        let evidence = Evidence::open(self, artifacts, execution, redactor, max_bytes)?;
        Ok(Box::new(evidence))
    }

    fn home_files(&self, files: &[PathBuf]) -> io::Result<()> {
        Attempt::home_files(self, files)
    }

    fn delete_run(&self, until: Instant) -> io::Result<()> {
        Attempt::delete_run(self, until)
    }

    fn delete(self: Box<Self>) -> io::Result<()> {
        Attempt::delete(*self)
    }
}

impl Copier for Evidence {
    fn collect(
        &mut self,
        declared: &EvidenceCreatedPayload,
        stopped: &dyn Fn() -> bool,
    ) -> Result<(), Refused> {
        Evidence::collect(self, declared, stopped)
    }
}

struct Real {
    adapters: Arc<Adapters>,
    /// Shared: the supervisor thread reads commands, attempt threads check the binary.
    #[cfg(feature = "failpoints")]
    feed: Option<Arc<Mutex<Feed>>>,
    isolation_off: bool,
    daemon: PathBuf,
}

impl Parts for Real {
    fn checked(&self) -> bool {
        self.adapters.checked()
    }

    fn adapter(&self, framework: &AgentFrameworkId) -> Option<Adapter> {
        self.adapters.usable(framework)
    }

    fn variables(&self) -> Vec<(String, PathBuf)> {
        self.adapters.variables()
    }

    fn workspace(&self, work: &Path, name: &str) -> io::Result<Box<dyn Space>> {
        Ok(Box::new(Attempt::create(work, name)?))
    }

    fn delete_leftover(&self, work: &Path, name: &OsStr, until: Instant) -> io::Result<()> {
        workspace::delete_leftover(work, name, until)
    }

    fn delete_run_of(&self, work: &Path, name: &str, until: Instant) -> io::Result<()> {
        workspace::delete_run_of(work, name, until)
    }

    fn delete_parts(&self, artifacts: &Path, execution: Uuid) -> io::Result<()> {
        evidence::delete_parts(artifacts, execution)
    }

    fn stream(
        &self,
        spool: &Mutex<Spool>,
        stream: Uuid,
        worker: Uuid,
    ) -> io::Result<Box<dyn Sink>> {
        Ok(Box::new(WorkerStream::create(spool, stream, worker)?))
    }

    fn may_skip(&self, binary: &Path) -> bool {
        #[cfg(feature = "failpoints")]
        return self
            .feed
            .as_ref()
            .is_some_and(|feed| failpoint::skip_isolation(&lock(feed), binary));
        #[cfg(not(feature = "failpoints"))]
        {
            let _ = binary;
            false
        }
    }

    fn targets(&self, attempt: &Path) -> Option<(PathBuf, SocketAddr)> {
        failpoint::self_check_targets(attempt)
    }

    fn launcher(&self) -> Option<PathBuf> {
        (!self.isolation_off).then(|| self.daemon.clone())
    }

    fn proven(&self) -> bool {
        profile::proven().is_some()
    }

    fn withdraw(&self, reason: &'static str) {
        profile::withdraw(reason);
    }

    fn takes(&self, launch: &Launch, worker: &Path) -> Result<(), &'static str> {
        if self.isolation_off {
            return Ok(());
        }
        sandbox::check(launch, worker)
    }

    fn cgroups(&self) -> Option<&Cgroups> {
        profile::cgroups()
    }

    fn proc(&self) -> Option<&Path> {
        cfg!(target_os = "linux").then(|| Path::new("/proc"))
    }

    fn consent(
        &self,
        data: &Path,
        project: Uuid,
        snapshot: &PolicySnapshot,
        repo: Option<&Path>,
    ) -> Result<Option<Source>, &'static str> {
        let env = |name: &str| std::env::var_os(name);
        let socket = self.adapters.runtime().map(|at| at.path.as_path());
        grants::check(data, &env, project, snapshot, repo, socket)
    }

    fn table(&self, worker: Uuid) -> tree::Table {
        tree::Table::real(worker)
    }

    fn kill(
        &self,
        table: &mut tree::Table,
        out: &Path,
        worker: Option<&tree::Worker>,
        roots: &mut tree::Roots,
    ) -> bool {
        tree::kill(table, out, worker, roots)
    }

    fn kill_worker(&self, child: &mut Child) {
        if let Err(e) = child.kill() {
            log!("cannot kill a worker: {e}");
        }
    }

    fn write_record(&self, data: &Path, worker: Uuid, record: &Record) -> io::Result<()> {
        journal::write_record(data, worker, record)
    }

    fn runtime(&self) -> Option<Socket> {
        self.adapters.runtime().cloned()
    }
}

/// The used slots: every open attempt that this process knows.
#[derive(Default)]
struct Slots {
    /// Command and directory name.
    names: BTreeMap<Uuid, String>,
    /// Attempt threads that run.
    threads: u32,
}

struct Shared {
    data: PathBuf,
    node_id: Uuid,
    kind: Kind,
    boot_id: Uuid,
    max_workers: u32,
    worker: PathBuf,
    spool: Arc<Mutex<Spool>>,
    gauge: Arc<Gauge>,
    parts: Box<dyn Parts>,
    redactor: Arc<Redactor>,
    journal: Mutex<Journal>,
    machine_boot: String,
    timing: attempt::Timing,
    /// When the stop began, and `disabled` or `stopped`.
    stop: OnceLock<(Instant, &'static str)>,
    slots: Mutex<Slots>,
    idle: Condvar,
    /// The entries of `work/` that no attempt uses any more, for the sweep.
    dead: Mutex<VecDeque<OsString>>,
    /// Wakes the sweep at a stop.
    wake: Condvar,
    /// Held for a pass: the last one never deletes beside the sweep.
    passing: Mutex<()>,
    /// The open attempts, by command, whose runtime does not confirm the end of their container.
    unconfirmed: Mutex<BTreeMap<Uuid, PathBuf>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic ends the daemon (10.4), so a poisoned lock is never seen for long.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn full(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    )
}

/// A disk error that does not pass: the next start cleans up (10.3).
fn fatal(what: &str, error: &io::Error) -> ! {
    log!("{what}: {error}");
    // In a test, one failure must neither hide the others nor lose its own message.
    #[cfg(test)]
    panic!("{what}: {error}");
    #[cfg(not(test))]
    std::process::exit(1)
}

pub struct Supervisor {
    shared: Arc<Shared>,
}

impl Supervisor {
    /// Returns after the start-up work of 10.3.
    pub fn start(setup: Setup) -> Result<Supervisor, Failure> {
        let secrets = setup.feed.as_ref().map(Feed::secrets).unwrap_or_default();
        let redactor = Redactor::with_secrets(secrets).map_err(|_| {
            Failure::Usage(Some("a secret of the test feed is too short to redact"))
        })?;
        let isolation_off = failpoint::skip_warning(setup.feed.as_ref()).is_some();
        let feed = setup.feed.map(|feed| Arc::new(Mutex::new(feed)));
        let parts = Real {
            adapters: setup.adapters,
            #[cfg(feature = "failpoints")]
            feed: feed.clone(),
            isolation_off,
            daemon: std::env::current_exe()
                .and_then(fs::canonicalize)
                .map_err(|e| Failure::Failed(format!("cannot find the daemon's program: {e}")))?,
        };
        let failed = |e: io::Error| Failure::Failed(format!("cannot start the supervisor: {e}"));
        let shared = Arc::new(Shared {
            journal: Mutex::new(Journal::open(&setup.data).map_err(failed)?),
            data: setup.data,
            node_id: setup.node_id,
            kind: setup.kind,
            boot_id: setup.boot_id,
            max_workers: setup.max_workers,
            worker: setup.worker,
            spool: setup.spool,
            gauge: setup.gauge,
            parts: Box::new(parts),
            redactor: Arc::new(redactor),
            machine_boot: tree::machine_boot(),
            timing: attempt::Timing::default(),
            stop: OnceLock::new(),
            slots: Mutex::default(),
            idle: Condvar::new(),
            dead: Mutex::default(),
            wake: Condvar::new(),
            passing: Mutex::default(),
            unconfirmed: Mutex::default(),
        });
        let leftovers = shared.recover().map_err(failed)?;
        let supervisor = Arc::clone(&shared);
        thread::Builder::new()
            .spawn(move || supervisor.serve(feed, leftovers))
            .map_err(failed)?;
        Ok(Supervisor { shared })
    }

    pub fn running(&self) -> u32 {
        u32::try_from(lock(&self.shared.slots).names.len()).unwrap_or(u32::MAX)
    }

    /// No new execution; `Cancel(node_shutdown)` to all. Blocks until every attempt is closed or
    /// `STOP_LIMIT` is over, so never on the runtime thread. `reason`: `disabled` or `stopped`.
    pub fn stop_all(&self, reason: &'static str) {
        self.shared.stop_all(reason);
    }

    /// One deletion pass for a daemon that ends by itself (10.4), which would keep the copies for
    /// good. Call it after `stop_all`. It blocks for one pass budget at most.
    pub fn sweep_last(&self) {
        self.shared.sweep_last();
    }

    /// A folder of `work/` that waits for the sweep.
    #[cfg(test)]
    pub fn leave(&self, name: &str) {
        lock(&self.shared.dead).push_back(name.into());
    }
}

/// When the deletion of a stopped attempt ends: `DELETE_LIMIT` after it began, within `STOP_LIMIT`
/// of the stop. A long copy of the evidence takes from the first, not from the second.
fn delete_end(began: Instant, stop: Instant) -> Instant {
    (began + workspace::DELETE_LIMIT).min(stop + STOP_LIMIT)
}

/// The runtime of the container of an open attempt; `None`: `process`.
fn runtime_of(open: &Open, record: Option<&Record>) -> Option<Socket> {
    // `ended` is written only after the end of the container was confirmed.
    if open.ended.is_some() {
        return None;
    }
    record.map_or_else(|| open.runtime.clone(), |r| r.runtime.clone())
}

impl Shared {
    fn stop_all(&self, reason: &'static str) {
        let _ = self.stop.set((Instant::now(), reason));
        // With the lock, so that the sweep cannot miss it between its check and its wait.
        drop(lock(&self.dead));
        self.wake.notify_all();
        let slots = lock(&self.slots);
        drop(
            self.idle
                .wait_timeout_while(slots, STOP_LIMIT, |s| s.threads > 0),
        );
    }

    /// The supervisor thread: the feed, 10.2, and the leftovers.
    fn serve(self: Arc<Self>, mut feed: Option<Arc<Mutex<Feed>>>, mut leftovers: Vec<Uuid>) {
        let mut again = Instant::now() + RETRY_EVERY;
        while self.stop.get().is_none() {
            if let Some(source) = &feed
                && self.parts.checked()
            {
                let next = lock(source).next();
                match next {
                    Ok(Some(command)) => {
                        self.handle(command);
                        continue;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        log!("the feed cannot be read: {e}");
                        feed = None;
                    }
                }
            }
            if Instant::now() >= again {
                again = Instant::now() + RETRY_EVERY;
                // One budget for the pass, so that commands are read again soon.
                let until = Instant::now() + self.timing.sweep_budget;
                leftovers.retain(|&command| {
                    !self
                        .try_recover(command, false, until)
                        .unwrap_or_else(|e| fatal("cannot clean up an attempt", &e))
                });
            }
            thread::sleep(FEED_EVERY);
        }
    }

    /// 10.2 for one command, in the order of its writes.
    fn handle(self: &Arc<Self>, command: pb::Command) {
        if command.command_type != i32::from(pb::CommandType::DispatchTask) {
            log!("a command that is not DISPATCH_TASK is ignored");
            return;
        }
        let now = OffsetDateTime::now_utc();
        let now = (now.unix_timestamp(), now.nanosecond().cast_signed());
        let used = lock(&self.slots).names.len();
        let verdict = {
            // Locked for each look only: admission opens the repository, and a mount that hangs
            // would stop `frame()` of every running attempt. Only this thread adds entries.
            let seen = |c, x, f| lock(&self.journal).seen(c, x, f);
            // An adapter has a program or an image, never both (part D, 1.7).
            let adapter = |id: &AgentFrameworkId| {
                let program = self.parts.adapter(id);
                program.or_else(|| self.parts.image(id))
            };
            let isolation = |profile| {
                self.parts.isolation_off()
                    || match profile {
                        IsolationProfile::Process => self.parts.proven(),
                        IsolationProfile::Container => self.parts.contained(),
                    }
            };
            let variables = self.parts.variables();
            let takes = |launch: &Launch| self.parts.takes(launch, &self.worker);
            let consent = |project, snapshot: &PolicySnapshot, repo: Option<&Path>| {
                self.parts.consent(&self.data, project, snapshot, repo)
            };
            admit::admit(
                command,
                &admit::Context {
                    node_id: self.node_id,
                    kind: self.kind,
                    now,
                    seen: &seen,
                    full: used >= self.max_workers as usize
                        || self.gauge.high()
                        || self.stop.get().is_some(),
                    isolation: &isolation,
                    adapter: &adapter,
                    work: &self.data.join("work"),
                    consent: &consent,
                    worker: &self.worker,
                    variables: &variables,
                    takes: &takes,
                },
            )
        };
        let line = |entry: &Entry| {
            self.keep_writing("cannot write commands.log", || {
                lock(&self.journal).entry(entry)
            });
        };
        match verdict {
            admit::Verdict::Ignore(field) => {
                log!("a command is refused without an event: field {field}");
            }
            admit::Verdict::Seen => log!("a command that was handled before is ignored"),
            admit::Verdict::Reject(mut entry, reason, field) => {
                entry.event = Uuid::now_v7();
                let field = admit::log_field(field);
                self.refuse(&entry, reason, &field);
            }
            admit::Verdict::Accept(mut entry, accepted) => {
                entry.worker = Uuid::now_v7();
                entry.stream = Uuid::now_v7();
                entry.event = Uuid::now_v7();
                // The slot first: a stop that comes now waits for this attempt. And a stop that
                // came since the verdict starts none: the lock orders it with `stop_all`.
                let stopped = {
                    let mut slots = lock(&self.slots);
                    let stopped = self.stop.get().is_some();
                    if !stopped {
                        slots.names.insert(entry.command, entry.name());
                        slots.threads += 1;
                    }
                    stopped
                };
                if stopped {
                    entry.accepted = false;
                    self.refuse(&entry, TaskRejectedReason::Capacity, "");
                    return;
                }
                // The line first: a crash after it never gives a second worker.
                line(&entry);
                self.daemon_append(vec![journal::task_accepted(&entry)]);
                let shared = Arc::clone(self);
                let thread = thread::Builder::new().spawn(move || {
                    let (request, adapter) = *accepted;
                    attempt::run(&shared, entry, request, adapter);
                    let mut slots = lock(&shared.slots);
                    slots.names.remove(&entry.command);
                    slots.threads -= 1;
                    shared.idle.notify_all();
                });
                if let Err(e) = thread {
                    fatal("cannot start a thread", &e);
                }
            }
        }
    }

    fn refuse(&self, entry: &Entry, reason: TaskRejectedReason, field: &str) {
        log!("an execution is refused: {reason:?}{field}");
        // The event first: the other order would lose the answer.
        self.daemon_append(vec![journal::task_rejected(entry, reason)]);
        self.keep_writing("cannot write commands.log", || {
            lock(&self.journal).entry(entry)
        });
    }

    /// Events of the daemon stream. A full spool is waited out; no new command is read meanwhile.
    fn daemon_append(&self, events: Vec<pb::PlatformEvent>) {
        if events.is_empty() {
            return;
        }
        let mut told = false;
        while !self.try_daemon_append(events.clone()) {
            if !told {
                log!("the spool is full; the daemon tries again");
                told = true;
            }
            thread::sleep(RETRY_FULL);
        }
    }

    /// False when the spool has no room.
    fn try_daemon_append(&self, events: Vec<pb::PlatformEvent>) -> bool {
        match lock(&self.spool).append(events) {
            Ok(()) => true,
            Err(e) if full(&e) => false,
            Err(e) => fatal("cannot write the spool", &e),
        }
    }

    /// A write of an attempt: a full disk is waited out, as in `daemon_append`. Any other error
    /// ends the daemon.
    fn keep_writing(&self, what: &str, mut write: impl FnMut() -> io::Result<()>) {
        let mut told = false;
        loop {
            match write() {
                Ok(()) => return,
                Err(e) if full(&e) => {
                    if !told {
                        log!("{what}: {e}; the daemon tries again");
                        told = true;
                    }
                    thread::sleep(RETRY_FULL);
                }
                Err(e) => fatal(what, &e),
            }
        }
    }

    /// The folder of an attempt. Absolute also with a relative data directory: the worker and the
    /// marker of its processes hold this path.
    fn dir_of(&self, name: &str) -> PathBuf {
        let dir = self.data.join("work").join(name);
        std::path::absolute(&dir).unwrap_or(dir)
    }

    /// Line `ended`, the events of it, line `closed`, the record. `space` is deleted, and taken,
    /// when there is no room for the first two: its own files may be what fills the disk, and the
    /// copies of the evidence are made.
    fn conclude(&self, entry: &Entry, ended: &Ended, space: &mut Option<Box<dyn Space>>) {
        let mut make_room = || {
            if let Some(space) = space.take() {
                self.drop_workspace(entry.name(), space);
            }
        };
        let what = "cannot write commands.log";
        self.keep_writing(what, || {
            let written = lock(&self.journal).ended(entry.command, ended);
            if written.as_ref().is_err_and(full) {
                make_room();
            }
            written
        });
        let events = journal::end_events(entry, ended);
        if !events.is_empty() && !self.try_daemon_append(events.clone()) {
            make_room();
            self.daemon_append(events);
        }
        failpoint::hit(failpoint::Point::AfterExitHandled);
        self.keep_writing(what, || lock(&self.journal).closed(entry.command));
        if let Err(e) = journal::remove_record(&self.data, entry.worker) {
            log!("cannot delete a worker record: {e}");
        }
    }

    /// After a stop `run/`, `home/`, `tmp/` and `out/` go, and the rest waits for the last pass or
    /// the next start. Call it after the copy of the evidence: `out/` goes.
    fn drop_workspace(&self, name: String, space: Box<dyn Space>) {
        // One look: a stop that comes between two would leave the folder out of the list.
        let stop = self.stop.get().map(|&(at, _)| at);
        let stopped = stop.is_some();
        let deleted = match stop {
            Some(at) => space.delete_run(delete_end(Instant::now(), at)),
            None => space.delete(),
        };
        if let Err(e) = &deleted {
            log!("cannot delete a workspace: {e}");
        }
        if stopped || deleted.is_err() {
            lock(&self.dead).push_back(name.into());
        }
    }

    /// The start-up work of 10.3. Gives the commands of the attempts that stay open: they are
    /// tried again, and the daemon does not wait for them.
    fn recover(self: &Arc<Self>) -> io::Result<Vec<Uuid>> {
        let (mut left, mut contained) = (Vec::new(), Vec::new());
        let open = lock(&self.journal).open_attempts();
        // One budget for the prompts of all of them, before the first connection.
        let prompts_until = Instant::now() + self.timing.sweep_budget;
        for open in open {
            let entry = &open.entry;
            // Here only: in a later try a newer attempt of the execution may be writing its own.
            let artifacts = self.data.join("artifacts");
            if let Err(e) = self.parts.delete_parts(&artifacts, entry.execution) {
                log!("cannot delete the partial copies of an execution: {e}");
            }
            let record = journal::read_record(&self.data, entry.worker);
            // A runtime can hang, so it is never asked here: the attempt keeps its slot until the
            // thread of `clean` has its end confirmed, and only that thread tries it.
            if runtime_of(&open, record.as_ref()).is_some() {
                lock(&self.slots).names.insert(entry.command, entry.name());
                contained.push(entry.command);
            } else if !self.try_recover(entry.command, true, prompts_until)? {
                lock(&self.slots).names.insert(entry.command, entry.name());
                left.push(entry.command);
            }
        }
        self.note_leftovers();
        let shared = Arc::clone(self);
        if let Err(e) = thread::Builder::new().spawn(move || shared.sweep()) {
            fatal("cannot start the sweep", &e);
        }
        // Also with no runtime in `daemon.toml`: a record may name one.
        if self.parts.runtime().is_some() || !contained.is_empty() {
            let shared = Arc::clone(self);
            // Its first round comes at once: it also takes what an earlier boot left without a
            // record (part D, 1.6).
            if let Err(e) = thread::Builder::new().spawn(move || shared.clean(contained)) {
                fatal("cannot start the cleaning of containers", &e);
            }
        }
        Ok(left)
    }

    /// False: the attempt stays open. A process of it survives its kill, or there is no room,
    /// which sending the backlog makes. `say`: log why.
    fn try_recover(&self, command: Uuid, say: bool, prompts_until: Instant) -> io::Result<bool> {
        let why = match self.recover_one(command, prompts_until) {
            Ok(true) => return Ok(true),
            Ok(false) => {
                "a process of it survives its kill, or its container is not confirmed gone"
                    .to_owned()
            }
            Err(e) if full(&e) => e.to_string(),
            Err(e) => return Err(e),
        };
        if say {
            log!("an open attempt stays open and is tried again: {why}");
        }
        Ok(false)
    }

    /// Notes what is in `work/` and holds no open attempt. It runs before the first attempt
    /// starts, so that the sweep never takes the folder of a new one.
    fn note_leftovers(&self) {
        let open: Vec<OsString> = lock(&self.slots).names.values().map(Into::into).collect();
        match std::fs::read_dir(self.data.join("work")) {
            Ok(entries) => {
                let mut dead = lock(&self.dead);
                for name in entries.filter_map(|e| Some(e.ok()?.file_name())) {
                    // Those whose prompts are still there are first already.
                    if !open.contains(&name) && !dead.contains(&name) {
                        dead.push_back(name);
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => log!("cannot list the old workspaces: {e}"),
        }
    }

    /// 10.7, on a thread of its own: no command, cancel or stop waits for this deletion. One
    /// budget for a pass, then a pause; each pass begins with another entry.
    fn sweep(&self) {
        while self.stop.get().is_none() {
            self.pass(true);
            let mut dead = lock(&self.dead);
            if !dead.is_empty() {
                dead.rotate_left(1);
            }
            let again = self.timing.sweep_again;
            drop(
                self.wake
                    .wait_timeout_while(dead, again, |_| self.stop.get().is_none()),
            );
        }
    }

    fn pass(&self, ends_at_a_stop: bool) {
        let work = self.data.join("work");
        // Taken before the lock: a pass that waits for another one gets no time of its own.
        let until = Instant::now() + self.timing.sweep_budget;
        let _one = lock(&self.passing);
        let names: Vec<OsString> = lock(&self.dead).iter().cloned().collect();
        for name in names {
            if ends_at_a_stop && self.stop.get().is_some() || Instant::now() >= until {
                break;
            }
            match self.parts.delete_leftover(&work, &name, until) {
                Ok(()) => lock(&self.dead).retain(|n| *n != name),
                Err(e) => log!("cannot delete an old workspace: {e}"),
            }
        }
    }

    /// Nothing is deleted while an attempt runs.
    fn sweep_last(&self) {
        let work = self.data.join("work");
        if lock(&self.slots).threads > 0 {
            log!("an attempt has not ended; nothing is deleted in {work:?}");
            return;
        }
        self.pass(false);
        // The folder itself: it also holds the attempts that stayed open.
        let left: Vec<OsString> = std::fs::read_dir(&work)
            .map(|entries| entries.filter_map(|e| Some(e.ok()?.file_name())).collect())
            .unwrap_or_default();
        if !left.is_empty() {
            log!("left in {work:?}: {left:?}");
        }
    }

    /// The steps of 10.3 for one attempt, from what `commands.log` holds now, so that a result is
    /// chosen once and no event gets a second id. False when a process of the attempt survives:
    /// then nothing is written for it. Never waits for room.
    fn recover_one(&self, command: Uuid, prompts_until: Instant) -> io::Result<bool> {
        let Some(open) = lock(&self.journal).open_attempt(command) else {
            return Ok(true);
        };
        let entry = &open.entry;
        let record = journal::read_record(&self.data, entry.worker);
        // The folder as the worker got it: the data directory may be spelled otherwise by now.
        let dir = record
            .as_ref()
            .map(|r| r.attempt_dir.clone())
            .filter(|dir| dir.ends_with(entry.name()))
            .unwrap_or_else(|| self.dir_of(&entry.name()));
        // Where its container is: the record says, and if it cannot be read, the `spawned` line.
        let runtime = runtime_of(&open, record.as_ref());
        let worker = record.and_then(|r| tree::recorded(&r, &self.machine_boot));
        // ponytail: a table for each try, so a read that never returns leaves one thread behind for
        // each of them, 60 s apart.
        let (mut table, mut roots) = (self.parts.table(entry.worker), tree::Roots::new());
        let out = dir.join("out");
        if !self
            .parts
            .kill(&mut table, &out, worker.as_ref(), &mut roots)
        {
            return Ok(false);
        }
        // After the launcher mode is dead, and before anything of the attempt is deleted.
        if let Some(at) = runtime {
            let name = Name::of(entry.worker);
            // By the node that started it: after `enroll --force` this one has another id.
            let ended = contained::end(&*self.parts, &at, entry.node, &name, &mut None);
            if let Err(e) = &ended {
                log!("cannot confirm the end of a container: {e}");
            }
            self.unconfirmed(command, ended.is_err().then_some(at.path));
            if ended.is_err() {
                return Ok(false);
            }
        }
        let work = self.data.join("work");
        let prompts = self
            .parts
            .delete_run_of(&work, &entry.name(), prompts_until);
        if let Err(e) = &prompts {
            log!("cannot delete the prompts of {}: {e}", entry.name());
        }
        let written = self.write_end(&open);
        // No room: the workspace may be what fills the disk. Its processes are dead.
        if written.as_ref().is_err_and(full) {
            // The same budget: at the start, one for all the open attempts.
            let name = OsString::from(entry.name());
            if let Err(e) = self.parts.delete_leftover(&work, &name, prompts_until) {
                log!("cannot delete a workspace: {e}");
                // The sweep goes on with it: its processes are dead.
                self.leave_to_sweep(name);
            }
        }
        written?;
        if let Err(e) = journal::remove_record(&self.data, entry.worker) {
            log!("cannot delete a worker record: {e}");
        }
        // At the start a `process` attempt has no slot yet: `note_leftovers` finds the folder. One
        // whose prompts are still there goes into the list before the others.
        if lock(&self.slots).names.remove(&entry.command).is_some() || prompts.is_err() {
            self.leave_to_sweep(entry.name().into());
        }
        Ok(true)
    }

    /// Once: a full disk brings the same name again at each try.
    fn leave_to_sweep(&self, name: OsString) {
        let mut dead = lock(&self.dead);
        if !dead.contains(&name) {
            dead.push_back(name);
        }
    }

    /// The end of an open attempt, from what `commands.log` and the spool hold: line `ended`, its
    /// events, line `closed`. Never waits for room.
    fn write_end(&self, open: &Open) -> io::Result<()> {
        let entry = &open.entry;
        // Another node: the directory was enrolled again, and its spool was moved aside.
        if entry.node == self.node_id {
            let ended = match &open.ended {
                Some(ended) => ended.clone(),
                None => {
                    let end = if open.spawned {
                        lock(&self.spool).worker_end(entry.stream)?
                    } else {
                        (0, false)
                    };
                    let ended = journal::restarted(open.spawned, end);
                    lock(&self.journal).ended(entry.command, &ended)?;
                    ended
                }
            };
            let mut events = Vec::new();
            if !open.spawned {
                events.push(journal::task_accepted(entry));
            }
            events.extend(journal::end_events(entry, &ended));
            let ids: Vec<Uuid> = events
                .iter()
                .filter_map(|e| journal::canonical(&e.event_id))
                .collect();
            let mut spool = lock(&self.spool);
            let held = spool.held(&ids)?;
            events.retain(|e| journal::canonical(&e.event_id).is_none_or(|id| !held.contains(&id)));
            spool.append(events)?;
        }
        lock(&self.journal).closed(entry.command)
    }
}

const _: () = {
    const fn shared<T: Send + Sync + 'static>() {}
    const fn moved<T: Send + 'static>() {}

    shared::<Supervisor>();
    shared::<Adapters>();
    shared::<Gauge>();
    shared::<Redactor>();
    moved::<Feed>();
    moved::<Spool>();
    moved::<WorkerStream>();
    moved::<Attempt>();
    moved::<Evidence>();
};
