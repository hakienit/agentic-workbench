//! WB-010 part B, the daemon supervises workers (task B-05): 10B-01 and 10B-03 to 10B-18, against
//! the real `wb-daemon run` of a `failpoints` build, driven by the test feed of contract 10.1.
//! 10B-02 is in `ci11_features.rs`.
//!
//! Two workers. The real `wb-worker` with `wb-fake-agent` (both next to the daemon), and the
//! misbehaving one of 10.9 (`examples/fake_worker.rs`). The control plane is the fake one of
//! `n_common`, which needs no database; only 10B-16 and 10B-18 use the real server.
//!
//! ```text
//! cargo build -p wb-server -p wb-daemon --features failpoints --target-dir target/wb-acceptance
//! cargo build -p wb-worker -p wb-fake-agent --target-dir target/wb-acceptance
//! eval "$(scripts/pg-test-cluster.sh env)"
//! cargo build -p wb-acceptance --example fake_worker
//! cargo test -p wb-acceptance --test d_supervisor
//! ```

mod a_common;
mod b_common;
mod n_common;
mod support;

use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use b_common::{API, send, status, texts};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use n_common::*;
use rcgen::{ExtendedKeyUsagePurpose, SanType};
use serde_json::{Value, json};
use support::daemon::{Daemon, Running, bin};
use support::feed::*;
use support::node_client::{Leaf, TestCa};
use support::server::workspace_root;
use uuid::Uuid;
use wb_domain::event::StreamKind;
use wb_domain::policy::RepoAgentConfig;
use wb_proto::Message as _;
use wb_proto::convert::event_from_proto;
use wb_proto::pb;
use wb_proto::pb::EventType as Kind;
use wb_proto::pb::platform_event::Payload;
use wb_proto::pb::worker_ipc::Frame;

/// Longest wait for the daemon; a slow hosted runner is inside it.
const SOON: Duration = Duration::from_secs(90);

// ---- the programs ----

