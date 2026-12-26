//! An enrolled daemon with a repository and a feed, and what it wrote (WB-010 tasks B-05 and
//! C-08). Not in `support/mod.rs`: it needs `n_common`, so only the two `d_` files include it.
#![allow(
    dead_code,
    reason = "two test files include this module and each uses a subset"
)]

use std::io::Write as _;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rcgen::{ExtendedKeyUsagePurpose, SanType};
use serde_json::{Value, json};
use uuid::Uuid;
use wb_proto::pb;
use wb_proto::pb::EventType as Kind;
use wb_proto::pb::platform_event::Payload;

use crate::n_common::*;
use crate::support::daemon::{Daemon, Running, bin};
use crate::support::feed::*;
use crate::support::node_client::{Leaf, TestCa};
use crate::support::sandbox::{CAPABILITY, STOPS, Stops};
use crate::support::server::workspace_root;

/// Longest wait for the daemon; a slow hosted runner is inside it.
pub const SOON: Duration = Duration::from_secs(90);

// ---- the programs ----

fn id_of_a_project() -> String {
    Uuid::now_v7().to_string()
}

/// The misbehaving worker. `cargo test --workspace` builds it; `--test` alone does not.
pub fn fake_worker() -> PathBuf {
    let test = std::env::current_exe().expect("the path of the test");
    let path = test.parent().and_then(Path::parent).expect("target");
    let path = path.join("examples").join("fake_worker");
    assert!(
        path.is_file(),
        "{} is missing: run `cargo build -p wb-acceptance --example fake_worker`",
        path.display()
    );
    path
}

/// The last lines of a daemon's log, for the log of the job: the files die with the runner. The log
/// of a daemon holds no key and no token; a line that could is left out all the same.
pub fn log_tail(log: &Path) -> String {
    let log = std::fs::read_to_string(log).unwrap_or_default();
    let lines: Vec<&str> = log
        .lines()
        .filter(|line| {
            let line = line.to_lowercase();
            ![
                "token",
                "private key",
                "-----begin",
                "api_key",
                "authorization",
            ]
            .iter()
            .any(|word| line.contains(word))
        })
        .collect();
    lines[lines.len().saturating_sub(40)..].join("\n")
}

/// `wb-worker` or `wb-fake-agent` next to the daemon.
pub fn beside_the_daemon(name: &str) -> PathBuf {
    let daemon = bin().canonicalize().expect("the daemon");
    let path = daemon.with_file_name(name);
    assert!(
        path.is_file(),
        "{} is missing: run `cargo build -p {name} --target-dir target/wb-acceptance`",
        path.display()
    );
    path
}

/// A prompt for the real worker and `wb-fake-agent`.
pub fn agent(mode: Value) -> String {
    format!("wb-fake-agent: {mode}\nCount the lines of a.txt.")
}

pub fn recording() -> PathBuf {
    let path = "crates/wb-worker/tests/recordings/claude-code/2.1.346/success.jsonl";
    workspace_root().join(path)
}

/// The agent prints its first message and stays: the worker runs until it is stopped.
pub fn hang() -> String {
    agent(json!(["hang", recording(), 1]))
}

/// The agent ends with a success.
pub fn dump() -> String {
    agent(json!(["dump"]))
}

/// A prompt for the misbehaving worker.
pub fn script(steps: &[Value]) -> String {
    format!("wb-fake-worker: {}", Value::from(steps.to_vec()))
}

pub fn started_event() -> Value {
    json!(["event", "execution.started", {}])
}

// ---- what the daemon wrote ----

pub fn kind(event: &pb::PlatformEvent) -> Kind {
    Kind::try_from(event.event_type).expect("a known event type")
}

/// The events of the daemon's streams that name the execution, oldest first.
pub fn daemon_events(data: &Path, execution: &str) -> Vec<pb::PlatformEvent> {
    streams(data)
        .into_iter()
        .filter(|s| s.meta.is_none())
        .flat_map(|s| s.events)
        .filter(|e| e.execution_id.as_deref() == Some(execution))
        .collect()
}

