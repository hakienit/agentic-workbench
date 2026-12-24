//! The daemon side of `wb-worker run` for its tests (WB-010 task A-06): the workspace of an attempt
//! (04 section 5), `Start`, the frames on stdio, and a check of the envelope of every event.
//!
//! The worker starts `wb-fake-agent` as the CLI. No test starts a real CLI and no test holds a key.
//!
//! One test per criterion, named `t10aNN_...`. The cases of the task that are no criterion (the
//! tripwire list in adapter.rs, the two reserved names and `out/` in run.rs) have no id.
//!
//! The shapes the tests read from the fake agent (`out/dump.json`, `out/pids`) are written in its
//! own header.
//!
//! | Criterion | File | Test |
//! |---|---|---|
//! | 10A-01 frames of a success | run.rs | `t10a01_` |
//! | 10A-02 stdin is a terminal | run.rs | `t10a02_` |
//! | 10A-03 exit codes, seven cases | run.rs | `t10a03_` |
//! | 10A-04 environment of the agent | adapter.rs | `t10a04_` (mode `dump`) |
//! | 10A-05 prompt not in the arguments | adapter.rs | `t10a05_` (mode `dump`) |
//! | 10A-06 arguments of `api-key` | adapter.rs | `t10a06_` (mode `dump`) |
//! | 10A-07 events and code per recording and mode | adapter.rs | `t10a07_` |
//! | 10A-08 no framework state in an event | adapter.rs | `t10a08_` |
//! | 10A-09 garbage, exit 1 | adapter.rs | `t10a09_` |
//! | 10A-10 health by CLI version | capabilities.rs | `t10a10_` |
//! | 10A-11 allowed tool writes in `out/` | run.rs | `t10a11_` (mode `write`) |
//! | 10A-12 refused tool, tool that ran | adapter.rs | `t10a12_` (mode `stubborn`) |
//! | 10A-13 tool that does not return | adapter.rs | `t10a13_` |
//! | 10A-14 cancel and deadline kill the group | run.rs | `t10a14_` (mode `stubborn`) |
//! | 10A-15 one delegation | adapter.rs | `t10a15_` |
//! | 10A-16 nested delegation | adapter.rs | `t10a16_` |
//! | 10A-17 subagent tool outside the parent's | adapter.rs | `t10a17_` |
//! | 10A-18 usage of a child | adapter.rs | `t10a18_` |
//! | 10A-19 shell approval | run.rs | `t10a19_` |
//! | 10A-20 planted keys | run.rs | `t10a20_` (mode `split`) |
#![allow(
    dead_code,
    reason = "each test file includes this module and uses a subset of it"
)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use uuid::Uuid;
use wb_domain::event::{
    AgentDelegatedPayload, AgentToolCallPayload, EventPayload, PlatformEvent, SourceType,
    StreamKind,
};
use wb_domain::policy::{PolicySnapshot, Provider, ShellMode};
use wb_proto::Message;
use wb_proto::convert::event_from_proto;
use wb_proto::pb;
use wb_proto::pb::worker_ipc::Frame;

pub const WORKER: &str = env!("CARGO_BIN_EXE_wb-worker");
/// Outside a sandbox the self-check of Linux fails (WB-010-tasks-c.md section 12, choice 2): there
/// these tests need the `failpoints` build, and leave the check out as a daemon without isolation
/// does.
pub const SWITCHES: &[&str] = if cfg!(all(target_os = "linux", feature = "failpoints")) {
    &["--failpoint-skip-self-check"]
} else {
    &[]
};
/// Not a key of any format: the worker redacts it as the exact value of the variable.
pub const API_KEY: &str = "wb-test-api-key-0001";
/// Longest wait for a frame or for the end of the worker.
const SOON: Duration = Duration::from_secs(60);
const MAX_FRAME: usize = 4 * 1024 * 1024;
const SNAPSHOT: &str = include_str!("../../../wb-domain/tests/fixtures/policy_snapshot.json");

