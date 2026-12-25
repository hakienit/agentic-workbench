//! An enrolled daemon with a repository and a feed, and what it wrote (WB-010 tasks B-05 and
//! C-08). Not in `support/mod.rs`: it needs `n_common`, so only the two `d_` files include it.
#![allow(
    dead_code,
    reason = "two test files include this module and each uses a subset"
)]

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
use crate::support::sandbox::CAPABILITY;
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
        loop {
            if let Some(value) = found(&data) {
                return value;
            }
            let run = self.run.as_mut().expect("a daemon");
            let log = run.log_path().to_path_buf();
            if let Some(end) = run.exited() {
                let tail = log_tail(&log);
                panic!(
                    "the daemon ended ({end}) while waiting for {what}; its log: {}\n{tail}",
                    log.display()
                );
            }
            assert!(
                Instant::now() < deadline,
                "not within {limit:?}: {what}; the log of the daemon: {}\n{}",
                log.display(),
                log_tail(&log)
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
        self.until("an event of the worker", SOON, |data| {
            (count(&worker_events(data, &worker.worker_id), of) > 0).then_some(())
        })
        .await;
        worker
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