pub fn worker_events(data: &Path, worker: &str) -> Vec<pb::PlatformEvent> {
    streams(data)
        .into_iter()
        .filter(|s| s.meta.as_ref().is_some_and(|m| m["workerId"] == worker))
        .flat_map(|s| s.events)
        .collect()
}

pub fn started(data: &Path, execution: &str) -> Option<pb::WorkerStartedPayload> {
    daemon_events(data, execution)
        .into_iter()
        .find_map(|e| match e.payload {
            Some(Payload::WorkerStarted(p)) => Some(p),
            _ => None,
        })
}

pub fn count(events: &[pb::PlatformEvent], of: Kind) -> usize {
    events.iter().filter(|e| kind(e) == of).count()
}

pub fn lines_of(data: &Path, state: &str) -> usize {
    commands_log(data)
        .iter()
        .filter(|l| l["state"] == state)
        .count()
}

pub fn contiguous(events: &[pb::PlatformEvent]) {
    for (i, event) in events.iter().enumerate() {
        assert_eq!(event.sequence, i as u64 + 1, "a gap in the worker stream");
    }
}

/// One attempt after its line `closed`.
pub struct Ended {
    /// `None`: no worker was started.
    pub started: Option<pb::WorkerStartedPayload>,
    /// `WORKER_EXITED` with its event id.
    pub exited: Option<(String, pb::WorkerExitedPayload)>,
    /// The daemon's `EXECUTION_FAILED` with its causation id.
    pub failed: Option<(Option<String>, pb::ExecutionFailedPayload)>,
    pub daemon: Vec<pb::PlatformEvent>,
    pub worker: Vec<pb::PlatformEvent>,
}

impl Ended {
    pub fn read(data: &Path, execution: &str) -> Ended {
        let daemon = daemon_events(data, execution);
        let started = started(data, execution);
        let worker = started
            .as_ref()
            .map(|w| worker_events(data, &w.worker_id))
            .unwrap_or_default();
        let exited = daemon.iter().find_map(|e| match &e.payload {
            Some(Payload::WorkerExited(p)) => Some((e.event_id.clone(), p.clone())),
            _ => None,
        });
        let failed = daemon.iter().find_map(|e| match &e.payload {
            Some(Payload::ExecutionFailed(p)) => Some((e.causation_id.clone(), p.clone())),
            _ => None,
        });
        Ended {
            started,
            exited,
            failed,
            daemon,
            worker,
        }
    }

    pub fn exit(&self) -> &pb::WorkerExitedPayload {
        &self.exited.as_ref().expect("WORKER_EXITED").1
    }

    /// Code, reason and `workerSpawned` of the daemon's `EXECUTION_FAILED`.
    pub fn failure(&self) -> Option<(&str, &str, bool)> {
        self.failed.as_ref().map(|(_, p)| {
            (
                p.error.as_ref().map_or("", |e| e.code.as_str()),
                p.reason.as_deref().unwrap_or_default(),
                p.worker_spawned.expect("workerSpawned"),
            )
        })
    }
}

// ---- the node ----

/// An enrolled daemon with `daemon.toml`, a repository and a feed. Fields drop in order: the
/// daemon first, then whatever still names the data directory.
pub struct Node {
    pub run: Option<Running>,
    pub _sweep: Sweep,
    pub d: Daemon,
    pub plane: Option<FakePlane>,
    pub id: String,
    /// The daemon starts with this file open, see `Daemon::run_holding`.
    pub held: Option<PathBuf>,
    /// The project of every command of this node.
    pub project: String,
    pub repo: PathBuf,
    /// What a wait that runs out adds to its message: part D puts the containers here.
    pub more: Option<Box<dyn Fn() -> String>>,
}

impl Node {
    /// Against the fake control plane. `head` is the top of `daemon.toml`.
    pub async fn new(head: &str) -> Node {
        beside_the_daemon("wb-worker");
        let agent = beside_the_daemon("wb-fake-agent");
        Node::enrolled(head, &agent, "repo", Some("repo")).await
    }