pub fn u(n: u128) -> String {
    Uuid::from_u128(n).to_string()
}

/// `wb-fake-agent` next to the worker. `smoke.rs` of that crate makes a workspace test build it.
pub fn fake_agent() -> PathBuf {
    let path = PathBuf::from(WORKER).with_file_name("wb-fake-agent");
    assert!(
        path.is_file(),
        "{} is missing: run `cargo build -p wb-fake-agent` first",
        path.display()
    );
    path
}

pub fn recording(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/recordings/claude-code/2.1.346")
        .join(format!("{name}.jsonl"))
}

/// The messages of one recording, to build the file of a case from.
pub fn lines(name: &str) -> Vec<Value> {
    std::fs::read_to_string(recording(name))
        .expect("the recording")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a line of a recording is JSON"))
        .collect()
}

/// The index of the first message that `pick` accepts.
pub fn index_of(messages: &[Value], pick: impl Fn(&Value) -> bool) -> usize {
    messages.iter().position(pick).expect("such a message")
}

/// True for the assistant message that calls a tool.
pub fn calls_a_tool(message: &Value) -> bool {
    message["type"] == "assistant" && message["message"]["content"][0]["type"] == "tool_use"
}

/// Waits until `found` gives a value. No fixed sleep: it polls up to the limit.
pub fn poll<T>(what: &str, mut found: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + SOON;
    loop {
        if let Some(value) = found() {
            return value;
        }
        assert!(Instant::now() < deadline, "not within {SOON:?}: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A zombie is dead: it only waits for its parent to collect it.
pub fn alive(pid: u32) -> bool {
    if cfg!(target_os = "linux") {
        // The image of the CI has no `ps`.
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        return stat
            .rsplit_once(") ")
            .is_some_and(|(_, rest)| !rest.starts_with('Z'));
    }
    let out = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("ps");
    let state = String::from_utf8_lossy(&out.stdout);
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

/// The agent and its child of the mode `stubborn`. A failed test kills what the worker left.
pub struct Group(pub Vec<u32>);

impl Group {
    pub fn all_alive(&self) -> bool {
        self.0.iter().all(|pid| alive(*pid))
    }

    pub fn wait_dead(&self) {
        poll("the agent and its child are dead", || {
            (!self.0.iter().any(|pid| alive(*pid))).then_some(())
        });
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        for pid in self.0.iter().filter(|pid| alive(**pid)) {
            let _ = Command::new("/bin/sh")
                .args(["-c", &format!("kill -9 {pid}")])
                .status();
        }
    }
}

/// The workspace of one attempt, removed at the end.
pub struct Attempt {
    pub root: PathBuf,
}

impl Attempt {
    pub fn new() -> Attempt {
        static N: AtomicUsize = AtomicUsize::new(0);
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "attempt-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["repo", "repo-agent-config", "home", "tmp", "out", "run"] {
            std::fs::create_dir_all(root.join(dir)).expect("a folder of the attempt");
        }
        Attempt { root }
    }

    pub fn dir(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// A connect to it fails: nothing in a test machine listens on port 1. A port that was just closed
/// can be taken again by a test that runs beside this one.
const CLOSED: &str = "127.0.0.1:1";

/// `tools` and `permissions` of the input by the table of 08 section 3, written here on its own:
/// the control plane computes them, and product code must not check itself.
fn projection(p: &PolicySnapshot) -> (Vec<Value>, Vec<Value>) {
    let (mut tools, mut permissions) = (Vec::new(), Vec::new());
    let mut rule = |resource: &str, target: &str, access: &str, effect: &str| {
        permissions.push(
            json!({"resource": resource, "target": target, "access": access, "effect": effect}),
        );
    };
    for name in &p.tools.allow {
        if p.tools.deny.contains(name)
            || (name == "agent.delegate" && !p.subagents.allowed)
            || (name == "shell.exec" && p.shell.mode == ShellMode::Deny)
        {
            continue;
        }
        let approval = if name == "shell.exec" && p.shell.mode == ShellMode::Approval {
            "required"
        } else {
            "never"
        };
        tools.push(json!({"name": name, "kind": "framework_builtin", "approval": approval}));
        rule("tool", name, "use", "allow");
    }
    if p.shell.mode != ShellMode::Deny {
        let plain = p.shell.allow.iter();
        for argv in plain.filter(|argv| argv.iter().all(|word| !word.contains(' '))) {
            rule("shell", &argv.join(" "), "execute", "allow");
        }
    }
    for entry in &p.network.allow {
        for port in &entry.ports {
            rule(
                "network",
                &format!("{}:{port}", entry.host),
                "connect",
                "allow",
            );
        }
    }
    for access in ["read", "write"] {
        rule("filesystem", "**", access, "allow");
        for path in &p.filesystem.deny {
            rule("filesystem", path, access, "deny");
        }
    }
    for path in &p.filesystem.read_only {
        let denied = |d: &String| Path::new(path).starts_with(d);
        if !p.filesystem.deny.iter().any(denied) {
            rule("filesystem", path, "read", "allow");
        }
    }
    (tools, permissions)
}

/// One attempt and the `Start` the daemon would send for it.
pub struct Run {
    pub attempt: Attempt,
    pub snapshot: PolicySnapshot,
    pub start: pb::IpcStart,
}

impl Run {
    /// A dispatch whose prompt tells the fake agent what to do (contract 2.9), for example
    /// `json!(["replay", recording("success")])`. The default policy allows the built-in tools,
    /// one level of subagents and the command `echo approved`.
    pub fn new(mode: &Value) -> Run {
        let attempt = Attempt::new();
        let mut snapshot = PolicySnapshot::from_json(SNAPSHOT.as_bytes()).expect("the fixture");
        snapshot.credential.provider = Provider::Anthropic;
        snapshot.shell.mode = ShellMode::Allowlist;
        snapshot.shell.allow = vec![vec!["echo".into(), "approved".into()]];
        snapshot.tools.allow = ["fs.read", "fs.write", "shell.exec", "agent.delegate"]
            .map(String::from)
            .to_vec();
        snapshot.tools.deny.clear();
        snapshot.tools.mcp_servers.clear();
        snapshot.subagents.max_depth = 1;
        let input = pb::AgentExecutionInput {
            execution_id: snapshot.agent_execution_id.to_string(),
            task_id: u(2),
            agent_definition_id: u(3),
            prompt: format!("wb-fake-agent: {mode}\nCount the lines of a.txt."),
            timeout_ms: 60_000,
            attempt: 1,
            fence: 1,
            workspace_path: attempt.root.display().to_string(),
            credential_mode: "api-key".into(),
            agent_definition: Some(pb::AgentDefinitionSpec {
                version: 1,
                framework_id: "claude-code".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let start = pb::IpcStart {
            ipc_version: 1,
            worker_id: u(10),
            stream_id: u(11),
            node_id: u(12),
            correlation_id: u(13),
            input: Some(input),
            organization_id: u(14),
            workspace_id: u(15),
            project_id: u(16),
            grace_ms: 3_000,
            kill_grace_ms: 3_000,
            sandbox_check_paths: vec![attempt.root.join("no-such-folder/x").display().to_string()],
            sandbox_check_address: CLOSED.into(),
            ..Default::default()
        };
        let mut run = Run {
            attempt,
            snapshot,
            start,
        };
        run.policy(|_| {});
        run
    }

    pub fn input(&mut self) -> &mut pb::AgentExecutionInput {
        self.start.input.as_mut().expect("the input")
    }

    /// Another mode for the fake agent.
    pub fn set_mode(&mut self, mode: &Value) {
        self.input().prompt = format!("wb-fake-agent: {mode}\nCount the lines of a.txt.");
    }

    /// Writes messages as a file of the attempt, for the modes that read one.
    pub fn script(&self, messages: &[Value]) -> PathBuf {
        let path = self.attempt.root.join("script.jsonl");
        let text: String = messages.iter().map(|m| format!("{m}\n")).collect();
        std::fs::write(&path, text).expect("the script");
        path
    }

    /// The fake agent prints these messages.
    pub fn replay(&mut self, messages: &[Value]) {
        let script = self.script(messages);
        self.set_mode(&json!(["replay", script]));
    }

    /// Declares a subagent with these tools.
    pub fn subagent(&mut self, name: &str, tools: &[&str]) {
        let definition = self
            .input()
            .agent_definition
            .as_mut()
            .expect("a definition");
        definition.subagents.push(pb::SubagentSpec {
            name: name.into(),
            description: format!("the subagent {name}"),
            prompt: "Count the lines.".into(),
            tools: tools.iter().map(|t| (*t).into()).collect(),
        });
    }

    /// The pids of the mode `stubborn`: the agent, then its child.
    pub fn group(&self) -> Group {
        let file = self.attempt.dir("out").join("pids");
        Group(poll("out/pids of the fake agent", || {
            let text = std::fs::read_to_string(&file).ok()?;
            let pids: Vec<u32> = text.lines().filter_map(|l| l.parse().ok()).collect();
            (text.ends_with('\n') && pids.len() == 2).then_some(pids)
        }))
    }

    /// Changes the policy and writes everything the daemon derives from it into `Start`.
    pub fn policy(&mut self, change: impl FnOnce(&mut PolicySnapshot)) {
        change(&mut self.snapshot);
        self.snapshot = self.snapshot.clone().sealed();
        self.start.policy_snapshot = self.snapshot.to_json();
        PolicySnapshot::from_json(&self.start.policy_snapshot).expect("a valid snapshot");
        self.start.policy_snapshot_hash = self.snapshot.hash.clone();
        let id = self.snapshot.id.to_string();
        let (tools, permissions) = projection(&self.snapshot);
        let input = self.input();
        input.policy_snapshot_id = id;
        let structs = |values: Vec<Value>| {
            let parse = |v| serde_json::from_value(v).expect("a Struct");
            values.into_iter().map(parse).collect()
        };
        input.tools = structs(tools);
        input.permissions = structs(permissions);
    }

    /// The whole run: `Hello`, `Start`, every event until the worker closes stdout, the exit code.
    pub fn complete(&self) -> Outcome {
        self.begin().finish()
    }

    /// A worker that got `Start`.
    pub fn begin(&self) -> Session<'_> {
        let mut worker = Worker::spawn(&[]);
        worker.hello();
        self.start_on(worker)
    }

    /// Sends `Start` to a worker that said `Hello`.
    pub fn start_on(&self, mut worker: Worker) -> Session<'_> {
        worker.send(Frame::Start(self.start.clone()));
        Session {
            run: self,
            worker,
            events: Vec::new(),
            frames: Vec::new(),
        }
    }

    /// The envelope of one event against `Start` (04 section 4.3) and the events before it.
    pub fn check(&self, raw: pb::PlatformEvent, before: &[PlatformEvent]) -> PlatformEvent {
        let event = event_from_proto(raw, StreamKind::Worker)
            .unwrap_or_else(|e| panic!("not a worker event: {e}"));
        let e = event.envelope();
        let start = &self.start;
        let input = start.input.as_ref().expect("the input");
        let text = |v: &Option<String>| v.clone().unwrap_or_default();
        assert_eq!(e.sequence, before.len() as u64 + 1, "a gap in the sequence");
        assert_eq!(e.organization_id.to_string(), start.organization_id);
        assert_eq!(
            text(&e.workspace_id.map(|i| i.to_string())),
            start.workspace_id
        );
        assert_eq!(text(&e.project_id.map(|i| i.to_string())), start.project_id);
        assert_eq!(text(&e.node_id.map(|i| i.to_string())), start.node_id);
        assert_eq!(text(&e.worker_id.map(|i| i.to_string())), start.worker_id);
        assert_eq!(e.stream_id.to_string(), start.stream_id);
        assert_eq!(e.correlation_id.to_string(), start.correlation_id);
        assert_eq!(
            text(&e.workflow_run_id.map(|i| i.to_string())),
            start.correlation_id
        );
        assert_eq!(text(&e.task_id.map(|i| i.to_string())), input.task_id);
        assert_eq!(e.fence, Some(input.fence));
        // The parent, or a child announced before.
        let execution = e.execution_id.expect("an execution id");
        let child = before.iter().any(|b| {
            matches!(b.payload(), EventPayload::AgentDelegated(d) if d.child_execution_id == execution)
        });
        assert!(
            execution.to_string() == input.execution_id || child,
            "an execution nobody announced"
        );
        // 06 section 2: an event mapped from the agent process says `agent` and names its
        // execution; the others say `worker`.
        let from_agent = match e.event_type.as_str() {
            "AGENT_STARTED" | "AGENT_TOOL_CALL" | "AGENT_DELEGATED" | "AGENT_COMPLETED"
            | "EXECUTION_PROGRESS" => true,
            "EXECUTION_STARTED"
            | "EXECUTION_COMPLETED"
            | "EXECUTION_FAILED"
            | "EXECUTION_CANCELLED"
            | "EVIDENCE_CREATED" => false,
            other => panic!("a worker of part A does not send {other}"),
        };
        let kind = e.source.kind;
        let name = e.event_type.as_str();
        if from_agent {
            assert_eq!(kind, SourceType::Agent, "{name}");
            assert_eq!(e.source.id, execution.to_string(), "{name}: source id");
        } else {
            assert_eq!(kind, SourceType::Worker, "{name}");
        }
        event
    }
}

/// A run that goes on.
pub struct Session<'a> {
    run: &'a Run,
    pub worker: Worker,
    events: Vec<PlatformEvent>,
    frames: Vec<u8>,
}

impl Session<'_> {
    /// Reads and checks the next event; `false` when stdout ended.
    fn read(&mut self) -> bool {
        let Some(frame) = self.worker.next() else {
            return false;
        };
        let Frame::Event(raw) = frame else {
            panic!("not an event frame: a worker sends only events after Hello");
        };
        self.frames.extend(raw.encode_to_vec());
        let event = self.run.check(raw, &self.events);
        self.events.push(event);
        true
    }

    /// Reads up to the first event of this type.
    pub fn until(&mut self, event_type: &str) {
        loop {
            assert!(self.read(), "stdout ended before {event_type}");
            let last = self.events.last().expect("an event");
            if last.envelope().event_type.as_str() == event_type {
                return;
            }
        }
    }

    /// `Cancel` with the two times of `Start`.
    pub fn cancel(&mut self, reason: &str) {
        self.worker.send(Frame::Cancel(pb::IpcCancel {
            reason: reason.into(),
            grace_ms: self.run.start.grace_ms,
            kill_grace_ms: self.run.start.kill_grace_ms,
        }));
    }

    pub fn finish(mut self) -> Outcome {
        while self.read() {}
        let (code, stderr) = self.worker.end();
        // After the loss of the daemon (20) nothing is fixed.
        if code != Some(20) {
            check_adapter_events(self.run, &self.events);
        }
        Outcome {
            code,
            events: self.events,
            frames: self.frames,
            stderr,
        }
    }
}

/// Contract 2.8, in every run: the parent's `AGENT_COMPLETED` comes exactly once when its
/// `AGENT_STARTED` came and is the adapter's last event; `EXECUTION_PROGRESS` stands between
/// the two.
fn check_adapter_events(run: &Run, events: &[PlatformEvent]) {
    let parent = &run.start.input.as_ref().expect("the input").execution_id;
    let (mut started, mut completed) = (0, 0);
    for event in events {
        let name = event.envelope().event_type.as_str();
        let of_parent = execution_of(event) == *parent;
        assert!(
            completed == 0 || !(name.starts_with("AGENT_") || name == "EXECUTION_PROGRESS"),
            "{name} after AGENT_COMPLETED of the parent"
        );
        assert!(
            started == 1 || name != "EXECUTION_PROGRESS",
            "EXECUTION_PROGRESS before AGENT_STARTED"
        );
        started += u32::from(of_parent && name == "AGENT_STARTED");
        completed += u32::from(of_parent && name == "AGENT_COMPLETED");
    }
    assert!(started <= 1, "AGENT_STARTED of the parent {started} times");
    assert_eq!(completed, started, "AGENT_COMPLETED of the parent");
}

pub struct Outcome {
    pub code: Option<i32>,
    pub events: Vec<PlatformEvent>,
    /// The bytes of every event frame, to search for what must not be in one.
    pub frames: Vec<u8>,
    pub stderr: String,
}

impl Outcome {
    /// The wire names of the event types, in order.
    pub fn types(&self) -> Vec<&'static str> {
        self.events
            .iter()
            .map(|e| e.envelope().event_type.as_str())
            .collect()
    }

    /// The types without the two that a run may hold any number of.
    pub fn steps(&self) -> Vec<&'static str> {
        let mut types = self.types();
        types.retain(|t| *t != "AGENT_TOOL_CALL" && *t != "EXECUTION_PROGRESS");
        types
    }

    /// The error code of `EXECUTION_FAILED`.
    pub fn failure(&self) -> Option<&str> {
        self.events.iter().find_map(|e| match e.payload() {
            EventPayload::ExecutionFailed(p) => Some(p.error.code.as_str()),
            _ => None,
        })
    }

    /// Each `AGENT_TOOL_CALL` with the execution it belongs to.
    pub fn tool_calls(&self) -> Vec<(String, &AgentToolCallPayload)> {
        self.events
            .iter()
            .filter_map(|e| match e.payload() {
                EventPayload::AgentToolCall(p) => Some((execution_of(e), p)),
                _ => None,
            })
            .collect()
    }

    pub fn delegations(&self) -> Vec<(String, &AgentDelegatedPayload)> {
        self.events
            .iter()
            .filter_map(|e| match e.payload() {
                EventPayload::AgentDelegated(p) => Some((execution_of(e), p)),
                _ => None,
            })
            .collect()
    }

    pub fn evidence(&self) -> Vec<&str> {
        self.events
            .iter()
            .filter_map(|e| match e.payload() {
                EventPayload::EvidenceCreated(p) => Some(p.logical_path.as_str()),
                _ => None,
            })
            .collect()
    }
}

pub fn execution_of(event: &PlatformEvent) -> String {
    event
        .envelope()
        .execution_id
        .expect("an execution id")
        .to_string()
}

/// Every regular file below a folder, links not followed.
pub fn files_below(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).expect("a folder") {
        let entry = entry.expect("an entry");
        let kind = entry.file_type().expect("a type");
        if kind.is_dir() {
            files.extend(files_below(&entry.path()));
        } else if kind.is_file() {
            files.push(entry.path());
        }
    }
    files
}

/// A running `wb-worker run` with the closed environment of the tests.
pub struct Worker {
    child: Child,
    stdin: Option<ChildStdin>,
    frames: Receiver<Result<pb::WorkerIpc, String>>,
    stderr: Option<JoinHandle<String>>,
}

impl Worker {
    /// `extra` is added to the environment, or replaces a variable of it.
    pub fn spawn(extra: &[(&str, &str)]) -> Worker {
        Worker::spawn_with(&[], extra)
    }

    /// The same start with `switches` after the usual ones.
    pub fn spawn_with(switches: &[&str], extra: &[(&str, &str)]) -> Worker {
        let mut child = Command::new(WORKER)
            .arg("run")
            .args(SWITCHES)
            .args(switches)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C.UTF-8")
            .env("WB_ADAPTER_CLAUDE_CODE_BINARY", fake_agent())
            .env("ANTHROPIC_API_KEY", API_KEY)
            .envs(extra.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("wb-worker starts");
        let stdin = child.stdin.take();
        let mut stdout = child.stdout.take().expect("stdout");
        let (send, frames) = channel();
        std::thread::spawn(move || {
            loop {
                let frame = read_frame(&mut stdout);
                let Some(frame) = frame.transpose() else {
                    break;
                };
                let bad = frame.is_err();
                if send.send(frame).is_err() || bad {
                    break;
                }
            }
        });
        let mut pipe = child.stderr.take().expect("stderr");
        let stderr = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            String::from_utf8_lossy(&bytes).into_owned()
        });
        Worker {
            child,
            stdin,
            frames,
            stderr: Some(stderr),
        }
    }

    /// The next frame; `None` when stdout ended. Anything on stdout that is no frame fails here.
    pub fn next(&mut self) -> Option<Frame> {
        match self.frames.recv_timeout(SOON) {
            Ok(Ok(message)) => Some(message.frame.expect("a frame with content")),
            Ok(Err(why)) => panic!("stdout holds something that is no IPC frame: {why}"),
            Err(RecvTimeoutError::Disconnected) => None,
            Err(RecvTimeoutError::Timeout) => panic!("no frame and no end within {SOON:?}"),
        }
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn hello(&mut self) -> pb::IpcHello {
        match self.next() {
            Some(Frame::Hello(hello)) => {
                assert_eq!(hello.ipc_version, 1);
                assert_eq!(hello.pid, self.child.id());
                hello
            }
            other => panic!("Hello was expected, got {other:?}"),
        }
    }

    pub fn send(&mut self, frame: Frame) {
        let body = pb::WorkerIpc { frame: Some(frame) }.encode_to_vec();
        let length = u32::try_from(body.len()).expect("a frame").to_be_bytes();
        let stdin = self.stdin.as_mut().expect("stdin is open");
        // A worker that ended already is seen by the exit code, not here.
        let _ = stdin
            .write_all(&length)
            .and_then(|()| stdin.write_all(&body))
            .and_then(|()| stdin.flush());
    }

    pub fn close_stdin(&mut self) {
        self.stdin = None;
    }

    /// Waits for the exit; returns the code (`None`: a signal) and stderr.
    pub fn end(mut self) -> (Option<i32>, String) {
        let deadline = Instant::now() + SOON;
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("wait") {
                break status;
            }
            assert!(Instant::now() < deadline, "the worker does not end");
            std::thread::sleep(Duration::from_millis(20));
        };
        let stderr = self.stderr.take().expect("once").join().expect("stderr");
        (status.code(), stderr)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // A failed test must not leave a worker behind.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One frame: four bytes of length, big-endian, then `WorkerIpc`. `Ok(None)` is a clean end.
fn read_frame(from: &mut impl Read) -> Result<Option<pb::WorkerIpc>, String> {
    let mut length = [0u8; 4];
    let mut got = 0;
    while got < 4 {
        match from.read(&mut length[got..]).map_err(|e| e.to_string())? {
            0 if got == 0 => return Ok(None),
            0 => return Err("it ends inside a length".into()),
            n => got += n,
        }
    }
    let length = u32::from_be_bytes(length) as usize;
    if length > MAX_FRAME {
        return Err(format!("a length of {length} bytes"));
    }
    let mut body = vec![0; length];
    from.read_exact(&mut body).map_err(|e| e.to_string())?;
    pb::WorkerIpc::decode(body.as_slice())
        .map(Some)
        .map_err(|e| e.to_string())
}
