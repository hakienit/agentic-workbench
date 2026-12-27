//! One attempt, from its workspace to its `closed` line (docs/specs/WB-010-tasks.md 10.6). One
//! thread owns it; three helpers read and write the pipes, so that a worker that reads nothing or
//! writes too much never stops the clocks.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use rustix::fs::{Mode, OFlags};
use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
use uuid::Uuid;
use wb_domain::event::{EventType, EvidenceCreatedPayload};
use wb_domain::policy::RepoAgentConfig;
use wb_domain::redact::Redactor;
use wb_proto::Message as _;
use wb_proto::pb::{self, worker_ipc::Frame};

use super::admit::Request;
use super::contained;
use super::deny;
use super::frames::{Broken, Check, EVENT_MAX, Good, RESULT};
use super::journal::{self, Ended, Entry, Facts, Failure, Record};
use super::network::Egress;
use super::{STOP_LIMIT, Shared, Sink, Space, fatal, full, lock, tree};
use crate::adapters::Adapter;
use crate::container::{self, Name, Socket};
use crate::evidence::Refused;
use crate::grants::Source;
use crate::limits::{Leaf, Usage, Watch};
use crate::sandbox::{self, LAUNCHER_ARG0, Launch};
use crate::workspace::{Deny, is_second_name};

const TRANSCRIPT: &str = "transcript.ndjson";
/// What the relay inside the sandbox listens at. The namespace is new and nothing else is in it,
/// so the port is free and one number does for every attempt.
const PROXY_URL: &str = "http://127.0.0.1:3128";
const IPC_VERSION: u32 = 1;
const VIOLATION: &str = "policy.violation";
/// An event and the bytes around it.
const FRAME_MAX: usize = EVENT_MAX + 16;
/// Events of one write, and the most that wait in memory.
const GROUP: usize = 64;
const GROUP_AFTER: Duration = Duration::from_millis(50);
/// A living worker whose events find no room is tried again at this pace.
const RETRY_FULL: Duration = Duration::from_millis(100);
const TICK: Duration = Duration::from_millis(20);
/// The most that is taken from the pipe of a dead worker.
const AFTER_DEATH_MAX: usize = 256 * 1024;
/// The most that the daemon waits at a stop (10.6).
const STOP_GRACE_MAX_MS: u64 = 30_000;
const STOP_KILL_MAX_MS: u64 = 15_000;
const COPY_AT_STOP: Duration = Duration::from_secs(10);
const STDERR_MAX: usize = 1 << 20;

/// The waits of 10.6; a test shortens them.
#[derive(Clone, Copy)]
pub struct Timing {
    pub hello: Duration,
    /// After the end event or the end of stdout.
    pub exit: Duration,
    /// After the death of a worker whose pipe stays open.
    pub drain: Duration,
    /// A worker that lives after a kill is killed again after this.
    pub kill_again: Duration,
    /// A process that survives the kill of an ended attempt is tried again after this.
    pub survivor: Duration,
    /// The time of one pass over the leftovers of `work/`, and the pause after it (10.7).
    pub sweep_budget: Duration,
    pub sweep_again: Duration,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            hello: Duration::from_secs(10),
            exit: Duration::from_secs(10),
            drain: Duration::from_secs(1),
            kill_again: Duration::from_secs(1),
            survivor: Duration::from_secs(60),
            sweep_budget: Duration::from_secs(30),
            sweep_again: Duration::from_secs(60),
        }
    }
}

pub fn run(shared: &Shared, entry: Entry, mut request: Request, adapter: Adapter) {
    // It holds the user's repository open: only until the copy.
    let source = request.source.take();
    match start(shared, &entry, &request, source, &adapter) {
        Ok((space, run)) => run.supervise(space),
        Err((space, failure)) => {
            let ended = Ended {
                failed_event: Some(Uuid::now_v7()),
                occurred_at: journal::now(),
                failure: Some(failure),
                ..Ended::default()
            };
            let mut space = space;
            shared.conclude(&entry, &ended, &mut space);
            if let Some(space) = space {
                shared.drop_workspace(entry.name(), space);
            }
        }
    }
}

type Started<'a> = (Box<dyn Space>, Run<'a>);
type Refusal = (Option<Box<dyn Space>>, Failure);

/// Workspace, stream, record, line `spawned`, worker.
fn start<'a>(
    shared: &'a Shared,
    entry: &Entry,
    request: &'a Request,
    source: Option<Source>,
    adapter: &Adapter,
) -> Result<Started<'a>, Refusal> {
    let dir = shared.dir_of(&entry.name());
    let spawn_failed = || Failure::new("worker.spawn_failed", "workspace", false);
    let setup_failed = || Failure::new("sandbox.setup_failed", "setup", false);
    let shutdown = || {
        let (_, reason) = shared.stop.get()?;
        Some(Failure::new("node.shutdown", reason, false))
    };

    let space = shared
        .parts
        .workspace(&shared.data.join("work"), &entry.name())
        .map_err(|e| {
            log!("cannot make a workspace: {e}");
            (None, spawn_failed())
        })?;
    crate::failpoint::hit(crate::failpoint::Point::CrashInWorkspacePrep);
    let stopped = || shared.stop.get().is_some();
    let filesystem = &request.snapshot.filesystem;
    let home_files: Vec<PathBuf> = adapter
        .health
        .read_only_home_files
        .iter()
        .map(PathBuf::from)
        .collect();
    let prepared = (|| {
        let repo = request.repo_path.as_deref().ok_or_else(spawn_failed)?;
        // One folder for the set, the copy and the walk: the resolved one. With a consent it is the
        // one that is held, and the copy is made from that descriptor.
        let repo = match &source {
            Some(source) => source.path.clone(),
            None => repo.canonicalize().unwrap_or_else(|_| repo.to_owned()),
        };
        let repo = repo.as_path();
        let held = source.as_ref().map(Source::open).transpose();
        let held = held.map_err(|e| {
            log!("cannot open the repository that was compared: {e}");
            spawn_failed()
        })?;
        drop(source);
        let unsandboxed = |e: &io::Error| {
            log!("cannot keep the denied files out: {e}");
            setup_failed()
        };
        let places = &request.places;
        // Before the copy (step 2 of 1.1).
        let deny = Deny {
            files: deny::denied_files(&places.hosts, entry.execution)
                .map_err(|e| unsandboxed(&e))?,
            places: places.copy.clone(),
        };
        let execution = entry.execution;
        let say = |line: &str| log!("execution={execution}: {line}");
        // The copy says itself why it ended, and how many entries git ignores.
        let ignored_entries = space
            .copy_repo(repo, held, &deny, &say, &stopped)
            .and_then(|n| {
                if filesystem.repo_agent_config == RepoAgentConfig::Ignore {
                    space
                        .move_config(&adapter.health.repo_config_paths)
                        .inspect_err(|e| say(&format!("cannot prepare a workspace: {e}")))?;
                }
                Ok(n)
            });
        if let Some(stop) = shutdown() {
            return Err(stop);
        }
        let ignored_entries = ignored_entries.map_err(|e| {
            if is_second_name(&e) {
                return unsandboxed(&e);
            }
            spawn_failed()
        })?;
        // Part D: the image and the runtime of a container. Its files of the home folder stand
        // before it is created, so that the runtime makes nothing (1.3).
        let contained = match &adapter.image {
            Some(image) => {
                let runtime = shared.parts.runtime().ok_or_else(setup_failed)?;
                space.home_files(&home_files).map_err(|e| {
                    log!("cannot make the files of the home folder: {e}");
                    setup_failed()
                })?;
                Some((image, runtime))
            }
            None => None,
        };
        // Step 3 of 1.1: the `readOnly` entries and the places, looked at again.
        let read_only = deny::read_only(&filesystem.read_only).ok_or_else(setup_failed)?;
        deny::walk(&read_only, repo, &places.read_only, &deny.files)
            .and_then(|()| deny::places_stand(&dir.join("repo"), repo, &deny.places))
            .and_then(|()| {
                let root = Path::new("/");
                deny::places_stand(root, root, &places.read_only)
            })
            .map_err(|e| unsandboxed(&e))?;
        let launcher = shared.parts.launcher();
        // A container is started by the launcher mode or not at all.
        if contained.is_some() && launcher.is_none() {
            return Err(setup_failed());
        }
        // Step 4 of 1.1: only inside the sandbox is there a network to take away. `run/` is new
        // with each attempt.
        let egress = match &launcher {
            Some(_) => Some(proxy(shared, entry, request, &dir).map_err(|e| {
                log!("cannot start the egress proxy: {e}");
                setup_failed()
            })?),
            None => None,
        };
        // Step 5 of 1.1. Without a sandbox, a build without targets starts nothing (10.1).
        let (targets, held_targets) = if launcher.is_some() {
            let made = Targets::new(&shared.data, entry.worker).map_err(|e| {
                log!("cannot prepare the targets of the self-check: {e}");
                setup_failed()
            })?;
            ((made.file.clone(), made.address), Some(made))
        } else {
            (shared.parts.targets(&dir).ok_or_else(setup_failed)?, None)
        };
        let skip = shared.parts.isolation_off();
        let binaries = shared.parts.variables();
        if skip && !binaries.iter().all(|(_, b)| shared.parts.may_skip(b)) {
            log!("isolation cannot be skipped for a configured agent");
            return Err(setup_failed());
        }
        // Step 6 of 1.1: only with a delegated subtree. The runtime holds the limits of a
        // container.
        let cgroup = match shared.parts.cgroups() {
            Some(cgroups) if launcher.is_some() && contained.is_none() => {
                let leaf = cgroups.leaf(entry.worker, &request.snapshot.limits);
                Some(Cgroup(leaf.map_err(|e| {
                    log!("cannot make the cgroup of a worker: {e}");
                    setup_failed()
                })?))
            }
            _ => None,
        };
        let stream = shared
            .parts
            .stream(&shared.spool, entry.stream, entry.worker);
        let stream = stream.map_err(|e| {
            if !full(&e) {
                fatal("cannot make a worker stream", &e);
            }
            spawn_failed()
        })?;
        Ok((
            targets,
            held_targets,
            (launcher, contained),
            egress,
            binaries,
            cgroup,
            stream,
            ignored_entries,
        ))
    })();
    let (
        (blocked_path, blocked_address),
        targets,
        (launcher, contained),
        egress,
        binaries,
        cgroup,
        stream,
        ignored_entries,
    ) = match prepared {
        Ok(prepared) => prepared,
        Err(failure) => return Err((Some(space), failure)),
    };
    let runtime = contained.as_ref().map(|(_, at)| at.clone());

    let mut record = Record {
        boot_id: shared.boot_id,
        machine_boot: shared.machine_boot.clone(),
        command: entry.command,
        attempt_dir: dir.clone(),
        process: None,
        runtime: runtime.clone(),
    };
    shared.keep_writing("cannot write a worker record", || {
        shared
            .parts
            .write_record(&shared.data, entry.worker, &record)
    });
    shared.keep_writing("cannot write commands.log", || {
        lock(&shared.journal).spawned(entry.command, record.runtime.as_ref())
    });
    if let Some(stop) = shutdown() {
        return Err((Some(space), stop));
    }

    let mut command = match (&launcher, contained) {
        (Some(daemon), Some((image, at))) => {
            let launch = container::Launch {
                worker: entry.worker,
                execution: entry.execution,
                node: shared.node_id,
                boot: shared.boot_id,
                parent: std::process::id(),
                runtime: at,
                image: image.clone(),
                attempt_dir: dir.clone(),
                adapter: adapter.health.framework_id.clone(),
                limits: request.snapshot.limits,
                home_files,
            };
            let mut command = shared.parts.contain(&launch, daemon);
            // As the launcher of `process` (C 1.2): `tree` knows it by this name, and it has
            // three pipes.
            command
                .arg0(LAUNCHER_ARG0)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            command
        }
        (Some(daemon), None) => {
            // Its environment is empty, and it builds the one of the worker itself (1.4).
            let launch = Launch {
                id: entry.worker.to_string(),
                parent: std::process::id(),
                faults: crate::failpoint::sandbox_faults(&|name| std::env::var_os(name)),
                cgroup: cgroup.as_ref().map(|c| c.0.dir().to_owned()),
                ..request.launch.clone()
            };
            launch.command(daemon)
        }
        (None, _) => direct(shared, entry, &dir, binaries),
    };
    let spawned = command
        .spawn()
        .map_err(|e| log!("cannot start the worker: {e}"))
        .ok()
        .and_then(|mut child| {
            let pipes = (
                child.stdin.take()?,
                child.stdout.take()?,
                child.stderr.take()?,
            );
            Some((child, pipes))
        });
    let Some((child, (mut stdin, stdout, stderr))) = spawned else {
        match &runtime {
            Some(_) => shared.parts.withdraw_contained("sandbox_setup_failed"),
            None if launcher.is_some() => shared.parts.withdraw("sandbox_setup_failed"),
            None => {}
        }
        return Err((Some(space), setup_failed()));
    };
    let pid = child.id();
    // Written by the run loop, so that the clocks run while it finds no room.
    record.process = tree::start_of(pid).map(|start| (pid, start));

    #[allow(unused_mut, reason = "only a test build changes the event")]
    let mut started =
        journal::worker_started(entry, pid, request.snapshot.isolation, ignored_entries);
    #[cfg(feature = "failpoints")]
    if shared.parts.isolation_off()
        && let Some(pb::platform_event::Payload::WorkerStarted(p)) = &mut started.payload
    {
        // Not a word of C2: the server refuses it, which is intended (10.1).
        p.isolation = "none".to_owned();
    }
    let (input, written) = mpsc::channel::<Vec<u8>>();
    // A rendezvous: not receiving is what stops the pipe.
    let (read, frames) = mpsc::sync_channel(0);
    let (redactor, worker) = (Arc::clone(&shared.redactor), entry.worker);
    let helpers: [Box<dyn FnOnce() + Send>; 3] = [
        Box::new(move || read_frames(stdout, &read)),
        Box::new(move || forward(stderr, &redactor, worker, &mut io::stderr())),
        Box::new(move || {
            for bytes in written {
                if stdin
                    .write_all(&bytes)
                    .and_then(|()| stdin.flush())
                    .is_err()
                {
                    break;
                }
            }
        }),
    ];
    for helper in helpers {
        // Never joined: a process that escaped can hold a pipe for ever.
        if let Err(e) = thread::Builder::new().spawn(helper) {
            fatal("cannot start a thread", &e);
        }
    }

    let start_frame = pb::IpcStart {
        ipc_version: IPC_VERSION,
        worker_id: entry.worker.to_string(),
        stream_id: entry.stream.to_string(),
        node_id: entry.node.to_string(),
        correlation_id: entry.correlation.to_string(),
        input: Some(pb::AgentExecutionInput {
            // `/work` is the attempt directory inside.
            workspace_path: match launcher {
                Some(_) => "/work".to_owned(),
                None => dir.to_string_lossy().into_owned(),
            },
            ..request.input.clone()
        }),
        policy_snapshot: request.snapshot_bytes.clone(),
        policy_snapshot_hash: request.snapshot_hash.clone(),
        // Empty without a sandbox: there is then nothing to relay.
        egress_proxy_url: match egress {
            Some(_) => PROXY_URL.to_owned(),
            None => String::new(),
        },
        sandbox_check_paths: vec![blocked_path.to_string_lossy().into_owned()],
        sandbox_check_address: blocked_address.to_string(),
        organization_id: entry.organization.to_string(),
        workspace_id: entry.workspace.to_string(),
        project_id: entry.project.to_string(),
        grace_ms: request.grace_ms,
        kill_grace_ms: request.kill_grace_ms,
    };
    let now = Instant::now();
    let limits = &request.snapshot.limits;
    let hard = Duration::from_millis(
        limits
            .wall_clock_seconds
            .saturating_mul(1000)
            .saturating_add(request.lease_ms)
            .saturating_add(request.grace_ms)
            .saturating_add(request.kill_grace_ms),
    );
    // Without a cgroup the daemon watches the processes below the launcher.
    let watch = (launcher.is_some() && cgroup.is_none() && runtime.is_none())
        .then(|| shared.parts.proc())
        .flatten()
        .map(|proc| Watch::new(proc, pid, limits));
    let run = Run {
        shared,
        entry: *entry,
        request,
        child,
        stream,
        input,
        start: Some(start_frame),
        frames: Some(frames),
        check: Check::new(*entry, limits.max_events, limits.max_event_bytes),
        pending: Vec::new(),
        since: now,
        retry_at: now,
        unsent: Some(started),
        send_again: now,
        unrecorded: Some(record),
        record_again: now,
        table: shared.parts.table(entry.worker),
        roots: tree::Roots::new(),
        held: None,
        announced: Vec::new(),
        began: now,
        hard: now.checked_add(hard),
        ended: None,
        dead: None,
        drained: false,
        after_death: 0,
        cancel_by: None,
        kill_again: None,
        facts: Facts::default(),
        launched: launcher.is_some(),
        runtime,
        seen: None,
        _targets: targets,
        cgroup,
        egress,
        watch,
        unlimited: false,
        used: Usage::default(),
    };
    Ok((space, run))
}

/// The start without a sandbox, which only a test build asks for.
fn direct(shared: &Shared, entry: &Entry, dir: &Path, binaries: Vec<(String, PathBuf)>) -> Command {
    let mut command = Command::new(&shared.worker);
    // The search of a later start goes by the arguments (WB-010 part C, section 7).
    if cfg!(target_os = "linux") {
        command.arg0(crate::sandbox::WORKER_ARG0);
    }
    command
        .args(["run", "--id", &entry.worker.to_string()])
        .args(crate::failpoint::worker_switches(
            shared.parts.isolation_off(),
        ))
        .env_clear()
        .envs(["PATH", "LANG"].iter().filter_map(|name| {
            let value = std::env::var_os(name)?;
            Some((*name, value))
        }))
        .env("HOME", dir.join("home"))
        .env("TMPDIR", dir.join("tmp"))
        .env("WB_OUTPUT_DIR", dir.join("out"))
        .envs(binaries)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    command
}