    /// `repo` and `granted`: folders below the root of the test; `None`: no consent.
    pub async fn enrolled(head: &str, agent: &Path, repo: &str, granted: Option<&str>) -> Node {
        let owner = Some(OWNER);
        Node::enrolled_as("personal", owner, head, agent, repo, granted).await
    }

    /// As `enrolled`, on a node of this kind and owner.
    pub async fn enrolled_as(
        kind: &str,
        owner: Option<&str>,
        head: &str,
        agent: &Path,
        repo: &str,
        granted: Option<&str>,
    ) -> Node {
        let ca = Arc::new(TestCa::new());
        let listener = ca.sign(Leaf {
            sans: vec![SanType::IpAddress([127, 0, 0, 1].into())],
            usages: vec![ExtendedKeyUsagePurpose::ServerAuth],
            expired: false,
        });
        let chain = format!("{}{}", listener.cert_pem, ca.pem);
        let id = Uuid::now_v7().to_string();
        let key = listener.key_pem;
        let plane = FakePlane::start_as(chain, key, ca.clone(), &id, kind, owner).await;
        let d = lone_daemon();
        let token = forged_token(&plane.url, &fingerprint(&ca.pem), 9);
        let out = d.enroll(&token).await;
        assert_eq!(out.status.code(), Some(0), "enroll: {}", text_of(&out));
        Node::build(d, id, Some(plane), head, agent, repo, granted)
    }

    pub fn over(d: Daemon, id: String, plane: Option<FakePlane>, head: &str) -> Node {
        beside_the_daemon("wb-worker");
        let agent = beside_the_daemon("wb-fake-agent");
        Node::build(d, id, plane, head, &agent, "repo", Some("repo"))
    }

    fn build(
        d: Daemon,
        id: String,
        plane: Option<FakePlane>,
        head: &str,
        agent: &Path,
        repo: &str,
        granted: Option<&str>,
    ) -> Node {
        let config = format!(
            "{head}[adapters.claude-code]\nbinary = \"{}\"\n",
            agent.display()
        );
        private_file(&d.data_dir.join("daemon.toml"), config.as_bytes());
        private_file(&d.root.join("feed"), b"");
        let repo = d.root.join(repo);
        std::fs::create_dir_all(&repo).expect("mkdir");
        std::fs::write(repo.join("a.txt"), "one\ntwo\n").expect("a.txt");
        let project = id_of_a_project();
        if let Some(granted) = granted {
            std::fs::create_dir_all(d.root.join(granted)).expect("mkdir");
            grant(&d.data_dir, &project, &d.root.join(granted));
        }
        Node {
            run: None,
            _sweep: Sweep(d.data_dir.clone()),
            d,
            plane,
            id,
            held: None,
            project,
            repo,
            more: None,
        }
    }

    /// Every report that reached the control plane, oldest first: does it name `process`?
    pub fn reports(&self) -> Vec<bool> {
        use pb::daemon_message::Body;
        let received = self.plane.as_ref().expect("the control plane").received();
        received
            .iter()
            .filter_map(|m| match &m.body {
                Some(Body::Hello(hello)) => Some(&hello.capabilities),
                Some(Body::CapabilityReport(report)) => Some(&report.capabilities),
                _ => None,
            })
            .map(|all| all.iter().any(|c| c.key == CAPABILITY))
            .collect()
    }

    pub fn data(&self) -> PathBuf {
        self.d.data_dir.clone()
    }

    pub fn root(&self) -> PathBuf {
        self.d.root.clone()
    }

    pub fn repo(&self) -> PathBuf {
        self.repo.clone()
    }

    pub fn workspace(&self, d: &Dispatch) -> PathBuf {
        let name = format!("{}-{}", d.execution, d.fence);
        self.d.data_dir.join("work").join(name)
    }

    pub fn command(&self, prompt: String) -> Dispatch {
        let mut command = Dispatch::new(&self.repo, prompt);
        command.project = self.project.clone();
        command
    }

    pub fn dispatch(&self, d: &Dispatch) {
        append(&self.d.root.join("feed"), &d.command(&self.id));
    }