/// The misbehaving worker. `cargo test --workspace` builds it; `--test` alone does not.
fn fake_worker() -> PathBuf {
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

/// `wb-worker` or `wb-fake-agent` next to the daemon.
fn beside_the_daemon(name: &str) -> PathBuf {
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
fn agent(mode: Value) -> String {
    format!("wb-fake-agent: {mode}\nCount the lines of a.txt.")
}

fn recording() -> PathBuf {
    let path = "crates/wb-worker/tests/recordings/claude-code/2.1.346/success.jsonl";
    workspace_root().join(path)
}

/// The agent prints its first message and stays: the worker runs until it is stopped.
fn hang() -> String {
    agent(json!(["hang", recording(), 1]))
}

/// The agent ends with a success.
fn dump() -> String {
    agent(json!(["dump"]))
}

/// A prompt for the misbehaving worker.
fn script(steps: &[Value]) -> String {
    format!("wb-fake-worker: {}", Value::from(steps.to_vec()))
}

fn started_event() -> Value {
    json!(["event", "execution.started", {}])
}

// ---- what the daemon wrote ----

fn kind(event: &pb::PlatformEvent) -> Kind {
    Kind::try_from(event.event_type).expect("a known event type")
}

/// The events of the daemon's streams that name the execution, oldest first.
fn daemon_events(data: &Path, execution: &str) -> Vec<pb::PlatformEvent> {
    streams(data)
        .into_iter()
        .filter(|s| s.meta.is_none())
        .flat_map(|s| s.events)
        .filter(|e| e.execution_id.as_deref() == Some(execution))
        .collect()
}

fn worker_events(data: &Path, worker: &str) -> Vec<pb::PlatformEvent> {
    streams(data)
        .into_iter()
        .filter(|s| s.meta.as_ref().is_some_and(|m| m["workerId"] == worker))
        .flat_map(|s| s.events)
        .collect()
}

fn started(data: &Path, execution: &str) -> Option<pb::WorkerStartedPayload> {
    daemon_events(data, execution)
        .into_iter()
        .find_map(|e| match e.payload {
            Some(Payload::WorkerStarted(p)) => Some(p),
            _ => None,
        })
}

fn count(events: &[pb::PlatformEvent], of: Kind) -> usize {
    events.iter().filter(|e| kind(e) == of).count()
}

fn lines_of(data: &Path, state: &str) -> usize {
    commands_log(data)
        .iter()
        .filter(|l| l["state"] == state)
        .count()
}

fn contiguous(events: &[pb::PlatformEvent]) {
    for (i, event) in events.iter().enumerate() {
        assert_eq!(event.sequence, i as u64 + 1, "a gap in the worker stream");
    }
}

/// One attempt after its line `closed`.
struct Ended {
    /// `None`: no worker was started.
    started: Option<pb::WorkerStartedPayload>,
    /// `WORKER_EXITED` with its event id.
    exited: Option<(String, pb::WorkerExitedPayload)>,
    /// The daemon's `EXECUTION_FAILED` with its causation id.
    failed: Option<(Option<String>, pb::ExecutionFailedPayload)>,
    daemon: Vec<pb::PlatformEvent>,
    worker: Vec<pb::PlatformEvent>,
}

impl Ended {
    fn read(data: &Path, execution: &str) -> Ended {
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

    fn exit(&self) -> &pb::WorkerExitedPayload {
        &self.exited.as_ref().expect("WORKER_EXITED").1
    }

    /// Code, reason and `workerSpawned` of the daemon's `EXECUTION_FAILED`.
    fn failure(&self) -> Option<(&str, &str, bool)> {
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
struct Node {
    run: Option<Running>,
    _sweep: Sweep,
    d: Daemon,
    plane: Option<FakePlane>,
    id: String,
    /// The daemon starts with this file open, see `Daemon::run_holding`.
    held: Option<PathBuf>,
}

impl Node {
    /// Against the fake control plane. `head` is the top of `daemon.toml`.
    async fn new(head: &str) -> Node {
        let ca = Arc::new(TestCa::new());
        let listener = ca.sign(Leaf {
            sans: vec![SanType::IpAddress([127, 0, 0, 1].into())],
            usages: vec![ExtendedKeyUsagePurpose::ServerAuth],
            expired: false,
        });
        let chain = format!("{}{}", listener.cert_pem, ca.pem);
        let id = Uuid::now_v7().to_string();
        let plane = FakePlane::start(chain, listener.key_pem, ca.clone(), &id).await;
        let d = lone_daemon();
        let token = forged_token(&plane.url, &fingerprint(&ca.pem), 9);
        let out = d.enroll(&token).await;
        assert_eq!(out.status.code(), Some(0), "enroll: {}", text_of(&out));
        Node::over(d, id, Some(plane), head)
    }

    fn over(d: Daemon, id: String, plane: Option<FakePlane>, head: &str) -> Node {
        let agent = beside_the_daemon("wb-fake-agent");
        beside_the_daemon("wb-worker");
        let config = format!(
            "{head}[adapters.claude-code]\nbinary = \"{}\"\n",
            agent.display()
        );
        private_file(&d.data_dir.join("daemon.toml"), config.as_bytes());
        private_file(&d.root.join("feed"), b"");
        std::fs::create_dir_all(d.root.join("repo")).expect("mkdir");
        std::fs::write(d.root.join("repo/a.txt"), "one\ntwo\n").expect("a.txt");
        Node {
            run: None,
            _sweep: Sweep(d.data_dir.clone()),
            d,
            plane,
            id,
            held: None,
        }
    }

    fn data(&self) -> PathBuf {
        self.d.data_dir.clone()
    }

    fn root(&self) -> PathBuf {
        self.d.root.clone()
    }

    fn repo(&self) -> PathBuf {
        self.d.root.join("repo")
    }

    fn workspace(&self, d: &Dispatch) -> PathBuf {
        let name = format!("{}-{}", d.execution, d.fence);
        self.d.data_dir.join("work").join(name)
    }

    fn command(&self, prompt: String) -> Dispatch {
        Dispatch::new(&self.repo(), prompt)
    }

    fn dispatch(&self, d: &Dispatch) {
        append(&self.d.root.join("feed"), &d.command(&self.id));
    }

    /// `run` with the feed and `vars`.
    fn run_with(&mut self, vars: &[(&str, &str)]) {
        let feed = self.d.root.join("feed");
        let mut all = vec![
            ("PATH", "/usr/bin:/bin"),
            ("WB_TEST_FEED", feed.to_str().expect("UTF-8")),
        ];
        all.extend_from_slice(vars);
        self.run = Some(self.d.run_holding(&all, self.held.as_deref()));
    }

    /// The real worker, without isolation.
    fn start(&mut self, vars: &[(&str, &str)]) {
        let mut all = vec![("WB_TEST_SKIP_ISOLATION", "1")];
        all.extend_from_slice(vars);
        self.run_with(&all);
    }

    /// The misbehaving worker, without isolation.
    fn start_fake(&mut self, vars: &[(&str, &str)]) {
        let worker = fake_worker();
        let mut all = vec![("WB_TEST_WORKER_BIN", worker.to_str().expect("UTF-8"))];
        all.extend_from_slice(vars);
        self.start(&all);
    }

    async fn kill(&mut self) {
        self.run.take().expect("a daemon").kill().await;
    }

    /// Waits until `found` gives a value. Fails at once if the daemon ended.
    async fn until<T>(
        &mut self,
        what: &str,
        limit: Duration,
        mut found: impl FnMut(&Path) -> Option<T>,
    ) -> T {
        let data = self.data();
        let deadline = Instant::now() + limit;
        loop {
            if let Some(value) = found(&data) {
                return value;
            }
            let run = self.run.as_mut().expect("a daemon");
            let log = run.log_path().display().to_string();
            if let Some(end) = run.exited() {
                panic!("the daemon ended ({end}) while waiting for {what}; its log: {log}");
            }
            assert!(
                Instant::now() < deadline,
                "not within {limit:?}: {what}; the log of the daemon: {log}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The exit of a daemon that is expected to end.
    async fn gone(&mut self) -> std::process::ExitStatus {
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
    async fn closed(&mut self, d: &Dispatch) -> Ended {
        self.until("the line `closed`", SOON, |data| {
            commands_log(data)
                .iter()
                .any(|l| l["state"] == "closed" && l["commandId"] == d.command_id.as_str())
                .then(|| Ended::read(data, &d.execution))
        })
        .await
    }

    /// The reason of the `TASK_REJECTED` of a command.
    async fn refused(&mut self, d: &Dispatch) -> String {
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

    async fn started(&mut self, d: &Dispatch) -> pb::WorkerStartedPayload {
        self.until("WORKER_STARTED", SOON, |data| started(data, &d.execution))
            .await
    }

    /// Waits for an event of this type in the stream of the worker of `d`.
    async fn worker_sent(&mut self, d: &Dispatch, of: Kind) -> pb::WorkerStartedPayload {
        let worker = self.started(d).await;
        self.until("an event of the worker", SOON, |data| {
            (count(&worker_events(data, &worker.worker_id), of) > 0).then_some(())
        })
        .await;
        worker
    }

    /// A command that is refused: once it is answered, the daemon has read all before it.
    async fn marker(&mut self) {
        let mut late = self.command(String::new());
        late.deadline_in = -60;
        self.dispatch(&late);
        assert_eq!(self.refused(&late).await, "deadline_exceeded");
    }

    async fn file_appears(&mut self, path: PathBuf) -> String {
        self.until("a file of the worker", SOON, |_| {
            std::fs::read_to_string(&path).ok()
        })
        .await
    }
}

/// Waits until none of these processes lives.
async fn all_dead(pids: &[u32]) {
    let deadline = Instant::now() + SOON;
    while pids.iter().any(|pid| alive(*pid)) {
        assert!(
            Instant::now() < deadline,
            "a process is still alive: {pids:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ---- the test program of this file ----

/// No criterion: the misbehaving worker sends what the daemon reads, so that a red criterion is
/// not a fault of this program.
#[test]
fn the_fake_worker_speaks_the_ipc() {
    let spawn = |arg: &str| {
        Command::new(fake_worker())
            .arg(arg)
            .env_clear()
            .env("WB_ADAPTER_CLAUDE_CODE_BINARY", "/bin/false")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the fake worker")
    };
    let out = spawn("--capabilities").wait_with_output().expect("an end");
    let report: Value = serde_json::from_slice(&out.stdout).expect("JSON");
    let health: wb_domain::adapter::AdapterHealth =
        serde_json::from_value(report["adapters"][0].clone()).expect("an AdapterHealth");
    assert_eq!(health.framework_id.as_str(), "claude-code");

    let out = std::env::temp_dir().join(format!("wb-fake-{}", id()));
    std::fs::create_dir_all(out.join("out")).expect("mkdir");
    let steps = [
        started_event(),
        json!(["event", "agent.tool_call", {}]),
        json!(["event", "execution.progress", {}]),
        json!(["success"]),
        json!(["event", "execution.failed", {}]),
        json!(["event", "task.accepted", {}]),
        json!(["exit", 7]),
    ];
    let start = pb::IpcStart {
        ipc_version: 1,
        worker_id: id(),
        stream_id: id(),
        node_id: id(),
        correlation_id: id(),
        organization_id: id(),
        workspace_id: id(),
        project_id: id(),
        input: Some(pb::AgentExecutionInput {
            execution_id: id(),
            task_id: id(),
            fence: 1,
            prompt: script(&steps),
            workspace_path: out.display().to_string(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut child = spawn("run");
    let body = pb::WorkerIpc {
        frame: Some(Frame::Start(start)),
    }
    .encode_to_vec();
    let mut stdin = child.stdin.take().expect("stdin");
    stdin
        .write_all(&u32::try_from(body.len()).unwrap().to_be_bytes())
        .and_then(|()| stdin.write_all(&body))
        .expect("Start");
    let mut bytes = Vec::new();
    child
        .stdout
        .take()
        .expect("stdout")
        .read_to_end(&mut bytes)
        .expect("frames");
    assert_eq!(child.wait().expect("an end").code(), Some(7));
    drop(stdin);
    let _ = std::fs::remove_dir_all(&out);

    let mut at = 0;
    let mut events = Vec::new();
    while at < bytes.len() {
        let len = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let frame = pb::WorkerIpc::decode(&bytes[at + 4..at + 4 + len]).expect("a frame");
        at += 4 + len;
        match frame.frame.expect("content") {
            Frame::Hello(hello) => assert_eq!(hello.ipc_version, 1),
            Frame::Event(event) => events.push(event),
            _ => panic!("no frame of a worker"),
        }
    }
    let last = events.pop().expect("the daemon event");
    assert!(event_from_proto(last, StreamKind::Worker).is_err());
    assert_eq!(events.len(), 7);
    for (i, event) in events.into_iter().enumerate() {
        assert_eq!(event.sequence, i as u64 + 1);
        event_from_proto(event, StreamKind::Worker).expect("a worker event");
    }
}

// ---- the criteria ----

#[tokio::test]
async fn t10b01_without_a_usable_profile_the_execution_is_refused_and_nothing_starts() {
    let mut node = Node::new("").await;
    node.run_with(&[]);
    let d = node.command(dump());
    node.dispatch(&d);
    assert_eq!(node.refused(&d).await, "isolation_unavailable");
    node.marker().await;
    let data = node.data();
    assert_eq!(lines_of(&data, "spawned"), 0);
    assert!(streams(&data).iter().all(|s| s.meta.is_none()));
    let events = daemon_events(&data, &d.execution);
    assert_eq!(events.len(), 1, "TASK_REJECTED and nothing else");
    assert!(tree(&data.join("work")).is_empty());
    assert!(tree(&data.join("workers")).is_empty());

    // Control: the same command with the skip on runs.
    let mut other = Node::new("").await;
    other.start(&[]);
    other.dispatch(&d);
    let worker = other.started(&d).await;
    assert_eq!(worker.isolation, "none");
}

#[tokio::test]
async fn t10b03_one_accepted_execution_starts_exactly_one_worker_by_absolute_path() {
    let mut node = Node::new("max_workers = 4\n").await;
    node.start(&[]);
    let d = node.command(hang());
    node.dispatch(&d);
    let worker = node.worker_sent(&d, Kind::AgentStarted).await;
    node.marker().await;
    let data = node.data();
    let order: Vec<Kind> = daemon_events(&data, &d.execution)
        .iter()
        .map(kind)
        .collect();
    assert_eq!(order, [Kind::TaskAccepted, Kind::WorkerStarted]);
    assert_eq!(lines_of(&data, "spawned"), 1);
    let workers = streams(&data).into_iter().filter(|s| s.meta.is_some());
    assert_eq!(workers.count(), 1);
    let argv = if cfg!(target_os = "linux") {
        let raw = std::fs::read(format!("/proc/{}/cmdline", worker.pid)).expect("cmdline");
        String::from_utf8_lossy(&raw)
            .trim_end_matches('\0')
            .replace('\0', " ")
    } else {
        let out = Command::new("/bin/ps")
            .args(["-ww", "-o", "command=", "-p", &worker.pid.to_string()])
            .output()
            .expect("ps");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    assert_eq!(
        argv,
        format!("{} run", beside_the_daemon("wb-worker").display())
    );

    // The worker inherits no descriptor: none of the daemon, and none that the daemon was started
    // with. Descriptor 9 is such a one, here on purpose.
    let mut node = Node::new("").await;
    let held = node.root().join("held");
    private_file(&held, b"");
    let held = held.canonicalize().expect("the held file");
    node.held = Some(held.clone());
    node.start_fake(&[]);
    let d = node.command(script(&[
        started_event(),
        json!(["fds"]),
        json!(["file", "ready", ""]),
        json!(["sleep"]),
    ]));
    node.dispatch(&d);
    let out = node.workspace(&d).join("out");
    node.file_appears(out.join("ready")).await;
    let daemon = node.run.as_ref().and_then(Running::pid).expect("a daemon");
    let of_daemon = descriptors(daemon);
    let path = held.to_str().expect("UTF-8");
    assert!(
        of_daemon
            .lines()
            .any(|l| l.ends_with(path) && (l.starts_with("9 ") || l.contains(" 9r "))),
        "the daemon did not get descriptor 9:\n{of_daemon}"
    );
    let worker = node.started(&d).await;
    let fds = std::fs::read_to_string(out.join("fds")).expect("out/fds");
    assert_eq!(
        fds,
        "",
        "descriptors above 2 of the worker:\n{}",
        descriptors(worker.pid)
    );
}

/// The descriptors of a process above 2, and what they are.
fn descriptors(pid: u32) -> String {
    if cfg!(target_os = "linux") {
        let all = std::fs::read_dir(format!("/proc/{pid}/fd")).expect("/proc/<pid>/fd");
        all.filter_map(|e| {
            let e = e.ok()?;
            let n: u32 = e.file_name().to_str()?.parse().ok()?;
            let to = std::fs::read_link(e.path()).ok()?;
            (n > 2).then(|| format!("{n} {}\n", to.display()))
        })
        .collect()
    } else {
        let out = Command::new("/usr/sbin/lsof")
            .args(["-a", "-p", &pid.to_string(), "-d", "3-999"])
            .output()
            .expect("lsof");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

#[tokio::test]
async fn t10b04_the_same_execution_and_fence_never_start_a_second_worker() {
    let mut node = Node::new("max_workers = 4\n").await;
    node.start(&[]);
    let d = node.command(dump());
    node.dispatch(&d);
    node.closed(&d).await;
    let of = |data: &Path, execution: &str| {
        let events = daemon_events(data, execution);
        (
            count(&events, Kind::TaskAccepted),
            count(&events, Kind::WorkerStarted),
        )
    };
    // The same command again, and another command for the same execution and fence.
    node.dispatch(&d);
    let mut again = d.clone();
    again.command_id = id();
    node.dispatch(&again);
    node.marker().await;
    assert_eq!(of(&node.data(), &d.execution), (1, 1));
    assert_eq!(lines_of(&node.data(), "spawned"), 1);

    // After a restart the daemon reads the feed from the first byte again.
    node.kill().await;
    node.start(&[]);
    node.marker().await;
    assert_eq!(of(&node.data(), &d.execution), (1, 1));
    assert_eq!(lines_of(&node.data(), "spawned"), 1);

    // Control: another fence does start a worker.
    let mut next = d.clone();
    next.command_id = id();
    next.fence = 2;
    node.dispatch(&next);
    node.closed(&next).await;
    assert_eq!(lines_of(&node.data(), "spawned"), 2);

    // A restart while the worker of the execution runs.
    let running = node.command(hang());
    node.dispatch(&running);
    node.worker_sent(&running, Kind::AgentStarted).await;
    node.kill().await;
    node.start(&[]);
    node.closed(&running).await;
    node.marker().await;
    assert_eq!(of(&node.data(), &running.execution), (1, 1));
    assert_eq!(lines_of(&node.data(), "spawned"), 3);
}

#[tokio::test]
async fn t10b05_deadline_capacity_policy_hash_and_adapter_are_refused_with_their_codes() {
    let mut node = Node::new("max_workers = 2\n").await;
    node.start(&[]);
    let mut late = node.command(dump());
    late.deadline_in = -60;
    let mut changed = node.command(dump());
    changed.hash = Some(format!("sha256:{}", "0".repeat(64)));
    let mut unknown = node.command(dump());
    unknown.framework = "codex".to_owned();
    for (d, reason) in [
        (&late, "deadline_exceeded"),
        (&changed, "snapshot_invalid"),
        (&unknown, "adapter_unavailable"),
    ] {
        node.dispatch(d);
        assert_eq!(node.refused(d).await, reason);
    }
    // Two workers run: that is the limit of `daemon.toml`.
    for _ in 0..2 {
        let d = node.command(hang());
        node.dispatch(&d);
        node.worker_sent(&d, Kind::AgentStarted).await;
    }
    let third = node.command(dump());
    node.dispatch(&third);
    assert_eq!(node.refused(&third).await, "capacity");
    let data = node.data();
    assert_eq!(lines_of(&data, "spawned"), 2);
    for d in [&late, &changed, &unknown, &third] {
        let events = daemon_events(&data, &d.execution);
        assert_eq!(events.len(), 1, "TASK_REJECTED and nothing else");
    }
}

fn mkfifo(path: &Path) {
    let made = Command::new("mkfifo").arg(path).status().expect("mkfifo");
    assert!(made.success(), "mkfifo {}", path.display());
}

/// A file below `dir` with its folders.
fn write(dir: &Path, name: &str, content: &str) {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
    std::fs::write(path, content).expect("write");
}

/// A folder outside the repository and the data directory, with `secret.txt`, `dir/inner.txt`
/// and a FIFO. What opens the FIFO hangs, so a test that ends shows that nothing did.
fn outside(root: &Path, marker: &str) -> PathBuf {
    let out = root.join("outside");
    write(&out, "secret.txt", marker);
    write(&out, "dir/inner.txt", marker);
    mkfifo(&out.join("fifo"));
    out
}

#[tokio::test]
async fn t10b06_links_are_copied_as_links_and_nothing_outside_is_read() {
    let mut node = Node::new("").await;
    let marker = format!("outside-{}", id());
    let out = outside(&node.root(), &marker);
    let repo = node.repo();
    write(&repo, "sub/b.txt", "b\n");
    mkfifo(&repo.join("pipe"));
    let links = [
        ("to_file", out.join("secret.txt")),
        ("to_dir", out.join("dir")),
        ("to_fifo", out.join("fifo")),
        ("sub/relative", PathBuf::from("../a.txt")),
        ("sub/dangling", PathBuf::from("/nowhere/at/all")),
    ];
    for (name, target) in &links {
        symlink(target, repo.join(name)).expect("symlink");
    }
    node.start(&[]);
    let d = node.command(hang());
    node.dispatch(&d);
    node.worker_sent(&d, Kind::AgentStarted).await;
    let copy = node.workspace(&d).join("repo");
    for (name, target) in &links {
        let read = std::fs::read_link(copy.join(name)).expect("a link in the copy");
        assert_eq!(&read, target, "{name}");
    }
    assert!(
        std::fs::symlink_metadata(copy.join("pipe")).is_err(),
        "FIFO"
    );
    assert_eq!(
        std::fs::read_to_string(copy.join("sub/b.txt")).unwrap(),
        "b\n"
    );
    assert_eq!(
        std::fs::read_to_string(copy.join("a.txt")).unwrap(),
        "one\ntwo\n"
    );
    for (path, bytes) in regular_files(&node.data().join("work")) {
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains(&marker), "{}", path.display());
    }
}

/// The name as the file systems of both systems may match it (docs/p0/03 section 11.6).
fn is_agent_config(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut name = name.to_ascii_lowercase();
    if cfg!(target_os = "macos") {
        name = name.replace('ſ', "s");
    }
    [
        ".claude",
        ".mcp.json",
        "claude.md",
        "claude.local.md",
        "agents.md",
    ]
    .contains(&name.as_str())
}

#[tokio::test]
async fn t10b07_no_agent_config_file_stays_in_the_copy_of_the_repository() {
    let mut node = Node::new("max_workers = 2\n").await;
    let out = outside(&node.root(), "outside");
    let repo = node.repo();
    let mut files = vec![
        "CLAUDE.md",
        "CLAUDE.local.md",
        "AGENTS.md",
        ".mcp.json",
        ".claude/settings.json",
        "a/b/CLAUDE.md",
        "a/.claude/agents/x.md",
        "sub/.mcp.json",
        "c/claude.MD",
    ];
    // Another name on Linux, the same file for APFS.
    if cfg!(target_os = "macos") {
        files.push("f/AGENT\u{17f}.md");
    }
    for name in &files {
        write(&repo, name, "config");
    }
    let kept = ["README.md", "a/b/keep.txt", "CLAUDE.md.txt", "src/main.rs"];
    for name in kept {
        write(&repo, name, "kept");
    }
    for (name, target) in [
        ("d/CLAUDE.md", out.join("secret.txt")),
        ("e/.claude", out.join("dir")),
    ] {
        std::fs::create_dir_all(repo.join(name).parent().unwrap()).expect("mkdir");
        symlink(target, repo.join(name)).expect("symlink");
    }
    // Entries that move: each file once, a folder whole, and the two links.
    let moved = files.len() + 2;

    node.start(&[]);
    let mut ignore = node.command(hang());
    ignore.snapshot.filesystem.repo_agent_config = RepoAgentConfig::Ignore;
    node.dispatch(&ignore);
    node.worker_sent(&ignore, Kind::AgentStarted).await;
    let workspace = node.workspace(&ignore);
    let left: Vec<PathBuf> = tree(&workspace.join("repo"))
        .into_iter()
        .filter(|p| is_agent_config(p))
        .collect();
    assert!(left.is_empty(), "stayed under repo/: {left:?}");
    for name in kept {
        assert!(workspace.join("repo").join(name).is_file(), "{name}");
    }
    let aside: Vec<PathBuf> = std::fs::read_dir(workspace.join("repo-agent-config"))
        .expect("repo-agent-config/")
        .map(|e| e.expect("an entry").path())
        .collect();
    assert_eq!(aside.len(), moved, "{aside:?}");
    assert!(
        repo.join("CLAUDE.md").is_file(),
        "the source stays as it is"
    );

    // Control: with `allow` the files stay.
    let allow = node.command(hang());
    node.dispatch(&allow);
    node.worker_sent(&allow, Kind::AgentStarted).await;
    let copy = node.workspace(&allow).join("repo");
    assert!(copy.join("CLAUDE.md").is_file() && copy.join("a/b/CLAUDE.md").is_file());
}

#[tokio::test]
async fn t10b08_every_exit_of_a_worker_is_recorded_after_its_output() {
    let mut node = Node::new("max_workers = 64\n").await;
    node.start_fake(&[]);
    // Exit code, `None` for a signal, and whether the worker reported its end.
    let mut cases = Vec::new();
    for code in [0, 10, 11, 12, 20, 30, 31, 70]
        .map(Some)
        .into_iter()
        .chain([None])
    {
        for reported in [true, false] {
            let mut steps = vec![started_event()];
            if reported {
                steps.push(json!(["event", "execution.failed", {}]));
            }
            steps.push(code.map_or(json!(["abort"]), |c: i32| json!(["exit", c])));
            let d = node.command(script(&steps));
            node.dispatch(&d);
            cases.push((d, code, reported));
        }
    }
    for (d, code, reported) in &cases {
        let case = format!("exit {code:?}, reported {reported}");
        eprintln!("10B-08 {case}");
        let ended = node.closed(d).await;
        contiguous(&ended.worker);
        let sent = if *reported { 2 } else { 1 };
        assert_eq!(ended.worker.len(), sent, "{case}");
        let exit = ended.exit();
        assert_eq!(exit.final_worker_seq, sent as u64, "{case}");
        assert_eq!(exit.worker_id, ended.started.as_ref().unwrap().worker_id);
        assert_eq!(exit.exit_code, *code, "{case}");
        assert_eq!(exit.signal.is_some(), code.is_none(), "{case}");
        assert_eq!(count(&ended.daemon, Kind::WorkerExited), 1, "{case}");
        let want = (!reported).then_some(match code {
            Some(0) => ("worker.crashed", "exit_without_result", true),
            Some(30) => ("sandbox.setup_failed", "self_check", false),
            Some(31) => ("worker.crashed", "exit", false),
            Some(_) => ("worker.crashed", "exit", true),
            None => ("worker.crashed", "signal", true),
        });
        assert_eq!(ended.failure(), want, "{case}");
        if let Some((causation, failed)) = &ended.failed {
            assert_eq!(causation.as_ref(), Some(&ended.exited.as_ref().unwrap().0));
            assert_eq!(failed.final_worker_seq, Some(1), "{case}");
        }
    }

    // Much output and an exit at once: nothing of the pipe is lost.
    let d = node.command(script(&[
        started_event(),
        json!(["flood", 500]),
        json!(["exit", 0]),
    ]));
    node.dispatch(&d);
    let ended = node.closed(&d).await;
    contiguous(&ended.worker);
    assert_eq!(
        (ended.worker.len(), ended.exit().final_worker_seq),
        (501, 501)
    );

    // A success without one of its two files.
    for (present, reason) in [
        ("transcript.ndjson", "result_missing"),
        ("result.json", "transcript_missing"),
    ] {
        let d = node.command(script(&[
            started_event(),
            json!(["file", present, "{}\n"]),
            json!(["evidence", present]),
            json!(["event", "execution.completed", {}]),
            json!(["exit", 0]),
        ]));
        node.dispatch(&d);
        let ended = node.closed(&d).await;
        assert_eq!(ended.failure(), Some(("evidence.missing", reason, true)));
        assert_eq!(
            count(&ended.worker, Kind::ExecutionCompleted),
            0,
            "{reason}"
        );
        assert_eq!(ended.exit().final_worker_seq, 2, "{reason}");
    }

    // The agent deletes `out/`.
    let mut node = Node::new("").await;
    node.start(&[]);
    let d = node.command(agent(json!(["replace", "."])));
    node.dispatch(&d);
    let ended = node.closed(&d).await;
    let (code, _, spawned) = ended.failure().expect("a failure");
    assert_eq!((code, spawned), ("evidence.missing", true));
    assert_eq!(count(&ended.worker, Kind::ExecutionCompleted), 0);
}

#[tokio::test]
async fn t10b09_a_frame_that_breaks_the_protocol_gets_the_worker_killed() {
    let mut node = Node::new("max_workers = 16\n").await;
    node.start_fake(&[]);
    let bad = |changes: Value| json!(["event", "execution.progress", changes]);
    let mut cases = Vec::new();
    for (name, step) in [
        ("number", bad(json!({"sequence": 5}))),
        ("fence", bad(json!({"fence": 9}))),
        ("organization", bad(json!({"organizationId": "other"}))),
        ("workspace", bad(json!({"workspaceId": "other"}))),
        ("project", bad(json!({"projectId": "other"}))),
        ("node", bad(json!({"nodeId": "other"}))),
        ("correlation id", bad(json!({"correlationId": "other"}))),
        ("event type", json!(["event", "task.accepted", {}])),
        // Above 64 KiB + 16; the daemon must not wait for the bytes.
        ("oversized frame", json!(["length", 70_000])),
    ] {
        let d = node.command(script(&[started_event(), step, json!(["sleep"])]));
        node.dispatch(&d);
        cases.push((name, d));
    }
    for (name, d) in &cases {
        eprintln!("10B-09 {name}");
        let ended = node.closed(d).await;
        let want = Some(("worker.crashed", "protocol", true));
        assert_eq!(ended.failure(), want, "{name}");
        assert!(ended.exit().signal.is_some(), "{name}: not killed");
        assert_eq!(ended.worker.len(), 1, "{name}: the bad event is stored");
        assert_eq!(ended.daemon.len(), 4, "{name}");
        all_dead(&[ended.started.as_ref().unwrap().pid]).await;
    }

    // Below 64 KiB as sent, above it once every key is replaced by the longer mark.
    let release = node.root().join("release");
    let other = node.command(script(&[
        started_event(),
        json!(["file", "ready", ""]),
        json!(["wait", release]),
        json!(["success"]),
    ]));
    node.dispatch(&other);
    node.file_appears(node.workspace(&other).join("out/ready"))
        .await;
    let keys = "sk-ant-aaaaaaaa ".repeat(64_500 / 16);
    let d = node.command(script(&[
        started_event(),
        json!(["event", "agent.tool_call", {"arguments": keys}]),
        json!(["sleep"]),
    ]));
    node.dispatch(&d);
    let ended = node.closed(&d).await;
    let want = Some(("worker.crashed", "protocol", true));
    assert_eq!(ended.failure(), want, "grown by redaction");
    assert!(ended.exit().signal.is_some(), "not killed");
    assert_eq!(ended.worker.len(), 1, "the grown event is stored");
    all_dead(&[ended.started.as_ref().unwrap().pid]).await;
    // The daemon goes on: the execution that was running ends normally.
    write(&node.root(), "release", "");
    let ended = node.closed(&other).await;
    assert_eq!(ended.failure(), None, "the other execution");
    assert_eq!(count(&ended.worker, Kind::ExecutionCompleted), 1);
}

fn hex(value: &str) -> String {
    value.bytes().map(|b| format!("{b:02x}")).collect()
}

/// `value` behind `shift` bytes, in base64: the characters that depend on `value` alone.
fn base64_of(value: &str, shift: usize, url: bool) -> (String, String) {
    let padded = format!("{}{value}yz", "x".repeat(shift));
    let engine = if url {
        URL_SAFE_NO_PAD
    } else {
        STANDARD_NO_PAD
    };
    let whole = engine.encode(padded);
    let core = whole[(8 * shift).div_ceil(6)..8 * (shift + value.len()) / 6].to_owned();
    (whole, core)
}

#[tokio::test]
async fn t10b10_no_known_secret_and_no_key_reaches_the_disk_of_the_daemon() {
    let mut node = Node::new("").await;
    let secret = format!("wbt{}", Uuid::now_v7().simple());
    let key = format!("sk-ant-api03-{}", Uuid::now_v7().simple());
    let reference = id();
    let known = node.root().join("secrets");
    private_file(
        &known,
        json!({ &reference: &secret }).to_string().as_bytes(),
    );

    // Whole and base64 at each offset in both alphabets; `forbidden` is what may not be stored.
    let mut forbidden = Vec::new();
    let mut text = String::new();
    for value in [&secret, &key] {
        forbidden.push(value.clone());
        text.push_str(&format!("value {value} "));
        for shift in 0..3 {
            for url in [false, true] {
                let (whole, core) = base64_of(value, shift, url);
                text.push_str(&format!("{whole} "));
                forbidden.push(core);
            }
        }
    }
    // The first character of each written as a JSON escape.
    let escaped = [&secret, &key]
        .map(|v| format!("\\u{:04x}{}", v.as_bytes()[0], &v[1..]))
        .join(" ");
    let mut steps = vec![
        started_event(),
        json!(["event", "agent.tool_call", {"arguments": text, "result": text}]),
        json!(["log", [format!("{text}\n")]]),
    ];
    // Split across two writes.
    for value in [&secret, &key, &base64_of(&secret, 1, false).0] {
        let (a, b) = value.split_at(value.len() / 2);
        steps.push(json!(["log", [format!("split {a}"), format!("{b}\n")]]));
    }
    let json_file = format!("{{\"plain\": \"{text}\", \"escaped\": \"{escaped}\"}}");
    let ndjson = format!("{{\"a\": \"{escaped}\"}}\nnot JSON {text}\n");
    steps.extend([
        json!(["file", "notes.txt", text]),
        json!(["file", "data.json", json_file]),
        json!(["file", "lines.ndjson", ndjson]),
        // Each copy is named by its hash: two equal files would be one.
        json!([
            "file",
            "result.json",
            format!("{{\"file\": 1, \"all\": {json_file}}}")
        ]),
        json!([
            "file",
            "transcript.ndjson",
            format!("{{\"file\": 2}}\n{ndjson}")
        ]),
        // NUL and 0xFF, then the value: no text by any rule.
        json!(["hex", "blob.bin", format!("00ff{}", hex(&secret))]),
    ]);
    // Across the boundaries of chunks of any usual size.
    for boundary in [4096, 8192, 16384, 32768, 65536, 131_072, 1 << 20] {
        let offset = boundary - secret.len() / 2;
        steps.push(json!(["at", "big.txt", offset, format!("{secret} {key}")]));
    }
    let release = node.root().join("release");
    steps.extend([json!(["file", "ready", ""]), json!(["wait", release])]);
    let evidence = [
        "result.json",
        "transcript.ndjson",
        "notes.txt",
        "data.json",
        "lines.ndjson",
        "big.txt",
        "blob.bin",
    ];
    steps.extend(evidence.map(|name| json!(["evidence", name])));
    steps.push(json!(["event", "execution.completed", {"output": text}]));

    node.start_fake(&[("WB_TEST_FEED_SECRETS", known.to_str().expect("UTF-8"))]);
    let mut d = node.command(script(&steps));
    d.secret_ref_ids = vec![reference];
    node.dispatch(&d);
    let out = node.workspace(&d).join("out");
    node.file_appears(out.join("ready")).await;
    // Control: the values are in the files of the worker.
    for name in ["notes.txt", "data.json", "big.txt", "blob.bin"] {
        let bytes = std::fs::read(out.join(name)).expect("a file of the worker");
        let found = String::from_utf8_lossy(&bytes).contains(&secret);
        assert!(found, "{name} does not hold the planted value");
    }
    write(&node.root(), "release", "");
    let ended = node.closed(&d).await;
    assert_eq!(ended.failure(), None, "the run is a success");
    assert_eq!(count(&ended.worker, Kind::ExecutionCompleted), 1);

    let data = node.data();
    let log = node.run.as_ref().unwrap().log_path().to_path_buf();
    let mut stored = regular_files(&data.join("spool"));
    stored.extend(regular_files(&data.join("artifacts")));
    stored.extend(regular_files(&data.join("workers")));
    for path in [data.join("commands.log"), log.clone()] {
        stored.push((path.clone(), std::fs::read(&path).expect("a file")));
    }
    for (path, bytes) in &stored {
        let text = String::from_utf8_lossy(bytes);
        for (i, value) in forbidden.iter().enumerate() {
            assert!(!text.contains(value), "form {i} in {}", path.display());
        }
    }
    // The controls of the search: each place did receive the text, redacted.
    let copies = regular_files(&data.join("artifacts"));
    assert_eq!(copies.len(), 6, "all but the binary file are copied");
    for (path, bytes) in &copies {
        let redacted = String::from_utf8_lossy(bytes).contains("[REDACTED:");
        assert!(redacted, "{}", path.display());
    }
    for text in [
        std::fs::read_to_string(&log).expect("the log"),
        format!("{:?}", ended.worker),
    ] {
        assert!(text.contains("[REDACTED:"), "nothing was redacted");
    }
}

#[tokio::test]
async fn t10b11_the_final_event_survives_a_kill_of_the_daemon_after_the_exit() {
    let mut node = Node::new("").await;
    node.start(&[("WB_FAILPOINTS", "daemon.after_exit_handled")]);
    let d = node.command(dump());
    node.dispatch(&d);
    assert_eq!(node.gone().await.code(), None, "killed at the failpoint");
    let worker = started(&node.data(), &d.execution).expect("WORKER_STARTED");
    let before = worker_events(&node.data(), &worker.worker_id);
    assert_eq!(count(&before, Kind::ExecutionCompleted), 1);

    node.start(&[]);
    let ended = node.closed(&d).await;
    assert_eq!(ended.worker, before, "the stream of that worker");
    assert_eq!(count(&ended.daemon, Kind::WorkerExited), 1);
    assert_eq!(ended.failure(), None);
}

#[tokio::test]
async fn t10b12_a_full_spool_blocks_the_worker_and_drops_no_event() {
    const FLOOD: usize = 5_000;
    let steps = script(&[started_event(), json!(["flood", FLOOD]), json!(["success"])]);
    // `started`, the flood, two evidence events and the end.
    let last = FLOOD + 4;

    let mut node = Node::new("").await;
    node.start_fake(&[("WB_TEST_SPOOL_CAP_BYTES", "67108864")]);
    let d = node.command(steps.clone());
    node.dispatch(&d);
    let ended = node.closed(&d).await;
    contiguous(&ended.worker);
    assert_eq!(ended.worker.len(), last);
    assert_eq!(ended.exit().final_worker_seq, last as u64);
    assert_eq!(ended.failure(), None);

    // Two slots, so that the refusal below comes from the spool.
    let mut node = Node::new("max_workers = 2\n").await;
    node.start_fake(&[("WB_TEST_SPOOL_CAP_BYTES", "262144")]);
    let d = node.command(steps);
    node.dispatch(&d);
    let worker = node.started(&d).await;
    let mut seen = (0, Instant::now());
    let blocked_at = node
        .until("the worker stream to stop growing", SOON, |data| {
            let n = worker_events(data, &worker.worker_id).len();
            if n != seen.0 {
                seen = (n, Instant::now());
            }
            (n > 1 && seen.1.elapsed() > Duration::from_secs(3)).then_some(n)
        })
        .await;
    assert!(
        blocked_at < FLOOD,
        "the small cap did not block: {blocked_at}"
    );
    assert!(alive(worker.pid), "the blocked worker lives");
    contiguous(&worker_events(&node.data(), &worker.worker_id));
    // The daemon still records events of its own.
    let second = node.command(String::new());
    node.dispatch(&second);
    assert_eq!(node.refused(&second).await, "capacity");
    assert_eq!(
        worker_events(&node.data(), &worker.worker_id).len(),
        blocked_at
    );

    assert!(kill_ours(worker.pid, &node.data()), "the worker to kill");
    let ended = node.closed(&d).await;
    contiguous(&ended.worker);
    assert!(ended.worker.len() > blocked_at, "the held events follow");
    // Held is what the pipe and one group of the daemon take. A daemon that reads on while the
    // spool is full holds far more.
    let held = ended.worker.len() - blocked_at;
    assert!(
        held < FLOOD / 5,
        "the worker was not blocked: {held} events held"
    );
    assert_eq!(ended.exit().final_worker_seq, ended.worker.len() as u64);
    assert_eq!(ended.failure(), Some(("worker.crashed", "signal", true)));
    let _ = writeln!(
        std::io::stderr(),
        "NOT RUN: 10B-12 a blocked, living worker goes on when room is made: due M4"
    );
}

fn heartbeats(plane: &FakePlane) -> usize {
    use pb::daemon_message::Body;
    plane
        .received()
        .iter()
        .filter(|m| matches!(m.body, Some(Body::Heartbeat(_))))
        .count()
}

#[tokio::test]
async fn t10b13_heartbeats_leave_on_time_while_the_disk_is_slow() {
    // Far above the heartbeat of one second and the limit below.
    const DELAY: Duration = Duration::from_secs(8);
    let mut node = Node::new("").await;
    node.start_fake(&[("WB_TEST_DISK_DELAY_MS", "8000")]);
    let d = node.command(script(&[
        started_event(),
        json!(["flood", 200]),
        json!(["success"]),
    ]));
    let plane = node.plane.take().expect("the fake plane");
    node.until("a first heartbeat", SOON, |_| {
        (heartbeats(&plane) > 0).then_some(())
    })
    .await;
    node.dispatch(&d);
    let (mut seen, mut at, mut longest) = (heartbeats(&plane), Instant::now(), Duration::ZERO);
    // For each segment of the spool: its length, and when it last changed.
    let mut segments: HashMap<PathBuf, (u64, Instant)> = HashMap::new();
    let mut gaps = Vec::new();
    node.until("the line `closed`", Duration::from_secs(400), |data| {
        let n = heartbeats(&plane);
        longest = longest.max(at.elapsed());
        if n != seen {
            (seen, at) = (n, Instant::now());
        }
        for (path, bytes) in regular_files(&data.join("spool")) {
            if path.extension().is_none_or(|e| e != "seg") || bytes.is_empty() {
                continue;
            }
            let length = bytes.len() as u64;
            match segments.get(&path) {
                Some((old, _)) if *old == length => {}
                Some((_, since)) => {
                    gaps.push(since.elapsed());
                    segments.insert(path, (length, Instant::now()));
                }
                None => {
                    segments.insert(path, (length, Instant::now()));
                }
            }
        }
        (lines_of(data, "closed") == 1).then_some(())
    })
    .await;
    // Control: the delay shows in the times of the spool files. No segment grows again before the
    // `fsync` of its last write returned, which is after the delay. 3/4 leaves room for the polls.
    assert!(gaps.len() >= 2, "too few writes to judge: {gaps:?}");
    assert!(gaps.iter().all(|gap| *gap >= DELAY * 3 / 4), "{gaps:?}");
    // One second apart; a write on the thread of the heartbeat would make a gap of `DELAY`.
    assert!(longest < DELAY / 2, "{longest:?}");
}

#[tokio::test]
async fn t10b14_a_restart_kills_the_old_worker_and_records_it_as_orphaned() {
    let stubborn = agent(json!(["stubborn", recording(), 1]));
    let ignoring = script(&[
        started_event(),
        json!(["ignore"]),
        json!(["file", "ready", ""]),
        json!(["sleep"]),
    ]);
    for (name, prompt, fake) in [("real", stubborn, false), ("ignoring", ignoring, true)] {
        let mut node = Node::new("").await;
        let start = |node: &mut Node| {
            if fake {
                node.start_fake(&[]);
            } else {
                node.start(&[]);
            }
        };
        start(&mut node);
        let d = node.command(prompt);
        node.dispatch(&d);
        let worker = node.started(&d).await;
        let out = node.workspace(&d).join("out");
        let mut old = vec![worker.pid];
        if fake {
            node.file_appears(out.join("ready")).await;
        } else {
            node.worker_sent(&d, Kind::AgentStarted).await;
            let pids = node.file_appears(out.join("pids")).await;
            old.extend(pids.lines().map(|p| p.parse::<u32>().expect("a pid")));
            assert_eq!(old.len(), 3, "the worker, the agent and its child");
        }
        assert!(old.iter().all(|p| alive(*p)), "{name}: alive before");
        // Control of the search for leftovers below: it does find the worker.
        assert!(pids_naming(&node.data()).contains(&worker.pid), "{name}");
        node.kill().await;
        if fake {
            assert!(alive(worker.pid), "{name}: alive until the restart");
        }
        start(&mut node);
        let ended = node.closed(&d).await;
        all_dead(&old).await;
        let daemon = node.run.as_ref().unwrap().pid().expect("the daemon");
        let left: Vec<u32> = pids_naming(&node.data())
            .into_iter()
            .filter(|p| *p != daemon)
            .collect();
        assert!(left.is_empty(), "{name}: {left:?}");
        contiguous(&ended.worker);
        assert_eq!(ended.exit().final_worker_seq, ended.worker.len() as u64);
        let want = Some(("worker.orphaned", "daemon_restart", true));
        assert_eq!(ended.failure(), want, "{name}");
    }
}

#[tokio::test]
async fn t10b15_the_daemons_clock_and_counter_stop_the_whole_tree() {
    let mut node = Node::new("max_workers = 3\n").await;
    node.start_fake(&[]);
    let mut cases = Vec::new();
    for (i, (name, flood, code)) in [
        ("deadline", 0, "limit.wall_clock"),
        ("number of events", 20, "limit.output"),
        ("bytes of events", 50, "limit.output"),
    ]
    .into_iter()
    .enumerate()
    {
        let child = node.root().join(format!("child-{i}"));
        let mut d = node.command(script(&[
            started_event(),
            json!(["child", child]),
            json!(["ignore"]),
            json!(["flood", flood]),
            json!(["sleep"]),
        ]));
        match i {
            0 => {
                d.snapshot.limits.wall_clock_seconds = 1;
                d.timeout_ms = 1_000;
            }
            1 => d.snapshot.limits.max_events = 5,
            _ => d.snapshot.limits.max_event_bytes = 2_000,
        }
        node.dispatch(&d);
        cases.push((name, d, child, code));
    }
    for (name, d, child, code) in &cases {
        eprintln!("10B-15 {name}");
        let ended = node.closed(d).await;
        let (got, _, spawned) = ended.failure().expect("a failure");
        assert_eq!((got, spawned), (*code, true), "{name}");
        let child = std::fs::read_to_string(child).expect("the pid of the child");
        let pids = [
            ended.started.as_ref().unwrap().pid,
            child.parse().expect("a pid"),
        ];
        all_dead(&pids).await;
        let progress = ended
            .worker
            .iter()
            .filter(|e| kind(e) == Kind::ExecutionProgress);
        match *name {
            "number of events" => assert!(progress.count() <= 5),
            "bytes of events" => {
                let bytes: usize = progress.map(|e| e.encoded_len()).sum();
                assert!(bytes <= 2_000, "{bytes}");
            }
            _ => {}
        }
    }

    // The worker ends while a child of it, in a group of its own, holds its stdout open. One slot.
    let mut node = Node::new("").await;
    node.start_fake(&[]);
    for reported in [false, true] {
        let case = format!("pipe held, reported {reported}");
        eprintln!("10B-15 {case}");
        let child = node.root().join(format!("holder-{reported}"));
        let release = node.root().join(format!("release-{reported}"));
        // The end event comes after the wait: from it on, a clock of the daemon runs.
        let mut steps = vec![
            started_event(),
            json!(["child", child, "stdout"]),
            json!(["file", "ready", ""]),
            json!(["wait", release]),
        ];
        if reported {
            steps.push(json!(["event", "execution.failed", {}]));
        }
        steps.push(json!(["exit", 10]));
        let d = node.command(script(&steps));
        node.dispatch(&d);
        node.file_appears(node.workspace(&d).join("out/ready"))
            .await;
        let holder: u32 = node
            .file_appears(child)
            .await
            .parse()
            .expect("the pid of the child");
        // Control: the child lives, and the search for leftovers finds it.
        assert!(pids_naming(&node.data()).contains(&holder), "{case}");
        write(&node.root(), &format!("release-{reported}"), "");
        let ended = node.closed(&d).await;
        all_dead(&[ended.started.as_ref().unwrap().pid, holder]).await;
        assert_eq!(count(&ended.daemon, Kind::WorkerExited), 1, "{case}");
        assert_eq!(ended.exit().exit_code, Some(10), "{case}");
        let ends = count(&ended.daemon, Kind::ExecutionFailed)
            + count(&ended.worker, Kind::ExecutionFailed);
        assert_eq!(ends, 1, "{case}: one end event");
        let want = (!reported).then_some(("worker.crashed", "exit", true));
        assert_eq!(ended.failure(), want, "{case}");
        // The line `closed` comes before the slot is free; the folder goes with the slot.
        let workspace = node.workspace(&d);
        node.until("the folder of the attempt to go", SOON, |_| {
            (!workspace.exists()).then_some(())
        })
        .await;
    }
    // The slot is free again.
    let next = node.command(script(&[started_event(), json!(["success"])]));
    node.dispatch(&next);
    assert_eq!(node.closed(&next).await.failure(), None, "the next one");
}

#[tokio::test]
async fn t10b16_a_disabled_node_cancels_every_worker_with_node_shutdown() {
    let w = world().await;
    let organization = org(&w, "supervise").await;
    let token = mint(&w, &w.admin, "personal", &organization).await;
    let (d, id) = enrolled_daemon(&w, &token).await;
    let mut node = Node::over(d, id, None, "max_workers = 2\n");
    node.start(&[]);
    let mut running = Vec::new();
    for _ in 0..2 {
        let d = node.command(hang());
        node.dispatch(&d);
        let worker = node.worker_sent(&d, Kind::AgentStarted).await;
        running.push((d, worker));
    }
    // Control of the search for leftovers below: it does find the workers.
    let named = pids_naming(&node.data());
    assert!(
        running
            .iter()
            .all(|(_, worker)| named.contains(&worker.pid))
    );
    assert!(running.iter().all(|(d, _)| node.workspace(d).is_dir()));
    let url = format!("{API}/nodes/{}/disable", node.id);
    let answer = send(&w.admin, "POST", &url, None).await;
    assert_eq!(status(&answer), 200);
    assert_eq!(node.gone().await.code(), Some(3), "node_disabled");
    for (d, worker) in &running {
        let ended = Ended::read(&node.data(), &d.execution);
        let end = ended.worker.iter().find_map(|e| match &e.payload {
            Some(Payload::ExecutionFailed(p)) => p.error.as_ref().map(|e| e.code.clone()),
            _ => None,
        });
        assert_eq!(
            end.as_deref(),
            Some("node.shutdown"),
            "cancelled by the daemon"
        );
        ended.exit();
        all_dead(&[worker.pid]).await;
        // A daemon that ends by itself deletes the copies before it ends (10.6, section 13).
        assert!(!node.workspace(d).exists(), "the workspace is left");
    }
    assert!(pids_naming(&node.data()).is_empty());
    w.server.finish().await;
}

#[tokio::test]
async fn t10b17_only_the_real_files_of_out_are_copied_and_nothing_outside_is_touched() {
    let mut node = Node::new("").await;
    let marker = format!("outside-{}", id());
    let outside = outside(&node.root(), &marker);
    let secret = outside.join("secret.txt");
    let steps = [
        started_event(),
        json!(["file", "result.json", "{\"r\": 1}"]),
        json!(["file", "transcript.ndjson", "{\"t\": 1}\n"]),
        json!(["file", "keep.txt", "real keep"]),
        json!(["file", "sub/also.txt", "real also"]),
        json!(["file", "swap.txt", "real swap"]),
        json!(["link", "to_file", secret]),
        json!(["link", "to_dir", outside.join("dir")]),
        json!(["link", "to_fifo", outside.join("fifo")]),
        json!(["hardlink", "hard", secret]),
        json!(["fifo", "pipe"]),
    ];
    let announced = [
        "result.json",
        "transcript.ndjson",
        "keep.txt",
        "sub/also.txt",
        "swap.txt",
        // Announced with the hash of what is behind them: following one would give a match.
        "to_file",
        "to_dir/inner.txt",
        "to_fifo",
        "hard",
        "pipe",
    ];
    let mut steps = steps.to_vec();
    steps.extend(announced.map(|path| json!(["evidence", path])));
    steps.extend([
        json!(["swap", "swap.txt", secret]),
        json!(["event", "execution.completed", {}]),
        json!(["exit", 0]),
    ]);
    node.start_fake(&[]);
    let d = node.command(script(&steps));
    node.dispatch(&d);
    let ended = node.closed(&d).await;
    let swapper = std::fs::read_to_string(node.root().join("swap.pid")).expect("swap.pid");
    let swapper: u32 = swapper.parse().expect("a pid");
    // Control: it swapped while the daemon copied.
    assert!(alive(swapper), "the swapper ended too early");
    assert!(kill_ours(swapper, &node.data()), "the swapper to kill");
    all_dead(&[swapper]).await;
    assert_eq!(ended.failure(), None);
    assert_eq!(count(&ended.worker, Kind::ExecutionCompleted), 1);

    let copies: Vec<String> = regular_files(&node.data().join("artifacts").join(&d.execution))
        .into_iter()
        .map(|(_, bytes)| String::from_utf8_lossy(&bytes).into_owned())
        .collect();
    let has = |part: &str| copies.iter().any(|c| c.contains(part));
    for part in ["\"r\":1", "\"t\":1", "real keep", "real also"] {
        assert!(has(part), "not copied: {part}; {copies:?}");
    }
    // The swapped file is copied as it was announced, or refused.
    let extra = usize::from(has("real swap"));
    assert_eq!(
        copies.len(),
        4 + extra,
        "only real files of out/: {copies:?}"
    );
    for (path, bytes) in regular_files(&node.data().join("artifacts")) {
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains(&marker), "{}", path.display());
    }
    // Nothing outside the workspace was removed or changed.
    for name in ["secret.txt", "dir/inner.txt"] {
        assert_eq!(std::fs::read_to_string(outside.join(name)).unwrap(), marker);
    }
    assert!(
        std::fs::symlink_metadata(outside.join("fifo")).is_ok(),
        "FIFO"
    );
}

#[tokio::test]
async fn t10b18_the_stored_capability_names_the_adapter_and_its_health() {
    let w = world().await;
    let organization = org(&w, "capability").await;
    let token = mint(&w, &w.admin, "personal", &organization).await;
    let (d, id) = enrolled_daemon(&w, &token).await;
    let mut node = Node::over(d, id, None, "");
    // No feed and no skip: the report is the normal work of the daemon.
    node.run = Some(node.d.run(&[("PATH", "/usr/bin:/bin")]));
    let sql = format!(
        "SELECT value::text FROM node_capability \
         WHERE node_id = '{}' AND key = 'adapter/claude-code'",
        node.id
    );
    let deadline = Instant::now() + SOON;
    let stored = loop {
        if let Some(value) = texts(&w.owner, &sql).await.pop() {
            break value;
        }
        let run = node.run.as_mut().unwrap();
        assert!(
            run.exited().is_none(),
            "the daemon ended: {}",
            run.log_path().display()
        );
        assert!(Instant::now() < deadline, "no capability was stored");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let stored: Value = serde_json::from_str(&stored).expect("JSON");
    // The health is what the worker says of the same binary; only the time of the check differs.
    let out = Command::new(beside_the_daemon("wb-worker"))
        .arg("--capabilities")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env(
            "WB_ADAPTER_CLAUDE_CODE_BINARY",
            beside_the_daemon("wb-fake-agent"),
        )
        .output()
        .expect("wb-worker");
    let report: Value = serde_json::from_slice(&out.stdout).expect("JSON");
    let (mut stored, mut expected) = (stored, report["adapters"][0].clone());
    for value in [&mut stored, &mut expected] {
        value
            .as_object_mut()
            .expect("an object")
            .remove("checkedAt");
    }
    assert_eq!(stored["frameworkId"], "claude-code", "{stored}");
    assert_eq!(stored, expected);
    node.run.take().unwrap().kill().await;
    w.server.finish().await;
}