/// Step 5 of 1.1: what the self-check of the worker must not reach, proven from outside to be
/// there. The listener stays open until the worker has ended.
struct Targets {
    file: PathBuf,
    address: SocketAddr,
    _listener: TcpListener,
}

impl Targets {
    fn new(data: &Path, worker: Uuid) -> io::Result<Targets> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        TcpStream::connect_timeout(&address, Duration::from_secs(1))?;
        // A name of the probe's kind, so that the next start removes what a crash leaves.
        let file = data.join(format!("probe-{worker}"));
        std::fs::write(&file, "outside")?;
        Ok(Targets {
            file,
            address,
            _listener: listener,
        })
    }
}

impl Drop for Targets {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

/// The proxy on a socket in the `run/` of the attempt, bound through the held folder (section 5).
fn proxy(shared: &Shared, entry: &Entry, request: &Request, dir: &Path) -> io::Result<Egress> {
    let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let run = rustix::fs::open(dir.join("run"), flags, Mode::empty())?;
    Egress::start(
        &run,
        *entry,
        request.snapshot.network.clone(),
        request.snapshot.limits.max_policy_denials,
        Arc::clone(&shared.redactor),
    )
}

/// The leaf of one worker. Removed, with all that is still in it, however the attempt ends.
struct Cgroup(Leaf);

impl Drop for Cgroup {
    fn drop(&mut self) {
        if let Err(e) = self.0.remove() {
            log!("cannot remove the cgroup of a worker: {e}");
        }
    }
}

/// Section 6: the leaf names the outer process of the launcher and its child. Without that the
/// limits of the leaf hold nothing.
fn joined(leaf: &Path, outer: u32, proc: &Path) -> bool {
    let procs = std::fs::read_to_string(leaf.join("cgroup.procs")).unwrap_or_default();
    let pids: Vec<u32> = procs
        .split_ascii_whitespace()
        .filter_map(|pid| pid.parse().ok())
        .collect();
    let parent = |pid: &u32| {
        let stat = std::fs::read(proc.join(pid.to_string()).join("stat")).ok()?;
        Some(tree::parse_stat(&stat)?.1)
    };
    pids.contains(&outer) && pids.iter().any(|pid| parent(pid) == Some(outer))
}

/// Exit 71 is the launcher's alone: the sandbox was not built, and no worker ran (1.2).
fn launched_result(facts: &Facts) -> Option<Failure> {
    let not_built = facts.exit_code == Some(i32::from(sandbox::SETUP_FAILED));
    if not_built && !facts.end_stored {
        return Some(Failure::new("sandbox.setup_failed", "setup", false));
    }
    journal::result(facts)
}

struct Run<'a> {
    shared: &'a Shared,
    entry: Entry,
    request: &'a Request,
    child: Child,
    stream: Box<dyn Sink>,
    input: Sender<Vec<u8>>,
    /// Sent after `Hello`; `None` once it is sent.
    start: Option<pb::IpcStart>,
    /// `None`: stdout has ended, or the daemon reads no more.
    frames: Option<Receiver<Output>>,
    check: Check,
    /// Passed and not yet written.
    pending: Vec<pb::PlatformEvent>,
    since: Instant,
    retry_at: Instant,
    /// `WORKER_STARTED`, while the spool has no room for it; the clocks run meanwhile.
    unsent: Option<pb::PlatformEvent>,
    send_again: Instant,
    /// The record with the pid of the worker, while there is no room for it. A dead worker's pid
    /// is of no use, so it does not hold the end of the run.
    unrecorded: Option<Record>,
    record_again: Instant,
    table: tree::Table,
    /// What the looks before a kill found, for every look after it.
    roots: tree::Roots,
    /// `EXECUTION_COMPLETED`, which waits for its files.
    held: Option<pb::PlatformEvent>,
    announced: Vec<EvidenceCreatedPayload>,
    began: Instant,
    hard: Option<Instant>,
    /// The end event or the end of stdout.
    ended: Option<Instant>,
    dead: Option<Instant>,
    /// The tree was killed because the pipe of the dead worker stayed open.
    drained: bool,
    after_death: usize,
    cancel_by: Option<Instant>,
    /// Set by the first kill: when to kill again a worker that still lives.
    kill_again: Option<Instant>,
    /// `full` stands for a cut here; `exit_code` and `signal` come at the end.
    facts: Facts,
    /// Started through the launcher.
    launched: bool,
    /// The runtime of its container; `None`: `process`.
    runtime: Option<Socket>,
    /// The state of the container after the launcher mode ended.
    seen: Option<container::State>,
    /// Kept until the worker has ended.
    _targets: Option<Targets>,
    cgroup: Option<Cgroup>,
    egress: Option<Egress>,
    watch: Option<Watch>,
    /// The launcher did not join its cgroup: no limit holds (section 6).
    unlimited: bool,
    used: Usage,
}

impl Run<'_> {
    fn supervise(mut self, space: Box<dyn Space>) {
        loop {
            let now = Instant::now();
            if self.dead.is_none() && exited(&self.child) {
                self.dead = Some(now);
            }
            self.heed_stop(now);
            self.tell_started(now);
            self.record_pid(now);
            self.clocks(now);
            self.watched(now);
            self.watched_proxy();
            self.flush(now);
            if self.dead.is_some()
                && self.frames.is_none()
                && self.pending.is_empty()
                && self.unsent.is_none()
            {
                break;
            }
            match &self.frames {
                Some(frames) if self.pending.len() < GROUP => match frames.recv_timeout(TICK) {
                    Ok(Output::Frame(frame, size)) => self.frame(*frame, size),
                    Ok(Output::Bad) => self.break_off("worker.crashed", "protocol"),
                    Ok(Output::Cut) => log!("the last frame of a worker is incomplete"),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        self.frames = None;
                        self.ended.get_or_insert(Instant::now());
                    }
                },
                _ => thread::sleep(TICK),
            }
        }
        self.finish(space);
    }

    /// The look of the watchdog; it reads only every 2 s. After a stop there is nothing to add.
    fn watched(&mut self, now: Instant) {
        if self.dead.is_some() || self.kill_again.is_some() {
            return;
        }
        let Some(watch) = &mut self.watch else {
            return;
        };
        match watch.look(now) {
            Ok(None) => {}
            Ok(Some((code, reason))) => {
                let worker = self.entry.worker;
                log!("worker {worker}: stopped by the watchdog: {code} {reason}");
                self.facts
                    .stopped_for
                    .get_or_insert((code.as_str(), reason));
                self.stop_worker();
            }
            // The first two failed looks in a row; the third stops the worker.
            Err(e) => log!("worker {}: cannot watch its limits: {e}", self.entry.worker),
        }
    }

    /// Writes what the proxy reported, and stops the worker at `maxPolicyDenials`.
    fn watched_proxy(&mut self) {
        // A dead worker waits for the tick of `finish`, which comes after what a limit did: the
        // kernel's kill is not to be told as a violation.
        if self.tick_proxy() && self.dead.is_none() && self.over_denials() {
            self.frames = None;
            self.stop_worker();
        }
    }

    /// Writes what the proxy reported. `true`: `maxPolicyDenials` is reached.
    fn tick_proxy(&mut self) -> bool {
        let shared = self.shared;
        self.egress
            .as_mut()
            .is_some_and(|egress| egress.tick(shared))
    }

    /// At `maxPolicyDenials` no success counts. A first reason to stop stays; `true`: this is it.
    fn over_denials(&mut self) -> bool {
        self.held = None;
        let first = self.facts.stopped_for.is_none() && self.facts.shutdown.is_none();
        if first {
            self.facts.stopped_for = Some((VIOLATION, ""));
        }
        first
    }

    /// Whether the limits of the leaf hold the worker that just said `Hello`.
    fn held_by_its_limits(&self) -> bool {
        let Some(cgroup) = &self.cgroup else {
            return true;
        };
        let proc = self.shared.parts.proc();
        proc.is_some_and(|proc| joined(cgroup.0.dir(), self.child.id(), proc))
    }

    /// The leaf does not list the launcher.
    fn without_limits(&mut self) {
        // The kernel killed the whole leaf already, and that is why it lists nothing.
        if let Some(code) = self.cgroup.as_ref().and_then(|c| c.0.passed()) {
            self.break_off(code.as_str(), "");
            return;
        }
        log!("a worker is not in its cgroup");
        self.unlimited = true;
        self.break_off("sandbox.setup_failed", "setup");
    }

    /// When the worker is collected: what a limit did, what it used, and the leaf goes.
    fn end_limits(&mut self) {
        let Some(cgroup) = self.cgroup.take() else {
            self.used = self.watch.as_ref().map(Watch::usage).unwrap_or_default();
            return;
        };
        // With a reason of the daemon's own to stop it, its kill is no passed limit.
        if self.facts.stopped_for.is_none()
            && self.facts.shutdown.is_none()
            && let Some(code) = cgroup.0.passed()
        {
            self.facts.stopped_for = Some((code.as_str(), ""));
        }
        self.used = cgroup.0.usage();
    }

    fn hello_pid(&self) -> u32 {
        if self.launched { 1 } else { self.child.id() }
    }

    fn worker(&self) -> tree::Worker {
        tree::Worker {
            pid: self.child.id(),
            start: None,
        }
    }

    fn tell_started(&mut self, now: Instant) {
        if now < self.send_again {
            return;
        }
        if let Some(event) = &self.unsent {
            if self.shared.try_daemon_append(vec![event.clone()]) {
                self.unsent = None;
            } else {
                self.send_again = now + RETRY_FULL;
            }
        }
    }

    fn record_pid(&mut self, now: Instant) {
        if self.dead.is_some() || now < self.record_again {
            return;
        }
        if let Some(record) = &self.unrecorded {
            let shared = self.shared;
            match shared
                .parts
                .write_record(&shared.data, self.entry.worker, record)
            {
                Ok(()) => self.unrecorded = None,
                Err(e) if full(&e) => self.record_again = now + RETRY_FULL,
                Err(e) => fatal("cannot write a worker record", &e),
            }
        }
    }

    fn out(&self) -> PathBuf {
        self.shared.dir_of(&self.entry.name()).join("out")
    }

    fn kill_tree(&mut self) -> bool {
        let (out, worker) = (self.out(), self.worker());
        self.shared
            .parts
            .kill(&mut self.table, &out, Some(&worker), &mut self.roots)
    }

    /// A look at the process table first: once the worker is dead, nothing names a child of it
    /// that left its group and its environment. The look holds the kill back 1 s at the most. Then
    /// the worker alone, which needs no table, then the tree. All again after a while, for as long
    /// as the worker lives.
    /// ponytail: a child that no look saw, because the table was not read in time or it came
    /// after, is still unnamed; the sandbox of part C holds those.
    fn stop_worker(&mut self) {
        let (out, worker) = (self.out(), self.worker());
        tree::look(&mut self.table, &out, Some(&worker), &mut self.roots);
        self.shared.parts.kill_worker(&mut self.child);
        self.kill_tree();
        self.kill_again = Some(Instant::now() + self.shared.timing.kill_again);
    }

    /// Stops reading and kills the tree; the first reason stays.
    fn break_off(&mut self, code: &'static str, reason: &'static str) {
        self.facts.stopped_for.get_or_insert((code, reason));
        // A success that a broken rule follows is no success.
        self.held = None;
        self.frames = None;
        self.stop_worker();
    }

    fn heed_stop(&mut self, now: Instant) {
        let Some(&(_, reason)) = self.shared.stop.get() else {
            return;
        };
        if self.facts.shutdown.is_some() || self.dead.is_some() {
            return;
        }
        self.facts.shutdown = Some(reason);
        if self.start.is_some() {
            // No `Hello` yet: nothing to cancel.
            self.frames = None;
            self.stop_worker();
            return;
        }
        let grace = self.request.grace_ms.min(STOP_GRACE_MAX_MS);
        let kill_grace = self.request.kill_grace_ms.min(STOP_KILL_MAX_MS);
        self.send(Frame::Cancel(pb::IpcCancel {
            reason: "node_shutdown".to_owned(),
            grace_ms: grace,
            kill_grace_ms: kill_grace,
        }));
        self.cancel_by = now.checked_add(Duration::from_millis(grace + kill_grace));
    }

    fn clocks(&mut self, now: Instant) {
        let timing = self.shared.timing;
        // Dead: only its pipe can still be open.
        if let Some(at) = self.dead {
            if self.frames.is_some() && now >= at + timing.drain {
                if !self.drained {
                    self.drained = true;
                    self.kill_tree();
                } else if now >= at + 2 * timing.drain + timing.exit {
                    log!("a process outside the tree holds the pipe of a worker");
                    self.frames = None;
                }
            }
            return;
        }
        // A kill that has not ended it yet.
        if let Some(at) = self.kill_again {
            if now >= at {
                self.stop_worker();
            }
            return;
        }
        if self.hard.is_some_and(|at| now >= at) {
            // The rest of its pipe is still read.
            self.facts.stopped_for = Some(("limit.wall_clock", ""));
            self.stop_worker();
        } else if self.cancel_by.is_some_and(|at| now >= at) {
            self.cancel_by = None;
            self.stop_worker();
        } else if self.ended.is_some_and(|at| now >= at + timing.exit) {
            self.facts.stopped_for = Some(("worker.crashed", "hung"));
            self.stop_worker();
        } else if self.start.is_some() && now >= self.began + self.hello_limit() {
            self.break_off("worker.crashed", "protocol");
        }
    }

    fn hello_limit(&self) -> Duration {
        let calls = self
            .runtime
            .as_ref()
            .map_or(0, |_| container::RUNTIME_CALLS);
        self.shared.timing.hello + container::CALL_LIMIT * calls
    }

    /// The writer thread owns the pipe, so this never blocks.
    fn send(&self, frame: Frame) {
        let body = pb::WorkerIpc { frame: Some(frame) }.encode_to_vec();
        let mut bytes = u32::try_from(body.len())
            .unwrap_or(u32::MAX)
            .to_be_bytes()
            .to_vec();
        bytes.extend(body);
        // The writer is gone only when the worker is.
        let _ = self.input.send(bytes);
    }

    fn frame(&mut self, frame: Frame, size: usize) {
        if self.dead.is_some() {
            self.after_death += size;
            if self.after_death > AFTER_DEATH_MAX {
                return self.break_off("worker.crashed", "protocol");
            }
        }
        if self.start.is_some() {
            return match frame {
                // Process 1 of its namespace inside the sandbox.
                Frame::Hello(h) if h.ipc_version == IPC_VERSION && h.pid == self.hello_pid() => {
                    if !self.held_by_its_limits() {
                        self.without_limits();
                    } else if let Some(start) = self.start.take() {
                        self.send(Frame::Start(start));
                    }
                }
                _ => self.break_off("worker.crashed", "protocol"),
            };
        }
        let Frame::Event(raw) = frame else {
            return self.break_off("worker.crashed", "protocol");
        };
        let shared = self.shared;
        let taken = |id| lock(&shared.journal).knows(id);
        match self.check.event(raw, &shared.redactor, &taken) {
            Ok(good) => self.passed(good),
            Err(Broken::Limit) => self.break_off("limit.output", ""),
            Err(Broken::Protocol(rule)) => {
                log!("a worker broke a rule of its frames: {rule}");
                self.break_off("worker.crashed", "protocol");
            }
        }
    }

    fn passed(&mut self, good: Good) {
        if good.ends() {
            self.ended.get_or_insert(Instant::now());
        }
        self.announced.extend(good.evidence);
        if good.event_type == EventType::ExecutionCompleted {
            self.held = Some(good.event);
        } else if self.facts.full {
            // Checked, and not stored.
            self.lost(&good.event);
        } else {
            if self.pending.is_empty() {
                self.since = Instant::now();
            }
            self.pending.push(good.event);
        }
    }

    fn lost(&mut self, event: &pb::PlatformEvent) {
        if let Some(pb::platform_event::Payload::ExecutionFailed(p)) = &event.payload {
            self.facts.lost_code = p.error.as_ref().map(|e| e.code.clone());
        }
    }

    fn flush(&mut self, now: Instant) {
        let ends = self.pending.last().is_some_and(is_end);
        // Also for a dead worker: its pipe is read in groups, not one write for each event.
        let due = ends
            || self.frames.is_none()
            || self.pending.len() >= GROUP
            || now >= self.since + GROUP_AFTER;
        if self.pending.is_empty() || !due || now < self.retry_at {
            return;
        }
        // A dead worker sends no more: what it left is written above the cap too.
        let written = if self.dead.is_some() {
            self.stream.append_rest(&self.pending)
        } else {
            self.stream.append(&self.pending)
        };
        match written {
            Ok(()) => {
                self.facts.end_stored |= ends;
                self.pending.clear();
            }
            Err(e) if !full(&e) => fatal("cannot write the stream of a worker", &e),
            // Alive: the events wait, and the pipe with them.
            Err(_) if self.dead.is_none() => self.retry_at = now + RETRY_FULL,
            Err(e) => self.cut(&e),
        }
    }

    /// The disk is full: the stream of a dead worker ends at what is written.
    fn cut(&mut self, error: &io::Error) {
        log!(
            "worker {}: stream cut at {}: {error}",
            self.entry.worker,
            self.stream.last()
        );
        self.facts.full = true;
        for event in std::mem::take(&mut self.pending) {
            self.lost(&event);
        }
    }

    /// Nothing of the worker's stdout is left to read and it has ended.
    fn finish(mut self, space: Box<dyn Space>) {
        let shared = self.shared;
        let mut told = false;
        while !self.kill_tree() {
            if !told {
                log!(
                    "a process of worker {} survives its kill",
                    self.entry.worker
                );
                told = true;
            }
            // Record, workspace and slot stay; a stop leaves the attempt to the next start.
            if !self.wait_again() {
                return;
            }
        }
        let status = self.child.wait();
        let status = status.unwrap_or_else(|e| fatal("cannot collect the worker", &e));
        // Only now, with the launcher mode collected, may "gone" count (part D, 1.6). Until the
        // runtime confirms it no file of the attempt is read and nothing is deleted.
        if let Some(at) = self.runtime.clone() {
            let name = Name::of(self.entry.worker);
            let mut told = false;
            while let Err(e) =
                contained::end(&*shared.parts, &at, shared.node_id, &name, &mut self.seen)
            {
                if !told {
                    log!(
                        "worker {}: cannot confirm the end of its container: {e}",
                        self.entry.worker
                    );
                    shared.unconfirmed(self.entry.command, Some(at.path.clone()));
                    told = true;
                }
                if !self.wait_again() {
                    return;
                }
            }
            shared.unconfirmed(self.entry.command, None);
        }
        self.end_limits();
        // The tree is gone: the proxy stops, so the count is final before the success that is held
        // gets written.
        if self
            .egress
            .as_mut()
            .is_some_and(|egress| egress.stop(shared))
        {
            self.over_denials();
        }
        if !self.evidence(space.as_ref()) {
            log!(
                "worker {}: the stop left no time for its files",
                self.entry.worker
            );
            return;
        }
        let name = self.entry.name();
        let mut space = Some(space);
        // Writes the last `policy.denied`, so that it stands before `WORKER_EXITED`.
        if let Some(egress) = self.egress.take() {
            egress.finish(shared, &mut space);
        }
        self.conclude(status, &mut space);
        if let Some(space) = space {
            shared.drop_workspace(name, space);
        }
    }

    /// The pause before another try to end an attempt. `false`: a stop came.
    fn wait_again(&mut self) -> bool {
        let again = Instant::now() + self.shared.timing.survivor;
        while Instant::now() < again {
            if self.shared.stop.get().is_some() {
                return false;
            }
            // The proxy still serves what survives.
            self.tick_proxy();
            thread::sleep(TICK);
        }
        true
    }

    /// Copies the announced files, the two that a success needs first, and writes a held success.
    /// False when a stop ran out of time before those two: the attempt stays open.
    fn evidence(&mut self, space: &dyn Space) -> bool {
        let shared = self.shared;
        let began = Instant::now();
        let stopped = || {
            shared
                .stop
                .get()
                .is_some_and(|&(at, _)| Instant::now() >= copy_deadline(began, at))
        };
        let mut announced = std::mem::take(&mut self.announced);
        if announced.is_empty() && self.held.is_none() {
            return true;
        }
        let required = |path: &str| path == RESULT || path == TRANSCRIPT;
        announced.sort_by_key(|p| !required(&p.logical_path));
        let split = announced.partition_point(|p| required(&p.logical_path));
        let mut copier = space
            .evidence(
                &shared.data.join("artifacts"),
                self.entry.execution,
                Arc::clone(&shared.redactor),
                self.request.snapshot.limits.max_artifact_bytes,
            )
            .map_err(|e| {
                log!("cannot open the artifact folder: {e}");
                self.facts.full |= full(&e) && self.held.is_some();
            })
            .ok();
        let (mut result, mut transcript, mut out_of_time) = (false, false, false);
        let mut copy = |declared: &EvidenceCreatedPayload| {
            let copied = copier.as_mut().map(|c| c.collect(declared, &stopped));
            if let Some(Err(why)) = &copied {
                log!("an evidence file is not copied: {why:?}");
            }
            copied
        };
        for declared in &announced[..split] {
            match copy(declared) {
                Some(Ok(())) if declared.logical_path == RESULT => result = true,
                Some(Ok(())) => transcript = true,
                Some(Err(Refused::Stopped)) => out_of_time = true,
                Some(Err(Refused::Disk(e))) if full(&e) => {
                    self.facts.full |= self.held.is_some();
                }
                _ => {}
            }
        }
        if let Some(event) = self.held.take() {
            if result && transcript {
                if !self.facts.full {
                    // Its numbers follow what is written: `pending` is empty here.
                    match self.stream.append_rest(std::slice::from_ref(&event)) {
                        Ok(()) => self.facts.end_stored = true,
                        Err(e) if full(&e) => self.cut(&e),
                        Err(e) => fatal("cannot write the stream of a worker", &e),
                    }
                }
            } else if out_of_time {
                return false;
            } else {
                self.facts.held_back = Some(if result {
                    "transcript_missing"
                } else {
                    "result_missing"
                });
            }
        }
        for declared in &announced[split..] {
            copy(declared);
        }
        true
    }

    fn conclude(self, status: ExitStatus, space: &mut Option<Box<dyn Space>>) {
        let mut facts = self.facts;
        facts.exit_code = status.code();
        facts.signal = status.signal().map(signal_name);
        let failure = if self.unlimited {
            // No limit held: as a sandbox that was not built.
            Some(Failure::new("sandbox.setup_failed", "setup", false))
        } else if self.runtime.is_some() {
            contained::result(&mut facts, self.seen.unwrap_or(container::State::Gone))
        } else if self.launched {
            launched_result(&facts)
        } else {
            journal::result(&facts)
        };
        // Code 71 or exit 30: the sandbox itself may be the fault (1.1).
        if let Some(f) = &failure
            && self.launched
            && f.code == "sandbox.setup_failed"
        {
            let reason = match f.reason.as_str() {
                "self_check" => "self_check_failed",
                _ => "sandbox_setup_failed",
            };
            match self.runtime {
                Some(_) => self.shared.parts.withdraw_contained(reason),
                None => self.shared.parts.withdraw(reason),
            }
        }
        if failure.is_none() && status.code().is_none_or(|c| !matches!(c, 0 | 10 | 11)) {
            log!("worker {}: ended with {status}", self.entry.worker);
        }
        let ended = Ended {
            cpu_ms: self.used.cpu_ms,
            max_rss_bytes: self.used.max_memory_bytes,
            exited_event: Some(Uuid::now_v7()),
            failed_event: failure.as_ref().map(|_| Uuid::now_v7()),
            occurred_at: journal::now(),
            duration_ms: u64::try_from(self.began.elapsed().as_millis()).unwrap_or(u64::MAX),
            exit_code: facts.exit_code,
            signal: facts.signal,
            final_worker_seq: self.stream.last(),
            last_read_seq: facts.full.then_some(self.check.last),
            failure,
        };
        self.shared.conclude(&self.entry, &ended, space);
    }
}