    /// `run` with the feed and `vars`.
    pub fn run_with(&mut self, vars: &[(&str, &str)]) {
        let feed = self.d.root.join("feed");
        let mut all = vec![
            ("PATH", "/usr/bin:/bin"),
            ("WB_TEST_FEED", feed.to_str().expect("UTF-8")),
        ];
        all.extend_from_slice(vars);
        self.run = Some(self.d.run_holding(&all, self.held.as_deref()));
    }

    /// The real worker, without isolation.
    pub fn start(&mut self, vars: &[(&str, &str)]) {
        let mut all = vec![("WB_TEST_SKIP_ISOLATION", "1")];
        all.extend_from_slice(vars);
        self.run_with(&all);
    }

    /// The misbehaving worker, without isolation.
    pub fn start_fake(&mut self, vars: &[(&str, &str)]) {
        let worker = fake_worker();
        let mut all = vec![("WB_TEST_WORKER_BIN", worker.to_str().expect("UTF-8"))];
        all.extend_from_slice(vars);
        self.start(&all);
    }

    pub async fn kill(&mut self) {
        self.run.take().expect("a daemon").kill().await;
    }

    /// Waits until `found` gives a value. Fails at once if the daemon ended.
    pub async fn until<T>(
        &mut self,
        what: &str,
        limit: Duration,
        mut found: impl FnMut(&Path) -> Option<T>,
    ) -> T {
        let data = self.data();
        let deadline = Instant::now() + limit;
        let more = self.more.as_ref();
        let more = || more.map(|f| f()).unwrap_or_default();
        loop {
            if let Some(value) = found(&data) {
                return value;
            }
            let run = self.run.as_mut().expect("a daemon");
            let log = run.log_path().to_path_buf();
            if let Some(end) = run.exited() {
                let tail = log_tail(&log);
                panic!(
                    "the daemon ended ({end}) while waiting for {what}; its log: {}\n{tail}\n{}",
                    log.display(),
                    more()
                );
            }
            assert!(
                Instant::now() < deadline,
                "not within {limit:?}: {what}; the log of the daemon: {}\n{}\n{}",
                log.display(),
                log_tail(&log),
                more()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The exit of a daemon that is expected to end.
    pub async fn gone(&mut self) -> std::process::ExitStatus {
        let run = self.run.as_mut().expect("a daemon");
        let log = run.log_path().display().to_string();
        let deadline = Instant::now() + SOON;
        loop {
            if let Some(end) = run.exited() {
                return end;
            }
            assert!(
                Instant::now() < deadline,
                "the daemon did not end; its log: {log}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The attempt of a command, once its line `closed` is written.
    pub async fn closed(&mut self, d: &Dispatch) -> Ended {
        self.until("the line `closed`", SOON, |data| {
            commands_log(data)
                .iter()
                .any(|l| l["state"] == "closed" && l["commandId"] == d.command_id.as_str())
                .then(|| Ended::read(data, &d.execution))
        })
        .await
    }

    /// The reason of the `TASK_REJECTED` of a command.
    pub async fn refused(&mut self, d: &Dispatch) -> String {
        self.until("TASK_REJECTED", SOON, |data| {
            daemon_events(data, &d.execution)
                .into_iter()
                .find_map(|e| match e.payload {
                    Some(Payload::TaskRejected(p)) if p.command_id == d.command_id => {
                        Some(p.reason)
                    }
                    _ => None,
                })
        })
        .await
    }

    pub async fn started(&mut self, d: &Dispatch) -> pb::WorkerStartedPayload {
        self.until("WORKER_STARTED", SOON, |data| started(data, &d.execution))
            .await
    }

    /// Waits for an event of this type in the stream of the worker of `d`.
    pub async fn worker_sent(&mut self, d: &Dispatch, of: Kind) -> pb::WorkerStartedPayload {
        let worker = self.started(d).await;
        self.while_it_runs(d, "an event of the worker", |data| {
            (count(&worker_events(data, &worker.worker_id), of) > 0).then_some(())
        })
        .await;
        worker
    }

    /// As `until`, but fails at once when the execution has ended and `ready` still gives nothing.
    pub async fn while_it_runs<T>(
        &mut self,
        d: &Dispatch,
        what: &str,
        mut ready: impl FnMut(&Path) -> Option<T>,
    ) -> T {
        let found = self
            .until(what, SOON, |data| {
                // The end first: what a worker sent is stored before its exit.
                let ended = Ended::read(data, &d.execution);
                let over = ended.exited.is_some() || ended.failed.is_some();
                ready(data).map(Ok).or_else(|| over.then_some(Err(ended)))
            })
            .await;
        found.unwrap_or_else(|ended| {
            let log = self.run.as_ref().map(|r| log_tail(r.log_path()));
            panic!(
                "the worker ended while waiting for {what}: exit {:?}, daemon {:?}, worker {:?}\n{}\n{}",
                ended.exited.as_ref().map(|(_, e)| e.exit_code),
                ended.failure(),
                ended.worker.iter().map(kind).collect::<Vec<_>>(),
                log.unwrap_or_default(),
                self.more.as_ref().map(|f| f()).unwrap_or_default()
            )
        })
    }

    /// A command that is refused: once it is answered, the daemon has read all before it.
    pub async fn marker(&mut self) {
        let mut late = self.command(String::new());
        late.deadline_in = -60;
        self.dispatch(&late);
        assert_eq!(self.refused(&late).await, "deadline_exceeded");
    }

    pub async fn file_appears(&mut self, path: PathBuf) -> String {
        self.until("a file of the worker", SOON, |_| {
            std::fs::read_to_string(&path).ok()
        })
        .await
    }
}

/// A report that the agent wrote to `out/` and the daemon took as evidence.
pub fn report(data: &Path, execution: &str, key: &str) -> Option<Value> {
    regular_files(&data.join("artifacts").join(execution))
        .into_iter()
        .filter_map(|(_, bytes)| serde_json::from_slice::<Value>(&bytes).ok())
        .find(|v| v.get(key).is_some())
}

/// Waits until none of these processes lives.
pub async fn all_dead(pids: &[u32]) {
    let deadline = Instant::now() + SOON;
    while pids.iter().any(|pid| alive(*pid)) {
        assert!(
            Instant::now() < deadline,
            "a process is still alive: {pids:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ---- one execution, shared by the tests of part C and part D ----

impl Node {
    /// One action of the fake agent, with its report. A report that says "not tried", or none, is
    /// never a refusal. The caller checks where the worker ran.
    pub async fn tried(
        &mut self,
        action: &[Value],
        change: impl FnOnce(&mut Dispatch),
    ) -> (Value, Dispatch, Ended) {
        let mut mode = vec![json!("try")];
        mode.extend_from_slice(action);
        let mut command = self.command(agent(Value::from(mode)));
        change(&mut command);
        self.dispatch(&command);
        let ended = self.closed(&command).await;
        fact(format_args!(
            "execution: isolation {:?}, worker exit {:?}, failure {:?}",
            ended.started.as_ref().map(|w| w.isolation.as_str()),
            ended.exited.as_ref().and_then(|(_, e)| e.exit_code),
            ended.failure()
        ));
        let found = report(&self.data(), &command.execution, "try");
        let Some(found) = found.filter(|r| r["tried"] == true) else {
            panic!(
                "not tried: {action:?}: {:?}, {:?}",
                report(&self.data(), &command.execution, "try"),
                ended.failure()
            );
        };
        if found["calls"].is_array() {
            // Long: `refused_with` prints name and number.
            fact(format_args!(
                "{} calls made",
                found["calls"].as_array().map_or(0, Vec::len)
            ));
        } else {
            fact(format_args!("{action:?} -> {found}"));
        }
        (found, command, ended)
    }
}

pub fn refused_with(report: &Value, names: &[String], refusal: i64, run: &str) {
    let calls = report["calls"].as_array().expect("calls");
    assert_eq!(calls.len(), names.len(), "{run}");
    let got: Vec<String> = calls
        .iter()
        .map(|c| format!("{}={}", c["name"].as_str().unwrap_or("?"), c["errno"]))
        .collect();
    fact(format_args!("{run}: {}", got.join(" ")));
    for (call, name) in calls.iter().zip(names) {
        assert_eq!(call["name"], name.as_str(), "{run}");
        let want = match name.as_str() {
            "clone3" | "unused" => ENOSYS,
            name if name.starts_with("above-highest") => ENOSYS,
            _ => refusal,
        };
        assert_eq!(call["errno"], want, "{run}: {name}");
    }
}

/// Every entry of the filter, in the words of the fake agent.
#[cfg(target_os = "linux")]
pub fn filtered() -> Vec<String> {
    let above = wb_domain::seccomp::HIGHEST_CALL + 1;
    let filter = wb_domain::seccomp::filter(1).expect("the filter");
    filter
        .entries
        .iter()
        .map(|name| match *name {
            "above-highest" => format!("above-highest:{above}"),
            name => name.to_owned(),
        })
        .collect()
}

#[cfg(not(target_os = "linux"))]
pub fn filtered() -> Vec<String> {
    unreachable!("Linux only")
}

/// Arms both stops again for the next execution: a released stop stays released while its files are
/// there. `closed` is written, and the stop `delete` released, before an attempt has seen its
/// release. So the files go only once no folder of an attempt is left, each attempt then being past
/// its stops. Else an earlier one waits on and keeps its slot, and `max_workers` of them make the
/// next command `Capacity`.
pub async fn rearm(node: &mut Node, stops: &Stops) {
    node.until("the folders of the earlier attempts to go", SOON, |data| {
        let left = std::fs::read_dir(data.join("work")).map_or(0, Iterator::count);
        (left == 0).then_some(())
    })
    .await;
    for name in STOPS {
        let _ = std::fs::remove_file(stops.0.join(name));
        let _ = std::fs::remove_file(stops.0.join(format!("{name}.go")));
    }
}

/// Lets the daemon go on at every stop until the attempt is closed, after `look`. Gives the stops
/// that it waited at.
pub async fn through_stops(
    node: &mut Node,
    command: &Dispatch,
    stops: &Stops,
    look: impl Fn(&str),
) -> (Vec<&'static str>, Ended) {
    let end = Instant::now() + SOON;
    let mut seen = Vec::new();
    loop {
        for name in STOPS {
            if stops.waits(name) {
                look(name);
                seen.push(name);
                stops.release(name);
            }
        }
        let closed = commands_log(&node.data())
            .iter()
            .any(|l| l["state"] == "closed" && l["commandId"] == command.command_id.as_str());
        // `closed` comes before the workspace is deleted, so the stop `delete`, which every
        // attempt has, may still be ahead: without its release the daemon waits for ever.
        if closed && seen.contains(&"delete") {
            let ended = Ended::read(&node.data(), &command.execution);
            fact(format_args!(
                "stops passed {seen:?}, failure {:?}",
                ended.failure()
            ));
            return (seen, ended);
        }
        assert!(
            Instant::now() < end,
            "closed: {closed}; stops passed: {seen:?}\n{}\n{}",
            node.run
                .as_ref()
                .map(|r| log_tail(r.log_path()))
                .unwrap_or_default(),
            node.more.as_ref().map(|f| f()).unwrap_or_default()
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[cfg(target_os = "linux")]
pub fn abstract_listener(name: &str) -> UnixListener {
    use std::os::linux::net::SocketAddrExt as _;
    let address = std::os::unix::net::SocketAddr::from_abstract_name(name).expect("a name");
    UnixListener::bind_addr(&address).expect("an abstract socket")
}

#[cfg(not(target_os = "linux"))]
pub fn abstract_listener(_: &str) -> UnixListener {
    unreachable!("Linux only")
}

/// `host`, `port` and `denials` of each `policy.denied` of one execution, oldest first.
pub fn denied_events(node: &Node, command: &Dispatch) -> Vec<(String, u32, u32)> {
    let denied: Vec<_> = daemon_events(&node.data(), &command.execution)
        .into_iter()
        .filter_map(|e| match e.payload {
            Some(Payload::ExecutionProgress(p)) if p.kind == "policy.denied" => Some((
                p.host.unwrap_or_default(),
                p.port.unwrap_or_default(),
                p.denials.unwrap_or_default(),
            )),
            _ => None,
        })
        .collect();
    fact(format_args!(
        "policy.denied (host, port, denials): {denied:?}"
    ));
    denied
}

pub fn text(path: &Path) -> &str {
    path.to_str().expect("UTF-8")
}

pub fn put(path: &Path, content: &str) -> PathBuf {
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("mkdir");
    std::fs::write(path, content).expect("write");
    path.to_path_buf()
}

/// What was really seen, in the log of the job also for a test that passes: a direct write to
/// stderr is not captured by the test harness. No key or token is ever in one.
pub fn fact(line: std::fmt::Arguments) {
    let mut line = line.to_string();
    if let Some((end, _)) = line.char_indices().nth(4000) {
        line.truncate(end);
        line.push_str(" ...");
    }
    let test = std::thread::current();
    let name = test.name().unwrap_or_default();
    let name = name.split('_').next().unwrap_or_default();
    let _ = writeln!(std::io::stderr(), "fact {name}: {line}");
}

pub async fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + SOON;
    while !ready() {
        assert!(Instant::now() < end, "not within {SOON:?}: {what}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

pub const NO_CAPABILITY: &str = "0000000000000000";

pub const EACCES: i64 = 13;

pub const EROFS: i64 = 30;

pub const ENETUNREACH: i64 = 101;

pub const ENOSYS: i64 = 38;

pub const ENOENT: i64 = 2;

pub const EPERM: i64 = 1;

// ---- 12A-10, one body for the three kinds of node ----

/// What the agent of 12A-10 writes to `marker` in `out/`, `home/` and `tmp/`.
const LEFT: &str = "wb-12a10-left-behind";

impl Node {
    /// The prompt of an agent that leaves a marker in `out/`, `home/` and `tmp/` and then stays.
    /// The recording is copied into the repository: every profile lets the agent read it there.
    pub fn leaving(&self) -> String {
        std::fs::copy(recording(), self.repo.join("recording.jsonl")).expect("the recording");
        agent(json!(["hang", "recording.jsonl", 1, LEFT]))
    }

    /// 12A-10: with the attempt of `command` running, a clean stop; within the 60 s of
    /// `STOP_LIMIT` none of the three folders exists. Returns the worker for the check of the
    /// profile it ran in.
    pub async fn stopped_cleanly_deletes(
        &mut self,
        command: &Dispatch,
    ) -> pb::WorkerStartedPayload {
        self.dispatch(command);
        let worker = self.worker_sent(command, Kind::AgentStarted).await;
        let attempt = self.workspace(command);
        let folders = ["out", "home", "tmp"].map(|name| attempt.join(name));
        // Control: they are there, with what the agent wrote, and the attempt still runs. The
        // start of the agent is reported before the agent writes, so wait for what it writes.
        let limit = Duration::from_secs(60);
        let waited = Instant::now();
        while !folders.iter().all(|folder| {
            std::fs::read_to_string(folder.join("marker")).is_ok_and(|found| found == LEFT)
        }) {
            assert!(
                waited.elapsed() < limit,
                "after {limit:?} no marker in {folders:?}\n{}",
                log_tail(self.run.as_ref().expect("a daemon").log_path())
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let ended = Ended::read(&self.data(), &command.execution);
        assert!(ended.exited.is_none() && ended.failed.is_none(), "ended");

        let signal = Instant::now();
        self.run.as_ref().expect("a daemon").terminate();
        while folders.iter().any(|folder| folder.exists()) {
            assert!(
                signal.elapsed() < limit,
                "after {limit:?} still there: {:?}\n{}",
                folders.iter().filter(|f| f.exists()).collect::<Vec<_>>(),
                log_tail(self.run.as_ref().expect("a daemon").log_path())
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        fact(format_args!(
            "12A-10: the folders were gone {:?} after the signal",
            signal.elapsed()
        ));
        assert_eq!(self.gone().await.code(), Some(0), "a clean stop");
        worker
    }
}