/// When a stop ends the copy: 10 s after the later of its start and the stop, within the limit of
/// the stop.
fn copy_deadline(began: Instant, stop: Instant) -> Instant {
    (began.max(stop) + COPY_AT_STOP).min(stop + STOP_LIMIT)
}

fn is_end(event: &pb::PlatformEvent) -> bool {
    use pb::platform_event::Payload as P;
    matches!(
        event.payload,
        Some(P::ExecutionCompleted(_) | P::ExecutionFailed(_) | P::ExecutionCancelled(_))
    )
}

/// Ended and not yet collected: until then its pid and group stay its own.
fn exited(child: &Child) -> bool {
    let id = WaitId::Pid(Pid::from_child(child));
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    !matches!(waitid(id, options), Ok(None))
}

pub(super) fn signal_name(signal: i32) -> String {
    match signal {
        2 => "SIGINT".to_owned(),
        6 => "SIGABRT".to_owned(),
        9 => "SIGKILL".to_owned(),
        11 => "SIGSEGV".to_owned(),
        15 => "SIGTERM".to_owned(),
        n => n.to_string(),
    }
}

enum Output {
    /// The frame and the bytes it took.
    Frame(Box<Frame>, usize),
    /// Too long, not a `WorkerIpc`, or without content.
    Bad,
    /// The pipe ended inside a frame.
    Cut,
}

fn read_frame(from: &mut impl Read) -> Option<Output> {
    let mut length = Vec::new();
    from.by_ref().take(4).read_to_end(&mut length).ok()?;
    let Ok(length) = <[u8; 4]>::try_from(length.as_slice()) else {
        return (!length.is_empty()).then_some(Output::Cut);
    };
    let length = u32::from_be_bytes(length) as usize;
    if length > FRAME_MAX {
        return Some(Output::Bad);
    }
    let mut body = Vec::new();
    from.by_ref()
        .take(length as u64)
        .read_to_end(&mut body)
        .ok()?;
    if body.len() < length {
        return Some(Output::Cut);
    }
    let frame = pb::WorkerIpc::decode(body.as_slice()).ok();
    Some(frame.and_then(|m| m.frame).map_or(Output::Bad, |frame| {
        Output::Frame(Box::new(frame), 4 + length)
    }))
}

/// Ends by dropping the sender: at the end of the pipe, after a bad frame, or when the attempt no
/// longer listens.
fn read_frames(mut from: impl Read, to: &SyncSender<Output>) {
    while let Some(output) = read_frame(&mut from) {
        let last = !matches!(output, Output::Frame(..));
        if to.send(output).is_err() || last {
            break;
        }
    }
}

/// The stderr of the worker, read to its end: the first MiB goes on, redacted and escaped.
fn forward(mut from: impl Read, redactor: &Redactor, worker: Uuid, to: &mut impl Write) {
    let mut lines = Lines {
        prefix: format!("worker {worker}: "),
        to,
        line: Vec::new(),
    };
    let mut clean = redactor.stream();
    let mut left = STDERR_MAX;
    let mut block = [0; 8192];
    loop {
        let read = match from.read(&mut block) {
            Ok(0) | Err(_) => break,
            Ok(n) => n.min(left),
        };
        left -= read;
        if read > 0 {
            // A failed write of the log changes nothing; the pipe is still read.
            let _ = clean.push(&block[..read], &mut lines);
        }
    }
    let _ = clean.finish(&mut lines);
    if !lines.line.is_empty() {
        let _ = lines.send();
    }
}

/// The most bytes of one line of stderr.
const LINE_MAX: usize = 4096;

/// Whole lines only, each with the prefix, cut at 4 KiB, and every byte that is not printable
/// ASCII escaped: no rest of a line can pass for a line of the daemon.
struct Lines<'a, W> {
    prefix: String,
    to: &'a mut W,
    /// Not yet written: no line has ended.
    line: Vec<u8>,
}

impl<W: Write> Lines<'_, W> {
    /// One write, so that no line of another thread lands inside it.
    fn send(&mut self) -> io::Result<()> {
        let mut out = self.prefix.clone().into_bytes();
        for b in self.line.drain(..) {
            match b {
                b'\t' | b' '..=b'~' => out.push(b),
                _ => write!(out, "\\x{b:02x}")?,
            }
        }
        out.push(b'\n');
        self.to.write_all(&out)
    }
}

impl<W: Write> Write for Lines<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for &b in bytes {
            if b != b'\n' {
                self.line.push(b);
            }
            if b == b'\n' || self.line.len() == LINE_MAX {
                self.send()?;
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};

    use serde_json::json;

    use super::super::journal::Journal;
    use super::super::testing::{
        Events, Node, Options, Order, command, daemon_events, exited as exit_of, frames, order,
        shared, told,
    };
    use super::*;
    use crate::egress::unanswered;
    use crate::identity::testing::TempDir;

    /// `hello`, `Start`, the frames of `run`, then `rest`.
    fn replay(node: &Node, run: &[pb::PlatformEvent], rest: &str) {
        node.file("run", &frames(run));
        node.worker(&format!("hello(); start(); events('run'); {rest}"));
    }

    fn success(events: &mut Events) -> Vec<pb::PlatformEvent> {
        vec![
            events.started(),
            events.evidence("logs/a.txt", "a"),
            events.evidence("result.json", "{}"),
            events.evidence("transcript.ndjson", "{}"),
            events.completed(json!({"ok": true})),
        ]
    }

    fn numbers(events: &[pb::PlatformEvent]) -> Vec<u64> {
        events.iter().map(|e| e.sequence).collect()
    }

    fn ignored_entries(events: &[pb::PlatformEvent]) -> Option<u64> {
        events.iter().find_map(|e| {
            if let Some(pb::platform_event::Payload::WorkerStarted(started)) = &e.payload {
                started.ignored_entries
            } else {
                None
            }
        })
    }

    fn ran(node: &Node) -> Vec<String> {
        node.dispatch(command(1));
        node.wait();
        node.told()
    }

    fn quick() -> Timing {
        Timing {
            kill_again: Duration::from_millis(100),
            survivor: Duration::from_millis(100),
            sweep_budget: Duration::from_secs(30),
            sweep_again: Duration::from_secs(60),
            exit: Duration::from_millis(300),
            drain: Duration::from_millis(500),
            // A slow machine can take long to start the worker: only a test of the `Hello` limit
            // shortens it.
            ..Timing::default()
        }
    }

    /// For a worker that never says `Hello`.
    fn quick_hello() -> Timing {
        Timing {
            hello: Duration::from_secs(2),
            ..quick()
        }
    }

    fn with_timing() -> Node {
        Node::with(Options {
            timing: quick(),
            ..Options::default()
        })
    }

    #[test]
    fn a_success_with_its_files_is_stored_whole_and_cleaned_up() {
        let node = Node::new();
        replay(&node, &success(&mut Events::new()), "exit 0;");
        assert_eq!(ran(&node), ["accepted", "started", "exited"]);
        let stored = node.worker_events();
        assert_eq!(numbers(&stored), [1, 2, 3, 4, 5]);
        assert_eq!(exit_of(&node.daemon_events()).final_worker_seq, 5);
        assert_eq!(exit_of(&node.daemon_events()).exit_code, Some(0));
        assert_eq!(node.states(), ["accepted", "spawned", "ended", "closed"]);
        let mut log = lock(&node.stand.log).clone();
        log.retain(|l| l != "write");
        assert_eq!(
            log,
            [
                "move AGENTS.md",
                "collect result.json",
                "collect transcript.ndjson",
                "collect logs/a.txt",
                "delete",
            ]
        );
        assert!(
            !node
                .tmp
                .path()
                .join("workers")
                .read_dir()
                .unwrap()
                .any(|_| true)
        );
        assert_eq!(node.shared.slots.lock().unwrap().names.len(), 0);
    }

    #[test]
    fn a_success_without_a_required_file_is_held_back() {
        for (path, reason) in [
            ("result.json", "result_missing"),
            ("transcript.ndjson", "transcript_missing"),
        ] {
            let node = Node::new();
            lock(&node.stand.refuse).insert(path.to_owned(), "changed");
            replay(&node, &success(&mut Events::new()), "exit 0;");
            assert_eq!(
                ran(&node)[2..],
                [
                    "exited".to_owned(),
                    format!("failed evidence.missing {reason} true")
                ]
            );
            assert_eq!(numbers(&node.worker_events()), [1, 2, 3, 4]);
            assert_eq!(exit_of(&node.daemon_events()).final_worker_seq, 4);
        }
    }

    #[test]
    fn a_worker_that_ended_its_run_is_not_judged_by_its_exit() {
        for (rest, timing) in [("exit 3;", Timing::default()), ("sleep 60;", quick())] {
            let node = Node::with(Options {
                timing,
                ..Options::default()
            });
            let mut events = Events::new();
            replay(&node, &[events.failed()], rest);
            assert_eq!(ran(&node), ["accepted", "started", "exited"]);
            assert_eq!(numbers(&node.worker_events()), [1]);
        }
        // A success is written also when the worker had to be killed.
        let node = with_timing();
        replay(&node, &success(&mut Events::new()), "sleep 60;");
        assert_eq!(ran(&node), ["accepted", "started", "exited"]);
        assert_eq!(numbers(&node.worker_events()), [1, 2, 3, 4, 5]);
        assert_eq!(
            exit_of(&node.daemon_events()).signal.as_deref(),
            Some("SIGKILL")
        );
    }

    #[test]
    fn a_worker_without_an_end_event_is_judged_by_its_exit() {
        for (rest, expected) in [
            ("exit 0;", "failed worker.crashed exit_without_result true"),
            ("exit 30;", "failed sandbox.setup_failed self_check false"),
            ("exit 31;", "failed worker.crashed exit false"),
            ("exit 70;", "failed worker.crashed exit true"),
            ("kill 'KILL', $$;", "failed worker.crashed signal true"),
        ] {
            let node = Node::new();
            let mut events = Events::new();
            replay(&node, &[events.started()], rest);
            assert_eq!(ran(&node)[2..], ["exited", expected], "{rest}");
        }
    }

    /// A node whose "launcher" is the worker script: it gets the arguments of the launcher, and
    /// speaks as process 1.
    fn launched(body: &str) -> Node {
        launched_with(body, Options::default())
    }

    fn launched_with(body: &str, options: Options) -> Node {
        // The proxy of a launched attempt binds a socket in `run/`.
        let node = Node::with(Options {
            short: true,
            ..options
        });
        node.stand.proven.store(true, Ordering::SeqCst);
        node.worker(body);
        *node.stand.launcher.lock().unwrap() = Some(node.tmp.path().join("worker"));
        node
    }

    #[test]
    fn an_attempt_starts_through_the_launcher_with_its_arguments_and_targets() {
        let node = launched(
            "spit(\"$dir/args\", join(\"\\n\", @ARGV)); hello(1); spit(\"$dir/start\", start());
             spit(\"$dir/probes\", join(\"\\n\", glob(\"$dir/probe-*\"))); exit 0;",
        );
        let told = ran(&node);
        assert_eq!(
            told.last().unwrap(),
            "failed worker.crashed exit_without_result true"
        );
        let tmp = node.tmp.path();
        let args = fs::read_to_string(tmp.join("args")).unwrap();
        let args: Vec<&str> = args.lines().collect();
        let after = |flag: &str| args[args.iter().position(|a| *a == flag).unwrap() + 1];
        assert_eq!(args[..2], ["sandbox-launcher", "--id"]);
        assert_eq!(after("--parent"), std::process::id().to_string());
        assert!(Path::new(after("--dir")).starts_with(tmp.join("work")));
        assert!(args.contains(&"--max-file-bytes"));
        let start = fs::read(tmp.join("start")).unwrap();
        let has = |text: &[u8]| start.windows(text.len()).any(|w| w == text);
        // `/work` is the workspace inside; the path of the host is not in the frame.
        assert!(has(b"\x05/work"));
        assert!(!has(after("--dir").as_bytes()));
        // The target of the self-check stood while the worker ran, and is gone after it.
        let probe = fs::read_to_string(tmp.join("probes")).unwrap();
        assert!(Path::new(&probe).starts_with(tmp), "{probe}");
        assert!(!Path::new(&probe).exists());
        assert!(node.stand.withdrawn.lock().unwrap().is_empty());
    }

    #[test]
    fn inside_the_sandbox_only_process_1_says_hello() {
        let node = launched("hello(); start(); exit 0;");
        let told = ran(&node);
        assert_eq!(told.last().unwrap(), "failed worker.crashed protocol true");
    }

    /// 1.1: after code 71, exit 30 or a launcher that does not start, the profile is out.
    #[test]
    fn a_failure_of_the_sandbox_itself_withdraws_the_profile() {
        let (built, checked) = ("sandbox_setup_failed", "self_check_failed");
        let setup = "failed sandbox.setup_failed setup false";
        let self_check = "failed sandbox.setup_failed self_check false";
        for (body, expected, withdrawn) in [
            ("exit 71;", setup, vec![built]),
            ("exit 30;", self_check, vec![checked]),
            ("exit 31;", "failed worker.crashed exit false", vec![]),
        ] {
            let node = launched(body);
            assert_eq!(ran(&node).last().unwrap(), expected, "{body}");
            assert_eq!(*node.stand.withdrawn.lock().unwrap(), withdrawn, "{body}");
        }
        let node = launched("exit 0;");
        *node.stand.launcher.lock().unwrap() = Some(node.tmp.path().join("missing"));
        let told = ran(&node);
        assert_eq!(
            told.last().unwrap(),
            "failed sandbox.setup_failed setup false"
        );
        assert_eq!(*node.stand.withdrawn.lock().unwrap(), [built]);
        // Without the launcher the code says nothing of a sandbox.
        let node = Node::new();
        node.worker("exit 71;");
        assert_eq!(
            ran(&node).last().unwrap(),
            "failed worker.crashed exit true"
        );
    }

    /// A launched node with a subtree in folders. The script gets `$leaf` and writes there what
    /// the kernel would.
    fn limited(body: &str) -> Node {
        limited_with(body, Options::default())
    }

    fn limited_with(body: &str, options: Options) -> Node {
        let prelude = "my %a = (map { $ARGV[$_] => $ARGV[$_ + 1] } grep { $ARGV[$_] =~ /^--/ } 0 .. $#ARGV - 1);
             my $leaf = $a{'--cgroup'};
             sub join_with_child {
                 mkdir \"$dir/proc/999999\";
                 spit(\"$dir/proc/999999/stat\", \"999999 (w) S $$ \" . ('1 ' x 20));
                 spit(\"$leaf/cgroup.procs\", \"$$\\n999999\\n\");
             }";
        let node = launched_with(&format!("{prelude}\n{body}"), options);
        let unit = node.tmp.path().join("cgroup/unit");
        let proc = node.tmp.path().join("proc");
        fs::create_dir_all(&unit).unwrap();
        fs::create_dir_all(proc.join("self")).unwrap();
        fs::write(unit.join("cgroup.controllers"), "memory pids cpu").unwrap();
        fs::write(proc.join("self/cgroup"), "0::/unit\n").unwrap();
        let cgroups =
            crate::limits::Cgroups::start(&node.tmp.path().join("cgroup"), &proc).unwrap();
        assert!(node.stand.cgroups.set(cgroups).is_ok());
        node.stand.proc.set(proc).unwrap();
        node
    }

    /// The folder of the one leaf that was made.
    fn leaf_of(node: &Node) -> PathBuf {
        let unit = node.tmp.path().join("cgroup/unit");
        let leaves: Vec<PathBuf> = fs::read_dir(unit)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .starts_with("worker-")
            })
            .collect();
        assert_eq!(leaves.len(), 1, "{leaves:?}");
        leaves[0].clone()
    }

    const OOM: &str = "spit(\"$leaf/memory.events\", \"oom 1\\noom_kill 1\\n\");
        spit(\"$leaf/cpu.stat\", \"usage_usec 5000\\n\");
        spit(\"$leaf/memory.peak\", \"77\\n\");";

    #[test]
    fn a_worker_in_its_cgroup_gets_the_limits_and_its_usage_is_reported() {
        let node = limited(&format!(
            "join_with_child(); hello(1); start(); {OOM} kill 'KILL', $$;"
        ));
        assert_eq!(ran(&node).last().unwrap(), "failed limit.memory - true");
        let leaf = leaf_of(&node);
        let memory = fs::read_to_string(leaf.join("memory.max")).unwrap();
        assert!(memory.parse::<u64>().unwrap() >= 64 << 20, "{memory}");
        let usage = exit_of(&node.daemon_events())
            .resource_usage
            .clone()
            .unwrap();
        assert_eq!((usage.cpu_ms, usage.max_rss_bytes), (Some(5), Some(77)));
        // The folder stands in for the kernel and cannot be removed; the kill was asked for.
        assert_eq!(fs::read_to_string(leaf.join("cgroup.kill")).unwrap(), "1");
    }

    /// The daemon had its own reason first: what the kernel counted is not the reason.
    #[test]
    fn a_stop_of_the_daemon_is_not_recorded_as_a_passed_limit() {
        let node = limited(&format!(
            "join_with_child(); hello(1); start(); {OOM} hello(1); sleep 60;"
        ));
        assert_eq!(
            ran(&node).last().unwrap(),
            "failed worker.crashed protocol true"
        );
    }

    #[test]
    fn a_launcher_that_is_not_in_its_cgroup_gets_no_start() {
        // No child of it is listed, or it is not listed itself.
        for listed in ["$$", "999999"] {
            let node = limited(&format!(
                "join_with_child(); spit(\"$leaf/cgroup.procs\", \"{listed}\\n\"); hello(1);
                 start(); spit(\"$dir/started\", ''); sleep 60;"
            ));
            let told = ran(&node);
            assert_eq!(
                told.last().unwrap(),
                "failed sandbox.setup_failed setup false",
                "{listed}"
            );
            assert!(!node.tmp.path().join("started").exists(), "{listed}");
            assert_eq!(
                *node.stand.withdrawn.lock().unwrap(),
                ["sandbox_setup_failed"]
            );
        }
    }

    /// Step 6: one policy must not turn the node off.
    #[test]
    fn a_cgroup_that_cannot_be_made_refuses_the_execution_only() {
        let node = limited("spit(\"$dir/started\", ''); exit 0;");
        fs::remove_dir_all(node.tmp.path().join("cgroup/unit")).unwrap();
        // The workspace stays, so that its socket can be asked.
        lock(&node.stand.refuse).insert("delete".to_owned(), "stuck");
        node.stand.sweep_hangs.store(true, Ordering::SeqCst);
        assert_eq!(
            ran(&node).last().unwrap(),
            "failed sandbox.setup_failed setup false"
        );
        assert!(!node.tmp.path().join("started").exists());
        assert!(node.stand.withdrawn.lock().unwrap().is_empty());
        // The proxy ran already: its socket is there, and nobody answers any more.
        let socket = socket(&node);
        assert!(socket.exists());
        assert!(unanswered(&socket));
    }

    #[test]
    fn three_failed_looks_of_the_watchdog_stop_the_worker() {
        let node = launched("hello(1); start(); sleep 60;");
        node.stand
            .proc
            .set(node.tmp.path().join("no-proc"))
            .unwrap();
        let began = Instant::now();
        assert_eq!(
            ran(&node).last().unwrap(),
            "failed worker.crashed watchdog true"
        );
        // Three looks, 2 s apart.
        assert!(began.elapsed() >= Duration::from_secs(4));
    }

    /// The proxy's socket of the first attempt.
    fn socket(node: &Node) -> std::path::PathBuf {
        let name = super::super::testing::entry(1).name();
        node.tmp
            .path()
            .join("work")
            .join(name)
            .join("run/proxy.sock")
    }

    /// Section 5: the proxy stops when the tree is dead, so nothing counts while the files are
    /// copied.
    #[test]
    fn the_proxy_is_stopped_before_the_files_are_copied() {
        let node = launched("hello(1); start(); events('run'); exit 0;");
        node.file("run", &frames(&success(&mut Events::new())));
        let (socket, asked) = (socket(&node), Arc::new(Mutex::new(Vec::new())));
        let answered = Arc::clone(&asked);
        *lock(&node.stand.on_collect) = Some(Box::new(move || {
            lock(&answered).push((socket.exists(), unanswered(&socket)));
        }));
        node.dispatch(command(1));
        node.wait();
        let asked = lock(&asked);
        assert_eq!(asked.first(), Some(&(true, true)), "{:?}", node.told());
    }

    /// One refused connection through the socket in `run/`, as the relay makes it. The path of the
    /// socket is long, so the script goes into the folder.
    const REFUSED: &str = "use Socket;
        chdir(\"$a{'--dir'}/run\") or die;
        socket(my $to, PF_UNIX, SOCK_STREAM, 0) or die;
        connect($to, sockaddr_un('proxy.sock')) or die \"connect: $!\";
        syswrite($to, \"CONNECT refused.example:443 HTTP/1.1\\r\\n\\r\\n\") or die;
        my $answer = '';
        while (index($answer, \"\\r\\n\\r\\n\") < 0) {
            sysread($to, $answer, 100, length $answer) or last;
        }
        length $answer or die;
        spit(\"$dir/answer\", $answer);
        close $to;";

    const ARGUMENTS: &str =
        "my %a = (map { $ARGV[$_] => $ARGV[$_ + 1] } grep { $ARGV[$_] =~ /^--/ } 0 .. $#ARGV - 1);";

    /// `limit`: `maxPolicyDenials`. The kinds of the daemon's events and what the last one says.
    fn refused_by_the_proxy(limit: u64, then: &str) -> (Node, Vec<String>) {
        let body = format!("{ARGUMENTS} hello(1); spit(\"$dir/start\", start()); {REFUSED} {then}");
        let node = launched(&body);
        let order = Order {
            limit: Some(("maxPolicyDenials", limit)),
            ..Order::default()
        };
        node.dispatch(super::super::testing::order(1, &order));
        node.wait();
        let told = node.told();
        (node, told)
    }

    /// The place of the one `policy.denied` event among the daemon's events, and its count.
    fn denied(node: &Node) -> (usize, Option<u32>) {
        let found: Vec<(usize, Option<u32>)> = node
            .daemon_events()
            .iter()
            .enumerate()
            .filter_map(|(at, event)| match &event.payload {
                Some(pb::platform_event::Payload::ExecutionProgress(p)) => Some((at, p.denials)),
                _ => None,
            })
            .collect();
        assert_eq!(found.len(), 1, "{found:?}");
        found[0]
    }

    /// The kernel killed the worker at its memory limit, and the refusal that reaches
    /// `maxPolicyDenials` arrives when it is dead: the limit of the kernel is the reason.
    #[test]
    fn a_refusal_after_a_kill_at_a_limit_leaves_the_limit_as_the_reason() {
        // A child keeps stdout open, so the loop still turns when the refusal comes. The tree is not
        // killed before the child is done, however slow the machine is: its exit ends the drain.
        let timing = Timing {
            drain: Duration::from_secs(30),
            ..Timing::default()
        };
        let body = format!(
            "join_with_child(); hello(1); start();
             my $parent = $$;
             if (!fork()) {{
                 select(undef, undef, undef, 0.01) while getppid() == $parent;
                 select(undef, undef, undef, 0.5);
                 {REFUSED}
                 exit 0;
             }}
             {OOM} kill 'KILL', $$;"
        );
        let options = Options {
            timing,
            ..Options::default()
        };
        let node = limited_with(&body, options);
        let order = Order {
            limit: Some(("maxPolicyDenials", 1)),
            ..Order::default()
        };
        node.dispatch(super::super::testing::order(1, &order));
        node.wait();
        assert_eq!(node.told().last().unwrap(), "failed limit.memory - true");
        assert_eq!(denied(&node).1, Some(1));
    }

    #[test]
    fn a_launched_worker_gets_a_proxy_and_its_denials_are_told_before_its_exit() {
        let (node, told) = refused_by_the_proxy(20, "exit 0;");
        let answer = fs::read_to_string(node.tmp.path().join("answer")).unwrap();
        assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
        let start = fs::read(node.tmp.path().join("start")).unwrap();
        let url = PROXY_URL.as_bytes();
        assert!(start.windows(url.len()).any(|w| w == url));
        let (at, count) = denied(&node);
        assert_eq!(count, Some(1));
        let exited = told.iter().position(|t| t == "exited").unwrap();
        assert!(at < exited, "{told:?}");
        assert_eq!(
            told.last().unwrap(),
            "failed worker.crashed exit_without_result true"
        );
    }

    #[test]
    fn at_max_policy_denials_the_worker_is_stopped() {
        // While it lives, and also when it is gone before the daemon looks.
        for then in ["sleep 60;", "exit 0;"] {
            let (node, told) = refused_by_the_proxy(1, then);
            assert_eq!(
                told.last().unwrap(),
                "failed policy.violation - true",
                "{then}"
            );
            assert_eq!(denied(&node).1, Some(1), "{then}");
        }
    }

    /// Section 5: the count is final when the tree is gone. A refusal after the last tick of the
    /// loop still stands before the success that is held.
    #[test]
    fn a_refusal_after_the_last_tick_drops_the_held_success() {
        let body = format!(
            "{ARGUMENTS} hello(1); start(); events('run');
             if (!fork()) {{
                 close STDIN; close STDOUT; close STDERR;
                 select(undef, undef, undef, 0.01) until -e \"$dir/go\";
                 {REFUSED}
             }}
             exit 0;"
        );
        let node = launched(&body);
        node.file("run", &frames(&success(&mut Events::new())));
        refuse_at_the_kill(&node);
        let order = Order {
            limit: Some(("maxPolicyDenials", 1)),
            ..Order::default()
        };
        node.dispatch(super::super::testing::order(1, &order));
        node.wait();
        assert_eq!(
            node.told().last().unwrap(),
            "failed policy.violation - true"
        );
        let stored = node.worker_events();
        assert_eq!(numbers(&stored), [1, 2, 3, 4], "the success is not stored");
    }

    /// The kill of the tree lets the script's child make its refused connection, and waits for it.
    fn refuse_at_the_kill(node: &Node) {
        let (go, answer) = (node.tmp.path().join("go"), node.tmp.path().join("answer"));
        *node.stand.on_kill.lock().unwrap() = Some(Box::new(move || {
            fs::write(&go, "").unwrap();
            let limit = Instant::now() + Duration::from_secs(20);
            while !answer.exists() && Instant::now() < limit {
                thread::sleep(Duration::from_millis(10));
            }
        }));
    }

    /// The proxy still serves a process that survives its kill: its refusals are told meanwhile.
    #[test]
    fn the_proxy_is_heard_while_a_process_survives_its_kill() {
        let body = format!(
            "{ARGUMENTS} hello(1); start();
             if (!fork()) {{
                 close STDIN; close STDOUT; close STDERR;
                 select(undef, undef, undef, 0.01) until -e \"$dir/go\";
                 {REFUSED}
             }}
             exit 0;"
        );
        let options = Options {
            timing: quick(),
            ..Options::default()
        };
        let node = launched_with(&body, options);
        refuse_at_the_kill(&node);
        node.stand.tree_fails.store(u32::MAX, Ordering::SeqCst);
        node.dispatch(command(1));
        node.until("the event of the refusal", || {
            node.daemon_events().iter().any(|event| {
                let payload = &event.payload;
                matches!(
                    payload,
                    Some(pb::platform_event::Payload::ExecutionProgress(_))
                )
            })
        });
        node.stand.tree_fails.store(0, Ordering::SeqCst);
        node.wait();
    }

    /// The kernel killed the whole leaf before the daemon looked: a passed limit, and no fault of
    /// the sandbox.
    #[test]
    fn a_leaf_that_is_empty_after_a_kill_at_its_limit_is_a_passed_limit() {
        let node = limited(&format!(
            "spit(\"$leaf/cgroup.procs\", ''); {OOM} hello(1); sleep 60;"
        ));
        assert_eq!(ran(&node).last().unwrap(), "failed limit.memory - true");
        assert!(node.stand.withdrawn.lock().unwrap().is_empty());
    }

    /// The refusals that the daemon's events tell, one by one summed.
    fn refusals(node: &Node) -> u32 {
        let events = node.daemon_events();
        let told = events.iter().filter_map(|event| match &event.payload {
            Some(pb::platform_event::Payload::ExecutionProgress(p)) => p.denials,
            _ => None,
        });
        told.sum()
    }

    /// 10C-04: a refusal is told while the agent does nothing, not only at its end.
    #[test]
    fn a_refusal_is_told_while_the_agent_is_idle() {
        let body = format!(
            "{ARGUMENTS} hello(1); start(); {REFUSED}
             select(undef, undef, undef, 0.01) until -e \"$dir/seen\";
             {REFUSED} exit 0;"
        );
        let node = launched(&body);
        node.dispatch(command(1));
        node.until("the first refusal", || refusals(&node) == 1);
        fs::write(node.tmp.path().join("seen"), "").unwrap();
        node.wait();
        assert_eq!(refusals(&node), 2);
    }

    /// The last `policy.denied` stands before `WORKER_EXITED`, also when the spool has no room.
    #[test]
    fn the_last_refusal_stands_before_the_exit_when_the_spool_is_full() {
        use pb::platform_event::Payload as P;
        const CAP: u64 = 4 << 20;
        let body = format!(
            "{ARGUMENTS} hello(1); start();
             select(undef, undef, undef, 0.01) until -e \"$dir/full\";
             {REFUSED} exit 0;"
        );
        let options = Options {
            cap: CAP,
            old_bytes: CAP / 2,
            ..Options::default()
        };
        let node = launched_with(&body, options);
        node.dispatch(command(1));
        node.until("the start", || {
            let events = node.daemon_events();
            events
                .iter()
                .any(|e| matches!(e.payload, Some(P::WorkerStarted(_))))
        });
        for size in [10_000, 500, 0] {
            let filler = pb::PlatformEvent {
                event_id: "x".repeat(size),
                ..Default::default()
            };
            while lock(&node.spool).append(vec![filler.clone()]).is_ok() {}
        }
        fs::write(node.tmp.path().join("full"), "").unwrap();
        node.until("the workspace is deleted", || logged(&node, "delete"));
        assert_eq!(refusals(&node), 0);
        lock(&node.spool).ack(node.old.0, node.old.1);
        node.wait();
        let events = node.daemon_events();
        let at = |wanted: fn(&P) -> bool| {
            events
                .iter()
                .position(|e| e.payload.as_ref().is_some_and(wanted))
                .unwrap()
        };
        let denied = at(|p| matches!(p, P::ExecutionProgress(_)));
        assert!(denied < at(|p| matches!(p, P::WorkerExited(_))));
    }

    /// A reason that stands already stays, when the limit is reached as well.
    #[test]
    fn an_earlier_reason_stays_when_the_limit_of_refusals_is_reached() {
        let body = format!(
            "{ARGUMENTS} hello(1); start();
             if (!fork()) {{
                 close STDIN; close STDOUT; close STDERR;
                 select(undef, undef, undef, 0.01) until -e \"$dir/go\";
                 {REFUSED}
                 exit 0;
             }}
             hello(1); sleep 60;"
        );
        let node = launched(&body);
        refuse_at_the_kill(&node);
        let order = Order {
            limit: Some(("maxPolicyDenials", 1)),
            ..Order::default()
        };
        node.dispatch(super::super::testing::order(1, &order));
        node.wait();
        let told = node.told();
        assert_eq!(told.last().unwrap(), "failed worker.crashed protocol true");
        assert_eq!(refusals(&node), 1);
    }

    /// 08 section 8: an exit with neither code nor signal says that the count of refusals is a
    /// lower bound.
    #[test]
    fn a_restart_after_a_stored_end_event_tells_neither_exit_code_nor_signal() {
        let node = Node::new();
        let entry = super::super::testing::entry(1);
        let mut journal = Journal::open(node.tmp.path()).unwrap();
        journal.entry(&entry).unwrap();
        journal.spawned(entry.command, None).unwrap();
        drop(journal);
        let mut stream =
            crate::spool::WorkerStream::create(&node.spool, entry.stream, entry.worker).unwrap();
        stream.append(&success(&mut Events::new())).unwrap();
        *lock(&node.shared.journal) = Journal::open(node.tmp.path()).unwrap();
        node.shared.recover().unwrap();
        node.wait();
        let exited = exit_of(&node.daemon_events());
        assert_eq!(exited.final_worker_seq, 5);
        assert_eq!(exited.exit_code, None);
        assert_eq!(exited.signal, None);
    }

    /// A repository on a mount that hangs must not stop the attempts that run: admission holds no
    /// lock of `commands.log`.
    #[test]
    fn admission_holds_no_lock_of_the_journal() {
        let node = Node::new();
        let (shared, free) = (Arc::downgrade(&node.shared), Arc::new(OnceLock::new()));
        let first = Arc::clone(&free);
        *lock(&node.stand.on_adapter) = Some(Box::new(move || {
            if let Some(shared) = shared.upgrade() {
                first.get_or_init(|| shared.journal.try_lock().is_ok());
            }
        }));
        ran(&node);
        assert_eq!(free.get(), Some(&true));
    }

    #[test]
    fn without_a_proven_profile_nothing_starts() {
        let node = launched("spit(\"$dir/started\", ''); exit 0;");
        node.stand.proven.store(false, Ordering::SeqCst);
        assert_eq!(ran(&node), ["rejected isolation_unavailable"]);
        assert!(!node.tmp.path().join("started").exists());
    }

    #[test]
    fn a_broken_frame_stops_the_worker_and_keeps_what_passed() {
        for rest in [
            // Too long, not a frame, and a second hello.
            "out(pack('N', 1 << 20)); sleep 60;",
            "out(pack('N', 2) . 'zz'); sleep 60;",
            "hello(); sleep 60;",
        ] {
            let node = Node::new();
            let mut events = Events::new();
            replay(&node, &[events.started(), events.progress()], rest);
            assert_eq!(
                ran(&node)[2..],
                ["exited", "failed worker.crashed protocol true"]
            );
            assert_eq!(numbers(&node.worker_events()), [1, 2], "{rest}");
        }
        // A success that a broken rule follows is discarded.
        let node = Node::new();
        let mut events = Events::new();
        let mut run = success(&mut events);
        run.push(events.progress());
        replay(&node, &run, "exit 0;");
        assert_eq!(ran(&node)[3], "failed worker.crashed protocol true");
        assert_eq!(numbers(&node.worker_events()), [1, 2, 3, 4]);
    }

    #[test]
    fn hello_must_name_the_child_and_come_in_time() {
        for body in ["hello(1); sleep 60;", "sleep 60;"] {
            let node = Node::with(Options {
                timing: quick_hello(),
                ..Options::default()
            });
            node.worker(body);
            assert_eq!(
                ran(&node)[2..],
                ["exited", "failed worker.crashed protocol true"]
            );
            assert!(node.worker_events().is_empty());
        }
    }

    #[test]
    fn an_incomplete_last_frame_of_a_dead_worker_breaks_no_rule() {
        let node = Node::new();
        let mut events = Events::new();
        replay(
            &node,
            &[events.started()],
            "out(pack('N', 100) . 'part'); exit 0;",
        );
        assert_eq!(
            ran(&node)[3],
            "failed worker.crashed exit_without_result true"
        );
    }

    #[test]
    fn a_worker_that_never_reads_stdin_does_not_stop_the_clocks() {
        let node = Node::new();
        node.worker("hello(); sleep 60;");
        let began = Instant::now();
        // More than a pipe holds.
        let prompt = "x".repeat(1 << 20);
        node.dispatch(order(
            1,
            &Order {
                wall_clock_seconds: 1,
                prompt,
                ..Order::default()
            },
        ));
        node.wait();
        assert_eq!(
            node.told()[2..],
            ["exited", "failed limit.wall_clock - true"]
        );
        // Well before the 60 s of the worker.
        assert!(began.elapsed() < Duration::from_secs(50));
    }

    #[test]
    fn an_event_above_the_limit_of_the_policy_ends_the_run() {
        let node = Node::new();
        let mut events = Events::new();
        let run = [events.started(), events.progress(), events.progress()];
        replay(&node, &run, "sleep 60;");
        node.dispatch(order(
            1,
            &Order {
                max_events: 1,
                ..Order::default()
            },
        ));
        node.wait();
        assert_eq!(node.told()[2..], ["exited", "failed limit.output - true"]);
        assert_eq!(numbers(&node.worker_events()), [1, 2]);
    }

    /// The pipe of a dead worker: its child goes on writing.
    #[test]
    fn more_than_256_kib_after_the_death_of_the_worker_is_a_broken_rule() {
        // Time for the child to write it all on a busy machine: the size ends this run.
        let node = Node::with(Options {
            timing: Timing {
                drain: Duration::from_secs(30),
                ..Timing::default()
            },
            ..Options::default()
        });
        let mut events = Events::new();
        let first = events.started();
        let more: Vec<_> = (0..1500).map(|_| events.progress()).collect();
        assert!(frames(&more).len() > AFTER_DEATH_MAX);
        node.file("more", &frames(&more));
        replay(
            &node,
            &[first],
            "if (!fork) { select(undef, undef, undef, 0.2); events('more'); } exit 0;",
        );
        assert_eq!(ran(&node)[3], "failed worker.crashed protocol true");
        let stored = node.worker_events().len();
        assert!(stored > 1 && stored < 1501, "{stored}");
    }

    /// The text of a failure and what the stream holds.
    fn message(node: &Node) -> String {
        node.daemon_events()
            .iter()
            .find_map(|e| match &e.payload {
                Some(pb::platform_event::Payload::ExecutionFailed(p)) => {
                    Some(p.error.as_ref()?.message.clone())
                }
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn a_full_disk_cuts_the_stream_and_the_failure_names_both_numbers() {
        // The lost end event is a failure: its code is taken.
        for (end_is_failure, expected) in [
            (true, "failed agent.failed stall true"),
            (false, "failed spool.full stall true"),
        ] {
            let node = Node::new();
            node.stand.full_after.set(1).unwrap();
            let mut events = Events::new();
            let mut run = vec![events.started()];
            if end_is_failure {
                run.extend([events.progress(), events.failed()]);
            } else {
                events.next = 1;
                run = success(&mut events);
            }
            let read = run.len();
            node.file("first", &frames(&run[..1]));
            node.file("rest", &frames(&run[1..]));
            // The first event is written before the disk fills.
            node.worker("hello(); start(); events('first'); sleep 1; events('rest'); exit 0;");
            // The disk of `commands.log` is that disk: the first try of each line finds no room.
            let syncs = AtomicU32::new(0);
            lock(&node.shared.journal).before_sync = Some(Box::new(move || {
                match syncs.fetch_add(1, Ordering::SeqCst) % 2 {
                    0 => Err(io::ErrorKind::StorageFull.into()),
                    _ => Ok(()),
                }
            }));
            assert_eq!(ran(&node)[3], expected);
            assert_eq!(node.states(), ["accepted", "spawned", "ended", "closed"]);
            assert_eq!(numbers(&node.worker_events()), [1]);
            assert_eq!(exit_of(&node.daemon_events()).final_worker_seq, 1);
            assert_eq!(
                message(&node),
                format!("worker stream cut after 1 of {read}")
            );
        }
        // A full disk at the copy of a required file.
        let node = Node::new();
        lock(&node.stand.refuse).insert("result.json".to_owned(), "full");
        replay(&node, &success(&mut Events::new()), "exit 0;");
        assert_eq!(ran(&node)[3], "failed spool.full stall true");
    }

    #[test]
    fn a_stop_cancels_with_bounded_times_and_keeps_the_workspace() {
        let node = Node::new();
        let mut events = Events::new();
        node.file("run", &frames(&[events.started()]));
        node.worker("hello(); start(); events('run'); spit(\"$dir/cancel\", frame()); exit 11;");
        let hour = Order {
            grace_ms: 3_600_000,
            kill_grace_ms: 3_600_000,
            ..Order::default()
        };
        node.dispatch(order(1, &hour));
        node.until("the first event of the worker", || {
            !node.worker_events().is_empty()
        });
        let began = Instant::now();
        node.shared.stop_all("stopped");
        // It returned because the attempt ended, not at its own limit of 60 s.
        assert!(began.elapsed() < STOP_LIMIT - Duration::from_secs(5));
        node.wait();
        assert_eq!(
            node.told()[2..],
            ["exited", "failed node.shutdown stopped true"]
        );
        // By its `Cancel`, not by the kill after 45 s.
        assert_eq!(exit_of(&node.daemon_events()).exit_code, Some(11));
        let cancel = fs::read(node.tmp.path().join("cancel")).unwrap();
        let cancel = pb::WorkerIpc::decode(cancel.as_slice()).unwrap().frame;
        assert_eq!(
            cancel,
            Some(Frame::Cancel(pb::IpcCancel {
                reason: "node_shutdown".to_owned(),
                grace_ms: 30_000,
                kill_grace_ms: 15_000,
            }))
        );
        assert_eq!(lock(&node.stand.log).last().unwrap(), "delete run");
        // No new execution during a stop.
        node.dispatch(command(2));
        assert_eq!(node.told().last().unwrap(), "rejected capacity");
    }

    #[test]
    fn a_stop_before_the_worker_starts_none() {
        let node = Node::new();
        node.stand.slow_copy.store(true, Ordering::SeqCst);
        node.worker("spit(\"$dir/started\", '');");
        node.dispatch(command(1));
        node.shared.stop_all("disabled");
        node.wait();
        assert_eq!(
            node.told(),
            ["accepted", "failed node.shutdown disabled false"]
        );
        assert!(!node.tmp.path().join("started").exists());
        assert_eq!(node.states(), ["accepted", "ended", "closed"]);
    }

    /// 10.2: the order of the writes, and one worker for one execution.
    #[test]
    fn a_refusal_and_a_redelivery_start_nothing() {
        let node = Node::new();
        node.worker("spit(\"$dir/started\", slurp(\"$dir/commands.log\")); hello(); sleep 60;");
        node.dispatch(command(1));
        node.dispatch(command(2));
        node.dispatch(command(2));
        node.dispatch(command(1));
        assert_eq!(node.shared.slots.lock().unwrap().names.len(), 1);
        // The worker finds its `spawned` line already written.
        let started = || fs::read_to_string(node.tmp.path().join("started")).unwrap_or_default();
        node.until("the copy of the worker", || started().ends_with('\n'));
        let at_start = started();
        assert!(at_start.contains("\"state\":\"spawned\""), "{at_start}");
        node.shared.stop_all("stopped");
        let told = node.told();
        assert_eq!(told.iter().filter(|t| *t == "accepted").count(), 1);
        assert_eq!(told.iter().filter(|t| *t == "rejected capacity").count(), 1);
    }

    /// 10.2: a refusal is in the spool before its line; an acceptance has its line before its
    /// event.
    #[test]
    fn the_order_of_the_event_and_the_line_in_10_2() {
        for (capacity, at_the_line) in [(1, 0), (0, 1)] {
            let node = Node::with(Options {
                max_workers: capacity,
                ..Options::default()
            });
            node.worker("exit 0;");
            let seen = Arc::new(Mutex::new(Vec::new()));
            let (at, data) = (Arc::clone(&seen), node.tmp.path().to_owned());
            lock(&node.shared.journal).before_sync = Some(Box::new(move || {
                lock(&at).push(daemon_events(&data).len());
                Ok(())
            }));
            node.dispatch(command(1));
            node.wait();
            assert_eq!(lock(&seen)[0], at_the_line);
        }
    }

    /// Its stdout is held by a process that nothing of the tree names.
    #[test]
    fn a_process_that_keeps_the_pipe_of_a_dead_worker_does_not_hold_the_attempt() {
        let node = with_timing();
        node.worker(
            "use POSIX (); hello(); start(); \
             if (!fork) { POSIX::setsid(); if (my $p = fork) { spit(\"$dir/keeper\", $p); exit 0 } \
             delete $ENV{WB_OUTPUT_DIR}; exec '/bin/sleep', '300'; } wait; exit 0;",
        );
        node.dispatch(command(1));
        node.wait();
        let keeper = fs::read_to_string(node.tmp.path().join("keeper")).unwrap();
        assert!(signal_to("9", &keeper), "it was still there");
        assert_eq!(node.states(), ["accepted", "spawned", "ended", "closed"]);
        assert!(node.shared.slots.lock().unwrap().names.is_empty());
    }

    /// No kill works at first: not of the tree, not of the worker alone.
    #[test]
    fn a_kill_that_fails_is_tried_again_until_the_worker_is_dead() {
        let node = with_timing();
        // Well before the 60 s of the worker.
        let soon = Duration::from_secs(50);
        node.stand.tree_fails.store(4, Ordering::SeqCst);
        node.stand.child_fails.store(2, Ordering::SeqCst);
        // A broken frame asks for the kill once: nothing but the repeat asks again.
        node.worker("hello(); start(); out(pack('N', 0)); sleep 60;");
        let began = Instant::now();
        assert_eq!(
            ran(&node)[2..],
            ["exited", "failed worker.crashed protocol true"]
        );
        assert!(began.elapsed() < soon);
        // Three while the worker lived, one that found a survivor, one that found nothing.
        assert_eq!(lock(&node.stand.kills).len(), 5);
        assert_eq!(node.states(), ["accepted", "spawned", "ended", "closed"]);
    }

    #[test]
    fn a_success_that_a_broken_frame_follows_is_no_success() {
        let node = with_timing();
        let run = success(&mut Events::new());
        replay(&node, &run, "out(pack('N', 0)); exit 0;");
        assert_eq!(
            ran(&node)[2..],
            ["exited", "failed worker.crashed protocol true"]
        );
        assert_eq!(numbers(&node.worker_events()), [1, 2, 3, 4]);
    }

    #[test]
    fn a_record_that_finds_no_room_is_written_again() {
        let node = Node::new();
        node.stand.full_records.store(1, Ordering::SeqCst);
        replay(&node, &success(&mut Events::new()), "exit 0;");
        assert_eq!(ran(&node), ["accepted", "started", "exited"]);
    }

    /// `WORKER_STARTED` waits for room; the worker that says no `Hello` is killed meanwhile.
    #[test]
    fn the_clocks_run_while_worker_started_finds_no_room() {
        const CAP: u64 = 4 << 20;
        let node = Node::with(Options {
            cap: CAP,
            // Below the 80 percent that refuse a dispatch.
            old_bytes: CAP / 2,
            timing: quick_hello(),
            ..Options::default()
        });
        let spool = Arc::clone(&node.spool);
        let full = Arc::new(AtomicBool::new(false));
        let filled = Arc::clone(&full);
        *lock(&node.stand.on_record) = Some(Box::new(move || {
            // Large ones first: each append is synced.
            for size in [10_000, 500, 0] {
                let filler = pb::PlatformEvent {
                    event_id: "x".repeat(size),
                    ..Default::default()
                };
                while lock(&spool).append(vec![filler.clone()]).is_ok() {}
            }
            filled.store(true, Ordering::SeqCst);
        }));
        node.worker("sleep 60;");
        node.dispatch(command(1));
        node.until("the spool is full", || full.load(Ordering::SeqCst));
        node.until("the worker is killed", || {
            !lock(&node.stand.kills).is_empty()
        });
        // Without the fillers, which carry no payload.
        let said = || {
            let mut events = node.daemon_events();
            events.retain(|e| e.payload.is_some());
            told(&events)
        };
        assert!(!said().iter().any(|t| t == "started"));
        lock(&node.spool).ack(node.old.0, node.old.1);
        node.wait();
        let told = said();
        assert!(told.iter().any(|t| t == "started"), "{told:?}");
        assert_eq!(told.last().unwrap(), "failed worker.crashed protocol true");
    }

    #[test]
    fn a_copy_has_10_s_after_the_stop_within_the_limit_of_the_stop() {
        let at = Instant::now();
        let s = Duration::from_secs;
        // Began before the stop: counted from the stop.
        assert_eq!(copy_deadline(at, at + s(5)), at + s(15));
        // Began after the stop: counted from its start.
        assert_eq!(copy_deadline(at + s(5), at), at + s(15));
        assert_eq!(copy_deadline(at + s(3600), at), at + STOP_LIMIT);
    }

    /// The one end that the stand-in got is the earlier of the two limits.
    fn delete_end_of(node: &Node, stop: Instant) -> Instant {
        let ends = lock(&node.stand.ends);
        assert_eq!(ends.len(), 1, "{ends:?}");
        assert!(
            ends[0] <= stop + STOP_LIMIT
                && ends[0] <= Instant::now() + crate::workspace::DELETE_LIMIT
        );
        ends[0]
    }

    #[test]
    fn a_deletion_ends_30_s_after_its_start_within_60_s_of_the_stop() {
        let at = Instant::now();
        let s = Duration::from_secs;
        assert_eq!(super::super::delete_end(at, at), at + s(30));
        // After a copy that took most of the limit: the stop plus 60 s, not 30 s later.
        assert_eq!(super::super::delete_end(at + s(50), at), at + s(60));
        assert_eq!(super::super::delete_end(at + s(3600), at), at + STOP_LIMIT);
    }

    /// `drop_workspace` takes the end from the moment of the stop.
    #[test]
    fn a_stopped_attempt_after_a_long_copy_gets_the_end_of_the_stop_and_not_30_s_more() {
        let node = Node::new();
        let work = node.tmp.path().join("work");
        let space = node.shared.parts.workspace(&work, "long").unwrap();
        let stop = Instant::now().checked_sub(Duration::from_secs(45)).unwrap();
        node.shared.stop.set((stop, "stopped")).unwrap();
        node.shared.drop_workspace("long".into(), space);
        assert_eq!(*lock(&node.stand.ends), [stop + STOP_LIMIT]);
        assert!(!work.join("long/out").exists());
        assert_eq!(*lock(&node.shared.dead), [std::ffi::OsString::from("long")]);
    }

    /// The evidence is copied before `out/` goes, by the order of the calls.
    #[test]
    fn the_files_are_copied_before_a_stop_deletes_out() {
        let node = Node::new();
        replay(&node, &success(&mut Events::new()), "exit 0;");
        let shared = Arc::clone(&node.shared);
        *lock(&node.stand.on_collect) = Some(Box::new(move || {
            let _ = shared.stop.set((Instant::now(), "stopped"));
        }));
        node.dispatch(command(1));
        node.wait();
        let log = lock(&node.stand.log).clone();
        let at = |line: &str| log.iter().position(|l| l == line).unwrap_or(usize::MAX);
        assert!(at("collect result.json") < at("delete run"), "{log:?}");
        assert!(
            at("collect transcript.ndjson") < at("delete run"),
            "{log:?}"
        );
        assert_eq!(lock(&node.stand.ends).len(), 1, "{log:?}");
    }

    /// With the real folders: the copy stands in `artifacts/` when `out/` is gone.
    #[test]
    fn the_copy_of_the_evidence_stays_when_the_stop_deletes_out() {
        use super::super::Space as _;
        let tmp = crate::identity::testing::TempDir::new();
        let work = tmp.path().join("work");
        let attempt = crate::workspace::Attempt::create(&work, "e-1").unwrap();
        fs::write(work.join("e-1/out/result.json"), "{}").unwrap();
        let artifacts = tmp.path().join("artifacts");
        let redactor = Arc::new(wb_domain::redact::Redactor::new(None));
        let mut copier = attempt
            .evidence(&artifacts, Uuid::nil(), redactor, 1024)
            .unwrap();
        let declared = EvidenceCreatedPayload {
            logical_path: "result.json".into(),
            sha256: "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a".into(),
            size_bytes: 2,
            media_type: "application/json".into(),
        };
        assert!(copier.collect(&declared, &|| false).is_ok());
        drop(copier);
        attempt.delete_run(Instant::now() + STOP_LIMIT).unwrap();
        assert!(!work.join("e-1/out").exists() && work.join("e-1/repo").exists());
        // Stored by its hash: the copy has the content of the file that went with `out/`.
        let copied = fs::read_dir(artifacts.join(Uuid::nil().to_string()))
            .unwrap()
            .any(|e| fs::read(e.unwrap().path()).unwrap() == b"{}");
        assert!(copied);
    }

    #[test]
    fn a_stop_that_leaves_no_time_for_the_files_leaves_the_attempt_open() {
        let node = Node::new();
        lock(&node.stand.refuse).insert("result.json".to_owned(), "stopped");
        replay(&node, &success(&mut Events::new()), "exit 0;");
        node.dispatch(command(1));
        node.until("the copy", || logged(&node, "collect result.json"));
        let long_ago = Instant::now().checked_sub(STOP_LIMIT).unwrap();
        node.shared.stop.set((long_ago, "stopped")).unwrap();
        node.wait();
        assert_eq!(node.told(), ["accepted", "started"]);
        assert_eq!(node.states(), ["accepted", "spawned"]);
        assert!(!logged(&node, "delete"));
    }

    /// A stop that comes while the line is written waits for this attempt.
    #[test]
    fn the_slot_is_taken_before_the_line_accepted() {
        let node = Node::new();
        node.worker("exit 0;");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (at, shared) = (Arc::clone(&seen), Arc::clone(&node.shared));
        lock(&node.shared.journal).before_sync = Some(Box::new(move || {
            lock(&at).push(lock(&shared.slots).threads);
            Ok(())
        }));
        node.dispatch(command(1));
        node.wait();
        assert_eq!(lock(&seen)[0], 1);
    }

    #[test]
    fn the_folder_of_an_attempt_is_absolute_with_a_relative_data_directory() {
        let mut node = Node::new();
        let cwd = std::env::current_dir().unwrap();
        let up: std::path::PathBuf = cwd.components().skip(1).map(|_| "..").collect();
        let relative = up.join(node.tmp.path().strip_prefix("/").unwrap());
        node.shared = shared(&relative, &node.spool, &node.stand, &Options::default());
        node.worker("spit(\"$dir/env\", $ENV{WB_OUTPUT_DIR}); exit 0;");
        ran(&node);
        let out = fs::read_to_string(node.tmp.path().join("env")).unwrap();
        assert!(out.starts_with('/'), "{out}");
        assert!(lock(&node.stand.kills).iter().all(|out| out.is_absolute()));
    }

    /// The marker of its processes holds the path as the worker got it.
    #[test]
    fn a_restart_kills_by_the_folder_of_the_record() {
        let node = Node::new();
        let entry = super::super::testing::entry(1);
        let mut journal = Journal::open(node.tmp.path()).unwrap();
        journal.entry(&entry).unwrap();
        journal.spawned(entry.command, None).unwrap();
        drop(journal);
        let elsewhere = std::path::Path::new("/elsewhere/work").join(entry.name());
        let record = Record {
            runtime: None,
            boot_id: Uuid::nil(),
            machine_boot: String::new(),
            command: entry.command,
            attempt_dir: elsewhere.clone(),
            process: None,
        };
        journal::write_record(node.tmp.path(), entry.worker, &record).unwrap();
        let shared = node.restarted();
        assert!(shared.recover().unwrap().is_empty());
        assert_eq!(*lock(&node.stand.kills), [elsewhere.join("out")]);
    }

    #[test]
    fn the_prompts_of_all_open_attempts_have_one_budget_and_the_rest_goes_first() {
        let node = Node::with(Options {
            timing: Timing {
                sweep_budget: Duration::from_millis(500),
                ..Timing::default()
            },
            ..Options::default()
        });
        let mut journal = Journal::open(node.tmp.path()).unwrap();
        let mut names = Vec::new();
        for n in 1..=3 {
            let entry = super::super::testing::entry(n);
            journal.entry(&entry).unwrap();
            journal.spawned(entry.command, None).unwrap();
            leftover(&node, &entry.name());
            lock(&node.stand.refuse).insert(format!("run {}", entry.name()), "hangs");
            names.push(std::ffi::OsString::from(entry.name()));
        }
        drop(journal);
        // Sorts before them.
        leftover(&node, "0");
        // What a new process reads.
        let shared = Arc::clone(&node.shared);
        *lock(&shared.journal) = Journal::open(node.tmp.path()).unwrap();
        // No sweep takes an entry out of the list.
        shared.stop.set((Instant::now(), "stopped")).unwrap();
        assert!(shared.recover().unwrap().is_empty());
        // One budget: one limit for all three.
        let limits = lock(&node.stand.runs).clone();
        assert_eq!(limits.len(), 3);
        assert!(limits.iter().all(|until| *until == limits[0]), "{limits:?}");
        let dead: Vec<_> = lock(&shared.dead).iter().cloned().collect();
        assert_eq!(dead[..3], names[..]);
        assert_eq!(dead[3..], ["0"]);
    }

    /// By the builtin of the shell: the CI image has no `/bin/kill`. False when there is no such
    /// process.
    fn signal_to(signal: &str, pid: &str) -> bool {
        std::process::Command::new("/bin/sh")
            .args(["-c", &format!("kill -{signal} {pid}")])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    /// A child in a group of its own without the marker: only its parent names it, so it is seen
    /// while the worker still lives. It sleeps longer than every guard: only the kill ends it.
    #[test]
    fn an_unmarked_child_in_a_group_of_its_own_dies_with_the_worker_that_the_wall_clock_kills() {
        let node = Node::new();
        node.worker(
            "hello(); start(); my $p = fork; \
             if (!$p) { setpgrp(0, 0); delete $ENV{WB_OUTPUT_DIR}; \
             open STDOUT, '>', '/dev/null'; open STDERR, '>', '/dev/null'; exec '/bin/sleep', '300'; } \
             spit(\"$dir/child\", $p); sleep 60;",
        );
        node.dispatch(order(
            1,
            &Order {
                wall_clock_seconds: 1,
                ..Order::default()
            },
        ));
        node.wait();
        assert_eq!(
            node.told()[2..],
            ["exited", "failed limit.wall_clock - true"]
        );
        let child = fs::read_to_string(node.tmp.path().join("child")).unwrap();
        let child: u32 = child.parse().unwrap();
        // A killed child can stay a zombie where the first process does not reap, as in a CI
        // container, so a zombie counts as dead.
        node.until("the child dies", || {
            let rows = tree::read(node.tmp.path().as_os_str(), Uuid::nil()).unwrap();
            !rows.iter().any(|r| r.pid == child && !r.zombie)
        });
    }

    #[test]
    fn a_process_table_that_is_not_read_does_not_hold_the_kill_of_the_worker() {
        let node = with_timing();
        node.stand.table_hangs.store(true, Ordering::SeqCst);
        node.worker("hello(); start(); out(pack('N', 0)); sleep 60;");
        node.dispatch(command(1));
        node.until("the worker is killed", || {
            node.stand.worker_kills.load(Ordering::SeqCst) > 0
        });
        node.stand.table_hangs.store(false, Ordering::SeqCst);
        node.wait();
        assert_eq!(node.states(), ["accepted", "spawned", "ended", "closed"]);
    }

    /// The disk is full for as long as the workspace of the attempt takes its room.
    fn full_while_there_is_a_workspace(node: &Node, after: &str) {
        let work = node.tmp.path().join("work");
        let after = node.tmp.path().join(after);
        lock(&node.shared.journal).before_sync = Some(Box::new(move || {
            let taken = fs::read_dir(&work).is_ok_and(|mut entries| entries.next().is_some());
            match after.exists() && taken {
                true => Err(io::ErrorKind::StorageFull.into()),
                false => Ok(()),
            }
        }));
    }

    #[test]
    fn a_workspace_that_fills_the_disk_is_deleted_before_the_line_ended() {
        let node = Node::new();
        full_while_there_is_a_workspace(&node, "exiting");
        replay(
            &node,
            &success(&mut Events::new()),
            "spit(\"$dir/exiting\", ''); exit 0;",
        );
        assert_eq!(ran(&node), ["accepted", "started", "exited"]);
        assert_eq!(node.states(), ["accepted", "spawned", "ended", "closed"]);
        assert!(logged(&node, "collect result.json"));
        assert!(logged(&node, "delete"));
    }

    /// The line `ended` fits and its events do not.
    #[test]
    fn a_workspace_is_deleted_when_the_end_events_find_no_room() {
        const CAP: u64 = 4 << 20;
        let node = Node::with(Options {
            cap: CAP,
            old_bytes: CAP / 2,
            ..Options::default()
        });
        let (spool, exiting) = (Arc::clone(&node.spool), node.tmp.path().join("exiting"));
        lock(&node.shared.journal).before_sync = Some(Box::new(move || {
            if exiting.exists() {
                for size in [10_000, 500, 0] {
                    let filler = pb::PlatformEvent {
                        event_id: "x".repeat(size),
                        ..Default::default()
                    };
                    while lock(&spool).append(vec![filler.clone()]).is_ok() {}
                }
                fs::remove_file(&exiting).unwrap();
            }
            Ok(())
        }));
        node.worker("spit(\"$dir/exiting\", ''); exit 0;");
        node.dispatch(command(1));
        node.until("the workspace is deleted", || logged(&node, "delete"));
        assert_eq!(node.shared.slots.lock().unwrap().threads, 1);
        lock(&node.spool).ack(node.old.0, node.old.1);
        node.wait();
        assert_eq!(node.states(), ["accepted", "spawned", "ended", "closed"]);
    }

    #[test]
    fn a_restart_with_a_full_disk_deletes_the_workspace_and_ends_the_attempt_at_the_next_try() {
        let node = Node::new();
        let entry = super::super::testing::entry(1);
        let mut journal = Journal::open(node.tmp.path()).unwrap();
        journal.entry(&entry).unwrap();
        journal.spawned(entry.command, None).unwrap();
        drop(journal);
        let dir = leftover(&node, &entry.name());
        let shared = Arc::clone(&node.shared);
        *lock(&shared.journal) = Journal::open(node.tmp.path()).unwrap();
        full_while_there_is_a_workspace(&node, "commands.log");
        assert_eq!(shared.recover().unwrap(), [entry.command]);
        node.until("the workspace is gone", || !dir.exists());
        assert!(
            shared
                .try_recover(entry.command, false, Instant::now())
                .unwrap()
        );
        assert_eq!(node.states(), ["accepted", "spawned", "ended", "closed"]);
    }

    /// 10.3: the start does not wait for `work/`.
    #[test]
    fn the_workspaces_that_a_full_start_deletes_share_its_budget_and_the_sweep_takes_the_rest() {
        let node = Node::with(Options {
            timing: Timing {
                sweep_budget: Duration::from_millis(500),
                ..Timing::default()
            },
            ..Options::default()
        });
        let mut journal = Journal::open(node.tmp.path()).unwrap();
        let mut names = Vec::new();
        for n in 1..=2 {
            let entry = super::super::testing::entry(n);
            journal.entry(&entry).unwrap();
            journal.spawned(entry.command, None).unwrap();
            leftover(&node, &entry.name());
            // A folder that takes all the time it gets.
            lock(&node.stand.refuse).insert(entry.name(), "stuck");
            names.push(std::ffi::OsString::from(entry.name()));
        }
        drop(journal);
        let shared = Arc::clone(&node.shared);
        *lock(&shared.journal) = Journal::open(node.tmp.path()).unwrap();
        full_while_there_is_a_workspace(&node, "commands.log");
        // No sweep takes an entry out of the list.
        shared.stop.set((Instant::now(), "stopped")).unwrap();
        assert_eq!(shared.recover().unwrap().len(), 2);
        // `run/` and the folder of each, all with one limit.
        let limits = lock(&node.stand.runs).clone();
        assert_eq!(limits.len(), 4);
        assert!(limits.iter().all(|until| *until == limits[0]), "{limits:?}");
        assert_eq!(
            lock(&shared.dead).iter().cloned().collect::<Vec<_>>(),
            names
        );
        // A later try that still finds no room names none of them again.
        let open: Vec<Uuid> = lock(&shared.slots).names.keys().copied().collect();
        for command in open {
            let tried = shared.try_recover(command, false, Instant::now());
            assert!(!tried.unwrap());
        }
        assert_eq!(lock(&shared.dead).len(), 2);
    }

    #[test]
    fn a_record_with_a_pid_that_finds_no_room_does_not_hold_the_clocks() {
        let node = Node::with(Options {
            timing: quick_hello(),
            ..Options::default()
        });
        let stand = Arc::clone(&node.stand);
        // The first write passes; every later one finds no room.
        *lock(&node.stand.on_record) = Some(Box::new(move || {
            stand.full_records.store(u32::MAX, Ordering::SeqCst);
        }));
        node.worker("sleep 60;");
        assert_eq!(
            ran(&node)[2..],
            ["exited", "failed worker.crashed protocol true"]
        );
        assert_eq!(node.states(), ["accepted", "spawned", "ended", "closed"]);
    }

    /// A stop that comes after the verdict was chosen.
    #[test]
    fn a_stop_between_the_verdict_and_the_slot_refuses_the_execution() {
        let node = Node::new();
        node.worker("spit(\"$dir/started\", '');");
        let shared = Arc::clone(&node.shared);
        *lock(&node.stand.on_adapter) = Some(Box::new(move || {
            let _ = shared.stop.set((Instant::now(), "stopped"));
        }));
        node.dispatch(command(1));
        node.wait();
        assert_eq!(node.told(), ["rejected capacity"]);
        assert_eq!(node.states(), ["rejected"]);
        assert!(!node.tmp.path().join("started").exists());
    }

    /// The spool builds a stream under another name and renames it while a test reads.
    #[test]
    fn a_stream_that_is_being_made_is_not_read() {
        let node = Node::new();
        let making = node.tmp.path().join("spool/making");
        fs::create_dir_all(&making).unwrap();
        fs::write(making.join("meta"), "x").unwrap();
        std::os::unix::fs::symlink("gone", making.join("vanished")).unwrap();
        assert!(node.worker_events().is_empty());
    }

    fn leftover(node: &Node, name: &str) -> std::path::PathBuf {
        let dir = node.tmp.path().join("work").join(name);
        fs::create_dir_all(dir.join("run")).unwrap();
        dir
    }

    fn logged(node: &Node, line: &str) -> bool {
        lock(&node.stand.log).iter().any(|l| l == line)
    }

    fn short_passes() -> Options {
        Options {
            timing: Timing {
                sweep_budget: Duration::from_millis(100),
                sweep_again: Duration::from_millis(50),
                ..Timing::default()
            },
            ..Options::default()
        }
    }

    #[test]
    fn the_start_deletes_the_prompts_and_partial_copies_and_waits_for_no_folder() {
        let node = Node::new();
        let entry = super::super::testing::entry(1);
        let mut journal = lock(&node.shared.journal);
        journal.entry(&entry).unwrap();
        journal.spawned(entry.command, None).unwrap();
        drop(journal);
        let dir = leftover(&node, &entry.name());
        node.stand.sweep_hangs.store(true, Ordering::SeqCst);
        assert!(node.shared.recover().unwrap().is_empty());
        assert!(!dir.join("run").exists() && dir.exists());
        assert!(logged(&node, &format!("delete parts {}", entry.execution)));
        node.stand.sweep_hangs.store(false, Ordering::SeqCst);
        node.until("the folder goes", || !dir.exists());
    }

    #[test]
    fn a_pass_has_one_budget_and_the_next_begins_with_another_entry() {
        let node = Node::with(short_passes());
        for name in ["a", "b"] {
            leftover(&node, name);
            lock(&node.stand.refuse).insert(name.into(), "stuck");
        }
        assert!(node.shared.recover().unwrap().is_empty());
        node.until("both are tried", || {
            logged(&node, "sweep a") && logged(&node, "sweep b")
        });
        lock(&node.stand.refuse).clear();
        node.until("both go", || {
            fs::read_dir(node.tmp.path().join("work")).unwrap().count() == 0
        });
    }

    /// The attempt is keyed (execution, fence), as in row 1 of 10.2: the folder of a higher fence
    /// is another one, also with the same attempt number.
    #[test]
    fn a_later_try_of_an_open_attempt_leaves_a_higher_fence_alone() {
        let node = Node::with(Options {
            max_workers: 2,
            ..Options::default()
        });
        let old = super::super::testing::entry(1);
        let mut journal = lock(&node.shared.journal);
        journal.entry(&old).unwrap();
        journal.spawned(old.command, None).unwrap();
        drop(journal);
        lock(&node.shared.slots)
            .names
            .insert(old.command, old.name());
        let dir = leftover(&node, &old.name());
        node.worker(
            "spit(\"$dir/started\", ''); \
             select undef, undef, undef, 0.02 until -e \"$dir/release\"; exit 30;",
        );
        let mut newer = command(1);
        newer.command_id = Uuid::from_u128(0x2999).to_string();
        newer.fence = Some(old.fence + 1);
        let Some(pb::command::Payload::DispatchTask(task)) = &mut newer.payload else {
            panic!("a dispatch");
        };
        task.input.as_mut().unwrap().fence = old.fence + 1;
        node.dispatch(newer);
        node.until("the newer attempt runs", || {
            node.tmp.path().join("started").exists()
        });
        let name = format!("{}-{}", old.execution, old.fence + 1);
        let new = node.tmp.path().join("work").join(name);

        assert!(
            node.shared
                .try_recover(old.command, false, Instant::now())
                .unwrap()
        );

        assert!(!dir.join("run").exists() && new.join("run").exists());
        assert_eq!(
            *lock(&node.shared.dead),
            [std::ffi::OsString::from(old.name())]
        );
        fs::write(node.tmp.path().join("release"), "").unwrap();
        node.wait();
        // Not killed by the try: it ended with its own code.
        let exited = |e: &pb::PlatformEvent| {
            matches!(&e.payload, Some(pb::platform_event::Payload::WorkerExited(p))
                if p.exit_code == Some(30))
        };
        assert!(node.daemon_events().iter().any(exited));
    }

    #[test]
    fn a_stop_during_a_pass_ends_it_and_the_last_pass_waits_its_turn() {
        let node = Node::new();
        leftover(&node, "a");
        leftover(&node, "b");
        node.shared.note_leftovers();
        node.stand.sweep_hangs.store(true, Ordering::SeqCst);
        let count = |start: &str| {
            let log = lock(&node.stand.log);
            log.iter().filter(|l| l.starts_with(start)).count()
        };
        let shared = Arc::clone(&node.shared);
        let sweep = thread::spawn(move || shared.sweep());
        node.until("a deletion runs", || count("enter ") == 1);
        let shared = Arc::clone(&node.shared);
        let last = thread::spawn(move || {
            shared.stop_all("disabled");
            shared.sweep_last();
        });
        thread::sleep(Duration::from_millis(200));
        assert_eq!(count("enter "), 1, "a second deletion beside the first");
        node.stand.sweep_hangs.store(false, Ordering::SeqCst);
        node.until("both end", || sweep.is_finished() && last.is_finished());
        assert_eq!((count("sweep a"), count("sweep b")), (1, 1));
    }

    #[test]
    fn a_stop_ends_the_sweep_in_its_pause() {
        let node = Node::new();
        let shared = Arc::clone(&node.shared);
        let sweep = thread::spawn(move || shared.sweep());
        thread::sleep(Duration::from_millis(100));
        node.shared.stop_all("stopped");
        node.until("the sweep ends", || sweep.is_finished());
    }

    /// 10.4: before a disabled daemon ends. The sweep of this node never ran.
    #[test]
    fn the_last_pass_deletes_what_is_left_within_one_budget() {
        let node = Node::with(short_passes());
        let work = node.tmp.path().join("work");
        leftover(&node, "a");
        node.shared.note_leftovers();
        node.shared.stop_all("disabled");
        // A stop alone deletes nothing: the reason does not decide.
        assert!(work.join("a").exists());
        node.shared.sweep_last();
        assert!(!work.join("a").exists());
        leftover(&node, "b");
        node.shared.note_leftovers();
        lock(&node.stand.refuse).insert("b".into(), "stuck");
        let began = Instant::now();
        node.shared.sweep_last();
        assert!(began.elapsed() < Duration::from_secs(5));
        assert_eq!(*lock(&node.shared.dead), [std::ffi::OsString::from("b")]);
        // With an attempt that did not end, nothing is deleted.
        lock(&node.stand.refuse).clear();
        lock(&node.shared.slots).threads = 1;
        node.shared.sweep_last();
        assert!(work.join("b").exists());
    }

    /// A stop deletes all but the copy of the repository; the last pass deletes that.
    #[test]
    fn a_stopped_attempt_keeps_its_workspace_until_the_last_pass() {
        let node = Node::new();
        node.stand.slow_copy.store(true, Ordering::SeqCst);
        node.worker("exit 30;");
        node.dispatch(command(1));
        node.shared.stop_all("disabled");
        node.wait();
        let entry = node.log()[0].clone();
        let name = format!(
            "{}-{}",
            entry["executionId"].as_str().unwrap(),
            entry["fence"]
        );
        let workspace = node.tmp.path().join("work").join(name);
        assert!(workspace.exists() && workspace.join("repo").exists());
        for gone in ["run", "home", "tmp", "out"] {
            assert!(!workspace.join(gone).exists(), "{gone}");
        }
        // One end for the four folders, within the limit of the stop.
        let (stop, _) = node.shared.stop.get().copied().unwrap();
        delete_end_of(&node, stop);
        assert_eq!(lock(&node.shared.dead).len(), 1);
        node.shared.sweep_last();
        assert!(!workspace.exists());
    }

    #[test]
    fn a_workspace_that_cannot_be_deleted_is_left_to_the_sweep() {
        let node = Node::with(short_passes());
        lock(&node.stand.refuse).insert("delete".into(), "fail");
        node.worker("exit 30;");
        assert!(node.shared.recover().unwrap().is_empty());
        ran(&node);
        let entry = node.log()[0].clone();
        let name = format!(
            "{}-{}",
            entry["executionId"].as_str().unwrap(),
            entry["fence"]
        );
        node.until("the sweep takes it", || {
            logged(&node, &format!("sweep {name}"))
        });
    }

    /// The arguments are what a later start of the daemon finds the worker by.
    #[test]
    fn the_worker_gets_its_id_and_the_switch_only_without_isolation() {
        let node = Node::new();
        node.worker("spit(\"$dir/args\", \"@ARGV\"); exit 30;");
        ran(&node);
        let id = node.log()[0]["workerId"].as_str().unwrap().to_owned();
        // The stand-in runs without isolation; a normal build has no switch to say so.
        let switch = if cfg!(feature = "failpoints") {
            " --failpoint-skip-self-check"
        } else {
            ""
        };
        let args = fs::read_to_string(node.tmp.path().join("args")).unwrap();
        assert_eq!(args, format!("run --id {id}{switch}"));
        assert!(crate::failpoint::worker_switches(false).is_empty());
    }

    /// Section 7: the test looks at the process table before the first evidence file is copied.
    #[test]
    fn the_copy_of_the_evidence_passes_the_stop_first() {
        use super::super::Space as _;
        use crate::failpoint::{PASSED, Stop};
        let tmp = crate::identity::testing::TempDir::new();
        let work = tmp.path().join("work");
        let attempt = crate::workspace::Attempt::create(&work, "e-1").unwrap();
        PASSED.take();
        let redactor = Arc::new(wb_domain::redact::Redactor::new(None));
        let artifacts = tmp.path().join("artifacts");
        attempt
            .evidence(&artifacts, Uuid::nil(), redactor, 1024)
            .unwrap();
        assert_eq!(PASSED.take(), [Stop::Evidence]);
    }

    /// The folder that was compared with the grant is what gets copied, by its descriptor.
    #[test]
    fn the_copy_is_made_from_the_folder_that_the_consent_holds() {
        let node = Node::new();
        node.worker("exit 30;");
        let outside = crate::identity::testing::TempDir::new();
        let repo = outside.path().canonicalize().unwrap().join("repo");
        fs::create_dir(&repo).unwrap();
        let _home = grant(&node, &repo);
        let mut command = command(1);
        if let Some(pb::command::Payload::DispatchTask(task)) = &mut command.payload {
            task.workspace.as_mut().unwrap().repo_path = Some(repo.to_str().unwrap().to_owned());
        }
        node.dispatch(command);
        node.wait();
        let copied = format!("copy held {}", repo.display());
        let log = node.stand.log.lock().unwrap();
        assert!(log.contains(&copied), "{log:?} {:?}", node.told());
    }

    /// Section 3.3: what the consent holds is judged and copied, also when the path of the command
    /// leads elsewhere by then.
    #[test]
    fn a_link_that_is_pointed_elsewhere_after_the_consent_changes_nothing() {
        // Not in the temporary folder: on Linux that lies below `/tmp`, which no entry may touch.
        let outside = crate::identity::testing::TempDir::beside_the_tests();
        let root = outside.path().canonicalize().unwrap();
        let (repo, other, link) = (root.join("repo"), root.join("other"), root.join("link"));
        fs::create_dir(&repo).unwrap();
        fs::create_dir(&other).unwrap();
        fs::write(repo.join("secret"), "x").unwrap();
        std::os::unix::fs::symlink(&repo, &link).unwrap();
        let node = launched("spit(\"$dir/args\", \"@ARGV\"); hello(1); start(); exit 0;");
        let _home = grant(&node, &repo);
        let (pointed, elsewhere) = (link.clone(), other.clone());
        *lock(&node.stand.after_consent) = Some(Box::new(move || {
            fs::remove_file(&pointed).unwrap();
            std::os::unix::fs::symlink(&elsewhere, &pointed).unwrap();
        }));
        let order = Order {
            deny: vec![repo.join("secret").to_str().unwrap().to_owned()],
            ..Order::default()
        };
        let mut command = super::super::testing::order(1, &order);
        if let Some(pb::command::Payload::DispatchTask(task)) = &mut command.payload {
            task.workspace.as_mut().unwrap().repo_path = Some(link.to_str().unwrap().to_owned());
        }
        // The test's workspace copies nothing: the file of the copy is put there while it "copies".
        node.stand.slow_copy.store(true, Ordering::SeqCst);
        node.dispatch(command);
        node.until("the copy", || {
            lock(&node.stand.log)
                .iter()
                .any(|line| line.starts_with("copy held"))
        });
        let name = super::super::testing::entry(1).name();
        let copy = node.tmp.path().join("work").join(name).join("repo");
        fs::write(copy.join("secret"), "").unwrap();
        node.stand.slow_copy.store(false, Ordering::SeqCst);
        node.wait();
        assert_eq!(fs::read_link(&link).unwrap(), other);
        let copied = format!("copy held {}", repo.display());
        assert!(lock(&node.stand.log).contains(&copied), "{:?}", node.told());
        // The place in the copy, known only to who judges the held folder.
        let args = fs::read_to_string(node.tmp.path().join("args")).unwrap();
        assert!(args.contains("/work/repo/secret"), "{args}");
    }

    /// Grants the project of the commands of the tests `repo`, in the real grants file. The folder
    /// is the home folder of the daemon.
    fn grant(node: &Node, repo: &std::path::Path) -> crate::identity::testing::TempDir {
        use std::os::unix::fs::PermissionsExt as _;
        let home = crate::identity::testing::TempDir::new();
        *node.stand.home.lock().unwrap() = Some(home.path().to_owned());
        // The project of the commands of the tests.
        let grant = format!(
            "[project.00000000-0000-0000-0000-000000000004]\npath = \"{}\"\n\
             granted_at = \"2026-12-25T00:00:00.000000Z\"\nuser = 0\nscope = \"policy\"\n",
            repo.display()
        );
        let file = node.tmp.path().join("grants.toml");
        fs::write(&file, grant).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        home
    }

    /// 10C: without a consent nothing is made, not even a workspace.
    #[test]
    fn a_refused_consent_makes_nothing() {
        let node = Node::new();
        node.worker("spit(\"$dir/started\", '');");
        *node.stand.consent.lock().unwrap() = Some("grant");
        node.dispatch(command(1));
        node.wait();
        assert_eq!(node.told(), ["rejected consent_missing"]);
        assert!(!node.tmp.path().join("started").exists());
        assert!(!node.tmp.path().join("work").exists());
    }

    /// Step 3 of 1.1: what the copy and the walk find ends the attempt before a process.
    #[test]
    fn a_hit_of_the_copy_or_of_the_walk_starts_no_worker() {
        // Not the temporary folder: on Linux that lies below `/tmp`, which admission refuses.
        let beside = std::env::current_exe().unwrap().canonicalize().unwrap();
        let folder = beside
            .parent()
            .unwrap()
            .join(format!("wb-walk-{}", Uuid::now_v7()));
        fs::create_dir(&folder).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(folder.join("fifo"))
            .status()
            .unwrap();
        assert!(made.success());
        let read_only = vec![folder.to_str().unwrap().to_owned()];
        let failed = ["accepted", "failed sandbox.setup_failed setup false"];
        for second_name in [false, true] {
            let node = Node::new();
            node.worker("spit(\"$dir/started\", ''); exit 30;");
            node.stand.second_name.store(second_name, Ordering::SeqCst);
            let o = Order {
                // The walk reads the repository, which the stand-in for the copy does not.
                read_only: if second_name {
                    Vec::new()
                } else {
                    read_only.clone()
                },
                ..Order::default()
            };
            let mut command = order(1, &o);
            let repo = node.tmp.path().to_str().unwrap().to_owned();
            if let Some(pb::command::Payload::DispatchTask(task)) = &mut command.payload {
                task.workspace.as_mut().unwrap().repo_path = Some(repo);
            }
            node.dispatch(command);
            node.wait();
            assert_eq!(node.told(), failed, "{second_name}");
            assert!(!node.tmp.path().join("started").exists(), "{second_name}");
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn isolation_is_checked_before_each_start_and_no_targets_means_no_process() {
        for case in 0..3 {
            let node = Node::new();
            node.worker("spit(\"$dir/started\", ''); exit 30;");
            match case {
                // The binary of the agent was replaced between two starts.
                0 => node.stand.may_skip.store(false, Ordering::SeqCst),
                1 => {}
                _ => node.stand.no_targets.store(true, Ordering::SeqCst),
            }
            let told = ran(&node);
            let started = node.tmp.path().join("started").exists();
            if case == 1 {
                assert!(started, "{told:?}");
                // `none` in the event of a test build only.
                let word = if cfg!(feature = "failpoints") {
                    "none"
                } else {
                    "process"
                };
                let words: Vec<String> = node
                    .daemon_events()
                    .iter()
                    .filter_map(|e| match &e.payload {
                        Some(pb::platform_event::Payload::WorkerStarted(p)) => {
                            Some(p.isolation.clone())
                        }
                        _ => None,
                    })
                    .collect();
                assert_eq!(words, [word]);
                continue;
            }
            assert!(!started);
            assert_eq!(
                told,
                ["accepted", "failed sandbox.setup_failed setup false"]
            );
        }
        // A worker that cannot be executed.
        let node = Node::new();
        assert_eq!(ran(&node)[1], "failed sandbox.setup_failed setup false");
        assert_eq!(node.states(), ["accepted", "spawned", "ended", "closed"]);
    }

    #[test]
    fn the_worker_gets_an_environment_built_from_nothing() {
        let node = Node::new();
        node.worker(
            "spit(\"$dir/env\", join('', map { \"$_=$ENV{$_}\\n\" } sort keys %ENV)); exit 0;",
        );
        ran(&node);
        let env = fs::read_to_string(node.tmp.path().join("env")).unwrap();
        let names: Vec<&str> = env
            .lines()
            .map(|l| l.split('=').next().unwrap())
            // Perl on macOS adds this one itself.
            .filter(|n| !["LANG", "__CF_USER_TEXT_ENCODING"].contains(n))
            .collect();
        assert_eq!(
            names,
            [
                "HOME",
                "PATH",
                "TMPDIR",
                "WB_ADAPTER_TEST_AGENT_BINARY",
                "WB_OUTPUT_DIR"
            ]
        );
        assert!(env.contains("-1/home\n") && env.contains("-1/out\n"));
    }

    /// A living worker whose events find no room: it goes on when `ack` of another stream frees
    /// some. Real spool, real pipe.
    #[test]
    fn a_blocked_living_worker_goes_on_when_room_is_made() {
        const CAP: u64 = 1 << 20;
        // Below the 80 percent at which nothing new is accepted.
        let node = Node::with(Options {
            cap: CAP,
            old_bytes: CAP * 3 / 4,
            ..Options::default()
        });
        let mut events = Events::new();
        let mut run = vec![events.started()];
        // Far more than the room, the pipe and the events that the daemon holds.
        run.extend((0..1500).map(|_| events.progress()));
        run.push(events.failed());
        replay(&node, &run, "exit 0;");
        node.dispatch(command(1));
        // Stopped: the same number for 500 ms.
        let (stored, since) = (Cell::new(0), Cell::new(Instant::now()));
        node.until("the stream stops growing", || {
            let now = node.worker_events().len();
            if now != stored.get() {
                stored.set(now);
                since.set(Instant::now());
            }
            now > 0 && since.get().elapsed() >= Duration::from_millis(500)
        });
        assert!(stored.get() < run.len(), "{}", stored.get());
        assert_eq!(node.shared.slots.lock().unwrap().threads, 1);
        lock(&node.spool).ack(node.old.0, node.old.1);
        node.wait();
        let expected: Vec<u64> = (1..=run.len() as u64).collect();
        assert_eq!(numbers(&node.worker_events()), expected);
        assert_eq!(node.told(), ["accepted", "started", "exited"]);
    }

    /// A dead worker whose events find no room: all of them are written, above the cap.
    #[test]
    fn what_a_dead_worker_left_is_stored_whole_at_the_full_cap() {
        // Its reserve for the daemon, 128 KiB, holds what the worker leaves.
        const CAP: u64 = 8 << 20;
        let node = Node::with(Options {
            cap: CAP,
            ..Options::default()
        });
        let mut events = Events::new();
        let mut run = vec![events.started()];
        run.extend((0..80).map(|_| events.progress()));
        run.push(events.failed());
        node.file("run", &frames(&run));
        node.worker("hello(); start(); sleep 1 until -e \"$dir/go\"; events('run'); exit 0;");
        node.dispatch(command(1));
        node.until("WORKER_STARTED", || node.daemon_events().len() >= 2);
        // Now living workers have no room at all.
        let filler = pb::PlatformEvent {
            event_id: "x".repeat(1000),
            ..Default::default()
        };
        {
            let mut spool = lock(&node.spool);
            while spool.append(vec![filler.clone(); 4]).is_ok() {
                if node.shared.gauge.used_percent() >= 99 {
                    break;
                }
            }
        }
        node.file("go", b"");
        node.wait();
        assert_eq!(node.worker_events().len(), run.len());
        assert_eq!(
            exit_of(&node.daemon_events()).final_worker_seq,
            run.len() as u64
        );
    }

    /// The writes of one run, cut after each of them: what the next start does with the rest.
    #[test]
    fn a_crash_between_any_two_writes_loses_nothing_and_writes_no_event_twice() {
        // The worker dies without an end event, or after one.
        for ends in [false, true] {
            // One whole run to take the writes from.
            let node = Node::new();
            let mut events = Events::new();
            let event = if ends {
                events.failed()
            } else {
                events.started()
            };
            replay(&node, &[event], "exit 1;");
            ran(&node);
            let log = fs::read_to_string(node.tmp.path().join("commands.log")).unwrap();
            let lines: Vec<&str> = log.split_inclusive('\n').collect();
            let daemon = node.daemon_events();
            let worker = node.worker_events();
            let stream = Uuid::parse_str(&worker[0].stream_id).unwrap();
            let all = if ends { 3 } else { 4 };
            assert_eq!((lines.len(), daemon.len(), worker.len()), (4, all, 1));
            // Line accepted, TASK_ACCEPTED, the stream, line spawned, WORKER_STARTED and the
            // worker's event in either order (the first waits for room while the second is
            // written), line ended, the end events in one write, line closed. As
            // (lines, daemon events, worker events).
            let writes = [
                (1, 0, 0),
                (1, 1, 0),
                (2, 1, 0),
                (2, 1, 1),
                (2, 2, 0),
                (2, 2, 1),
                (3, 2, 1),
                (3, all, 1),
                // `WORKER_EXITED` is stored and `EXECUTION_FAILED` is not.
                (3, all - 1, 1),
                (4, all, 1),
            ];
            for (cut, (kept_lines, kept_daemon, kept_worker)) in writes.into_iter().enumerate() {
                let tmp = TempDir::new();
                fs::write(
                    tmp.path().join("commands.log"),
                    lines[..kept_lines].concat(),
                )
                .unwrap();
                let spool =
                    super::super::testing::open_spool(tmp.path(), Uuid::from_u128(1), 1 << 26);
                if kept_daemon > 0 {
                    lock(&spool).append(daemon[..kept_daemon].to_vec()).unwrap();
                }
                if cut >= 2 {
                    let mut kept =
                        crate::spool::WorkerStream::create(&spool, stream, Uuid::from_u128(9))
                            .unwrap();
                    kept.append(&worker[..kept_worker]).unwrap();
                }
                drop(spool);
                let next = Node { tmp, ..Node::new() };
                assert!(next.restarted().recover().unwrap().is_empty());
                // A second start changes nothing.
                assert!(next.restarted().recover().unwrap().is_empty());
                let after = daemon_events(next.tmp.path());
                let mut expected = vec!["accepted".to_owned()];
                if kept_daemon >= 2 {
                    expected.push("started".to_owned());
                }
                if kept_lines == 1 {
                    expected.push("failed worker.spawn_failed daemon_restart false".to_owned());
                } else {
                    expected.push("exited".to_owned());
                    if kept_lines == 2 && !(ends && kept_worker == 1) {
                        expected.push("failed worker.orphaned daemon_restart true".to_owned());
                    } else if kept_lines > 2 && !ends {
                        expected.push("failed worker.crashed exit true".to_owned());
                    }
                }
                assert_eq!(told(&after), expected, "cut {cut}, ends {ends}");
                if kept_lines == 2 {
                    assert_eq!(exit_of(&after).final_worker_seq, kept_worker as u64);
                }
                let ids: std::collections::BTreeSet<&str> =
                    after.iter().map(|e| e.event_id.as_str()).collect();
                assert_eq!(ids.len(), after.len(), "cut {cut}");
                assert_eq!(after[0].event_id, daemon[0].event_id);
                if kept_lines > 2 {
                    assert_eq!(after.last().unwrap().event_id, daemon[all - 1].event_id);
                }
                let journal = Journal::open(next.tmp.path()).unwrap();
                assert!(journal.open_attempts().is_empty(), "cut {cut}");
            }
        }
    }

    #[test]
    fn a_start_without_room_returns_and_closes_the_attempt_once_room_is_made() {
        const CAP: u64 = 4 << 20;
        // The daemon's own bytes are at the cap: not one more of its events fits.
        let node = Node::with(Options {
            cap: CAP,
            old_bytes: CAP - 20_000,
            ..Options::default()
        });
        let filler = pb::PlatformEvent::default();
        while lock(&node.spool).append(vec![filler.clone()]).is_ok() {}
        let mut journal = Journal::open(node.tmp.path()).unwrap();
        let entry = super::super::testing::entry(1);
        journal.entry(&entry).unwrap();
        journal.spawned(entry.command, None).unwrap();
        drop(journal);
        let shared = Arc::clone(&node.shared);
        *lock(&shared.journal) = Journal::open(node.tmp.path()).unwrap();
        let dir = leftover(&node, &entry.name());
        let copies = node.tmp.path().join("artifacts");
        let copies = copies.join(entry.execution.to_string());
        fs::create_dir_all(&copies).unwrap();
        fs::write(copies.join(".part-cut"), "old").unwrap();
        let began = Instant::now();
        assert_eq!(shared.recover().unwrap(), [entry.command]);
        assert!(!copies.join(".part-cut").exists());
        // A newer attempt of the same execution writes its copy now.
        fs::write(copies.join(".part-newer"), "new").unwrap();
        assert!(began.elapsed() < Duration::from_secs(10));
        assert_eq!(node.states(), ["accepted", "spawned", "ended"]);
        assert_eq!(shared.slots.lock().unwrap().names.len(), 1);
        // Still no room: the same line, not a second one.
        let until = Instant::now();
        assert!(!shared.try_recover(entry.command, false, until).unwrap());
        lock(&node.spool).ack(node.old.0, node.old.1);
        // No room: its workspace is deleted to make some. An open attempt is not the sweep's.
        assert!(!dir.exists() && lock(&shared.dead).is_empty());
        assert!(shared.try_recover(entry.command, false, until).unwrap());
        assert!(copies.join(".part-newer").exists());
        assert_eq!(
            *lock(&shared.dead),
            [std::ffi::OsString::from(entry.name())]
        );
        assert_eq!(node.states(), ["accepted", "spawned", "ended", "closed"]);
        assert!(shared.slots.lock().unwrap().names.is_empty());
        let ended = node.log()[2].clone();
        let ids: Vec<String> = node
            .daemon_events()
            .into_iter()
            .map(|e| e.event_id)
            .filter(|id| !id.is_empty())
            .collect();
        assert_eq!(
            ids,
            [&ended["exitedEventId"], &ended["failedEventId"]]
                .map(|id| id.as_str().unwrap().to_owned())
        );
    }

    #[test]
    fn an_end_event_behind_damage_counts_as_lost() {
        let node = Node::new();
        let mut events = Events::new();
        let run = [events.started(), events.progress(), events.failed()];
        let entry = events.entry;
        let mut stream =
            crate::spool::WorkerStream::create(&node.spool, entry.stream, entry.worker).unwrap();
        stream.append(&run).unwrap();
        // One byte of the second record.
        let dir = node.tmp.path().join("spool").join(entry.stream.to_string());
        let segment = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.file_name().is_some_and(|n| n != "meta"))
            .unwrap();
        let mut bytes = fs::read(&segment).unwrap();
        let first = 8 + u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        bytes[first + 12] ^= 1;
        fs::write(&segment, bytes).unwrap();
        let mut journal = lock(&node.shared.journal);
        journal.entry(&entry).unwrap();
        journal.spawned(entry.command, None).unwrap();
        drop(journal);
        assert!(node.shared.recover().unwrap().is_empty());
        assert_eq!(
            node.told(),
            ["exited", "failed worker.orphaned daemon_restart true"]
        );
        assert_eq!(exit_of(&node.daemon_events()).final_worker_seq, 1);
    }

    #[test]
    fn an_open_attempt_of_another_node_gets_no_event() {
        let node = Node::new();
        let mut journal = Journal::open(node.tmp.path()).unwrap();
        let mut entry = super::super::testing::entry(1);
        entry.node = Uuid::from_u128(77);
        journal.entry(&entry).unwrap();
        journal.spawned(entry.command, None).unwrap();
        drop(journal);
        let next = node.restarted();
        assert!(next.recover().unwrap().is_empty());
        assert!(node.daemon_events().is_empty());
        assert_eq!(node.states(), ["accepted", "spawned", "closed"]);
    }

    /// One `fsync` for each event of a dead worker would take minutes on a slow disk.
    #[test]
    fn what_a_dead_worker_left_is_written_in_groups() {
        let node = Node::new();
        node.stand.slow_write.store(true, Ordering::SeqCst);
        let mut events = Events::new();
        let mut run = vec![events.started()];
        run.extend((0..60).map(|_| events.progress()));
        run.push(events.failed());
        replay(&node, &run, "exit 0;");
        ran(&node);
        assert_eq!(node.worker_events().len(), run.len());
        let writes = lock(&node.stand.log)
            .iter()
            .filter(|l| *l == "write")
            .count();
        assert!(writes <= 6, "{writes}");
    }

    #[test]
    fn frames_are_read_and_the_cut_and_the_bad_are_told_apart() {
        let body = pb::WorkerIpc {
            frame: Some(Frame::Hello(pb::IpcHello::default())),
        }
        .encode_to_vec();
        let whole = [&u32::to_be_bytes(body.len() as u32)[..], &body].concat();
        let kind = |bytes: &[u8]| match read_frame(&mut &*bytes) {
            None => "end",
            Some(Output::Frame(_, size)) => {
                assert_eq!(size, bytes.len());
                "frame"
            }
            Some(Output::Bad) => "bad",
            Some(Output::Cut) => "cut",
        };
        assert_eq!(kind(b""), "end");
        assert_eq!(kind(&whole), "frame");
        assert_eq!(kind(&whole[..2]), "cut");
        assert_eq!(kind(&whole[..whole.len() - 1]), "cut");
        assert_eq!(kind(&u32::to_be_bytes(FRAME_MAX as u32 + 1)), "bad");
        assert_eq!(kind(&u32::to_be_bytes(0)), "bad");
    }

    #[test]
    fn stderr_is_redacted_escaped_prefixed_and_bounded() {
        let redactor =
            Redactor::with_secrets(vec![("k".into(), "hunter2-hunter2".into())]).unwrap();
        let mut out = Vec::new();
        let text = b"a hunter2-hunter2\n\x1b[2J\xc2\x9bb\nc".to_vec();
        forward(&text[..], &redactor, Uuid::nil(), &mut out);
        let prefix = format!("worker {}: ", Uuid::nil());
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("{prefix}a [REDACTED:k]\n{prefix}\\x1b[2J\\xc2\\x9bb\n{prefix}c\n")
        );
        let mut out = Vec::new();
        let long = vec![b'x'; STDERR_MAX + 100_000];
        forward(&long[..], &redactor, Uuid::nil(), &mut out);
        // Cut at 4 KiB, and each part is a line of its own with the prefix.
        let lines = STDERR_MAX / LINE_MAX;
        assert_eq!(out.len(), STDERR_MAX + lines * (prefix.len() + 1));
        assert!(
            out.split_inclusive(|b| *b == b'\n')
                .all(|line| line.starts_with(prefix.as_bytes()) && line.ends_with(b"\n"))
        );
    }

    /// The number of ignored entries that `copy_repo` returns arrives in the WORKER_STARTED event.
    #[test]
    fn t12e12u_the_number_of_the_copy_arrives_in_the_event() {
        let node = Node::new();
        node.stand.ignored_entries.store(5, Ordering::SeqCst);
        replay(&node, &success(&mut Events::new()), "exit 0;");
        let _ = ran(&node);
        let stored = node.daemon_events();
        assert_eq!(ignored_entries(&stored), Some(5));
    }

    /// Zero ignored entries is sent as Some(0), not None.
    #[test]
    fn t12e12u_zero_arrives() {
        let node = Node::new();
        node.stand.ignored_entries.store(0, Ordering::SeqCst);
        replay(&node, &success(&mut Events::new()), "exit 0;");
        let _ = ran(&node);
        let stored = node.daemon_events();
        assert_eq!(ignored_entries(&stored), Some(0));
    }

    /// The number of ignored entries is correctly set even with a large value.
    #[test]
    fn t12e12u_a_large_number_of_ignored_entries() {
        let node = Node::new();
        node.stand.ignored_entries.store(1234, Ordering::SeqCst);
        replay(&node, &success(&mut Events::new()), "exit 0;");
        let _ = ran(&node);
        let stored = node.daemon_events();
        assert_eq!(ignored_entries(&stored), Some(1234));
    }
}
