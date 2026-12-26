//! What the tests of the supervisor share: commands, worker events, parts that stand in for B-02
//! and B-04, a worker in `perl` and a node on a real spool.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::net::SocketAddr;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;
use wb_domain::adapter::AdapterHealth;
use wb_domain::event::{
    AgentDelegatedPayload, AgentToolCallPayload, EventEnvelope, EventPayload, EventSource,
    EvidenceCreatedPayload, ExecutionCompletedPayload, ExecutionError, ExecutionFailedPayload,
    ExecutionProgressPayload, ExecutionStartedPayload, PlatformEvent, PolicyDecision, ProgressKind,
    SourceType, StreamKind, ToolOutcome,
};
use wb_domain::ids::{
    AgentExecutionId, EventId, NodeId, OrganizationId, ProjectId, StreamId, WorkerId,
    WorkflowRunId, WorkflowTaskId, WorkspaceId,
};
use wb_domain::policy::PolicySnapshot;
use wb_domain::redact::Redactor;
use wb_domain::values::{AgentFrameworkId, CredentialMode};
use wb_proto::Message as _;
use wb_proto::convert::event_to_proto;
use wb_proto::pb;

use super::journal::{self, Entry, Journal, Record};
use super::{Copier, Parts, Shared, Sink, Space, attempt, lock, tree};
use crate::adapters::Adapter;
use crate::config::ImageId;
use crate::container::{Launch as Launched, Leftover, Name, Socket, State};
use crate::evidence::Refused;
use crate::grants::Source;
use crate::identity::Kind;
use crate::identity::testing::TempDir;
use crate::limits::Cgroups;
use crate::sandbox::Launch;
use crate::spool::{Spool, WorkerStream};
use crate::workspace::Deny;

pub const NODE: Uuid = Uuid::from_u128(1);
/// The submitter of every command here, and the owner of the node of `Options::default()`.
pub const OWNER: Uuid = Uuid::from_u128(7);
pub const FRAMEWORK: &str = "test-agent";
/// The clock of the pure tests; `handle` uses the real one, which is far before it.
pub const NOW: i64 = 3_000_000_000;
/// The ids that the perl worker replaces by the ones of its `Start`.
const WORKER_PLACEHOLDER: Uuid = Uuid::from_u128(0xaaaaaaaa_aaaa_4aaa_8aaa_aaaaaaaaaaaa);
const STREAM_PLACEHOLDER: Uuid = Uuid::from_u128(0xbbbbbbbb_bbbb_4bbb_8bbb_bbbbbbbbbbbb);

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

pub fn child(n: u128) -> Uuid {
    id(0xc000 + n)
}

pub fn health() -> AdapterHealth {
    serde_json::from_value(json!({
        "frameworkId": FRAMEWORK,
        "implementation": "acp",
        "status": "healthy",
        "protocol": "cli-stream-json",
        "credentialModes": ["cli-login"],
        "capabilities": [],
        "checkedAt": "2026-12-24T00:00:00.000000Z",
        "repoConfigPaths": ["AGENTS.md"],
    }))
    .unwrap()
}

/// What a test changes in the command of execution `n`.
#[derive(Clone)]
pub struct Order {
    pub deny: Vec<String>,
    pub read_only: Vec<String>,
    /// One limit of the policy with another value, by its name there.
    pub limit: Option<(&'static str, u64)>,
    pub wall_clock_seconds: u64,
    pub max_events: u64,
    pub grace_ms: u64,
    pub kill_grace_ms: u64,
    pub prompt: String,
    pub isolation: &'static str,
}

impl Default for Order {
    fn default() -> Order {
        Order {
            deny: Vec::new(),
            read_only: Vec::new(),
            limit: None,
            wall_clock_seconds: 120,
            max_events: 100_000,
            grace_ms: 100,
            kill_grace_ms: 3000,
            prompt: "test".to_owned(),
            isolation: "process",
        }
    }
}

pub fn command(n: u128) -> pb::Command {
    order(n, &Order::default())
}

pub fn command_denying(n: u128, path: &str) -> pb::Command {
    let deny = vec![path.to_owned()];
    order(
        n,
        &Order {
            deny,
            ..Order::default()
        },
    )
}

pub fn order(n: u128, o: &Order) -> pb::Command {
    let execution = id(0x1000 + n);
    let snapshot = snapshot(execution, o);
    let mut command = pb::Command {
        command_id: id(0x2000 + n).to_string(),
        command_type: pb::CommandType::DispatchTask.into(),
        idempotency_key: format!("key-{n}"),
        node_id: NODE.to_string(),
        execution_id: Some(execution.to_string()),
        fence: Some(1),
        authorization: Some(pb::CommandAuthorization {
            actor: Some(pb::Actor {
                r#type: "user".to_owned(),
                id: id(7).to_string(),
            }),
            ..Default::default()
        }),
        correlation_id: id(5).to_string(),
        payload: Some(pb::command::Payload::DispatchTask(
            pb::DispatchTaskPayload {
                input: Some(pb::AgentExecutionInput {
                    execution_id: execution.to_string(),
                    task_id: id(6).to_string(),
                    agent_definition_id: id(8).to_string(),
                    prompt: o.prompt.clone(),
                    attempt: 1,
                    fence: 1,
                    policy_snapshot_id: snapshot.id.to_string(),
                    credential_mode: "cli-login".to_owned(),
                    agent_definition: Some(pb::AgentDefinitionSpec {
                        version: 1,
                        framework_id: FRAMEWORK.to_owned(),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                policy_snapshot: snapshot.to_json(),
                policy_snapshot_hash: snapshot.hash.clone(),
                workspace: Some(pb::WorkspaceDescriptor {
                    repo_path: Some("/repo".to_owned()),
                    ..Default::default()
                }),
                lease_ms: 100,
                grace_ms: o.grace_ms,
                kill_grace_ms: o.kill_grace_ms,
                credential_injection: "relay".to_owned(),
                organization_id: id(2).to_string(),
                workspace_id: id(3).to_string(),
                project_id: id(4).to_string(),
                ..Default::default()
            },
        )),
        ..Default::default()
    };
    command.issued_at.get_or_insert_default().seconds = NOW;
    command.deadline.get_or_insert_default().seconds = NOW + 3600;
    command
}

pub fn snapshot(execution: Uuid, o: &Order) -> PolicySnapshot {
    let mut document = json!({
        "schemaVersion": 1,
        "id": id(9),
        "agentExecutionId": execution,
        "createdAt": "2026-12-24T00:00:00.000000Z",
        "hash": format!("sha256:{}", "0".repeat(64)),
        "sources": [{"scope": "org", "id": id(2), "version": 1}],
        "submitterUserId": OWNER,
        "isolation": o.isolation,
        "credential": {"mode": "cli-login", "provider": "anthropic"},
        "filesystem": {"workspace": "rw", "readOnly": o.read_only, "deny": o.deny,
                       "repoAgentConfig": "ignore"},
        "network": {"allow": [], "allowIpLiterals": false, "allowPrivateRanges": false,
                    "allowPlainHttp": false},
        "shell": {"mode": "deny", "allow": [], "approvalTimeoutSeconds": 900},
        "tools": {"allow": [], "deny": [], "mcpServers": []},
        "secrets": [],
        "subagents": {"allowed": true, "maxDepth": 1},
        "limits": {
            "wallClockSeconds": o.wall_clock_seconds, "toolCallTimeoutSeconds": 300,
            "memoryMb": 4096, "maxProcesses": 256, "cpuCores": 2, "maxFileBytes": 1048576,
            "maxEventBytes": 52428800, "maxEvents": o.max_events,
            "maxArtifactBytes": 1048576, "maxPolicyDenials": 20
        }
    });
    if let Some((name, value)) = o.limit {
        document["limits"][name] = value.into();
    }
    let mut snapshot = PolicySnapshot::from_json(document.to_string().as_bytes()).unwrap();
    snapshot.hash = snapshot.compute_hash();
    snapshot
}

/// The line that `admit` writes for `command(n)`, with the ids a worker is given.
pub fn entry(n: u128) -> Entry {
    Entry {
        accepted: true,
        node: NODE,
        command: id(0x2000 + n),
        execution: id(0x1000 + n),
        fence: 1,
        attempt: 1,
        deadline: NOW + 3600,
        organization: id(2),
        workspace: id(3),
        project: id(4),
        correlation: id(5),
        task: id(6),
        worker: WORKER_PLACEHOLDER,
        stream: STREAM_PLACEHOLDER,
        event: id(0x3000 + n),
    }
}

/// Correct events of a worker, numbered from 1.
pub struct Events {
    pub entry: Entry,
    pub next: u64,
}

impl Events {
    pub fn new() -> Events {
        Events {
            entry: entry(1),
            next: 1,
        }
    }

    pub fn parent(&self) -> Uuid {
        self.entry.execution
    }

    fn event(&mut self, execution: Uuid, payload: EventPayload) -> pb::PlatformEvent {
        let e = &self.entry;
        let agent = matches!(
            payload,
            EventPayload::AgentToolCall(_)
                | EventPayload::AgentDelegated(_)
                | EventPayload::ExecutionProgress(_)
        );
        let (kind, source) = if agent {
            (SourceType::Agent, execution)
        } else {
            (SourceType::Worker, e.worker)
        };
        let envelope = EventEnvelope {
            event_id: EventId::from_uuid(Uuid::now_v7()),
            event_type: payload.event_type(),
            schema_version: 1,
            organization_id: OrganizationId::from_uuid(e.organization),
            workspace_id: Some(WorkspaceId::from_uuid(e.workspace)),
            project_id: Some(ProjectId::from_uuid(e.project)),
            workflow_run_id: Some(WorkflowRunId::from_uuid(e.correlation)),
            task_id: Some(WorkflowTaskId::from_uuid(e.task)),
            execution_id: Some(AgentExecutionId::from_uuid(execution)),
            node_id: Some(NodeId::from_uuid(e.node)),
            worker_id: Some(WorkerId::from_uuid(e.worker)),
            stream_id: StreamId::from_uuid(e.stream),
            sequence: self.next,
            fence: Some(e.fence),
            occurred_at: time::OffsetDateTime::UNIX_EPOCH,
            recorded_at: None,
            source: EventSource {
                kind,
                id: source.to_string(),
            },
            correlation_id: e.correlation,
            causation_id: None,
        };
        self.next += 1;
        event_to_proto(&PlatformEvent::new(envelope, payload, StreamKind::Worker).unwrap())
    }

    pub fn started(&mut self) -> pb::PlatformEvent {
        let payload = EventPayload::ExecutionStarted(ExecutionStartedPayload {
            framework_id: AgentFrameworkId::parse(FRAMEWORK).unwrap(),
            adapter_version: "1".to_owned(),
            credential_mode: CredentialMode::CliLogin,
        });
        self.event(self.parent(), payload)
    }

    pub fn failed(&mut self) -> pb::PlatformEvent {
        let payload = EventPayload::ExecutionFailed(ExecutionFailedPayload {
            error: ExecutionError {
                code: "agent.failed".to_owned(),
                message: "m".to_owned(),
            },
            worker_spawned: None,
            final_worker_seq: None,
            exit_code: None,
            signal: None,
            reason: None,
        });
        self.event(self.parent(), payload)
    }

    pub fn completed(&mut self, output: Value) -> pb::PlatformEvent {
        let payload = EventPayload::ExecutionCompleted(ExecutionCompletedPayload {
            output,
            usage: None,
        });
        self.event(self.parent(), payload)
    }

    pub fn progress(&mut self) -> pb::PlatformEvent {
        let payload = EventPayload::ExecutionProgress(ExecutionProgressPayload {
            kind: ProgressKind::Turn,
            turns: Some(1),
            input_tokens: None,
            output_tokens: None,
            tool_calls: None,
            host: None,
            port: None,
            denials: None,
        });
        self.event(self.parent(), payload)
    }

    pub fn tool_call(&mut self, execution: Uuid, arguments: &str) -> pb::PlatformEvent {
        let payload = EventPayload::AgentToolCall(AgentToolCallPayload {
            tool_name: "fs.read".to_owned(),
            arguments_excerpt: arguments.to_owned(),
            result_excerpt: "ok".to_owned(),
            truncated: false,
            original_bytes: None,
            policy_decision: PolicyDecision::Allowed,
            outcome: ToolOutcome::Completed,
            duration_ms: 1,
        });
        self.event(execution, payload)
    }

    pub fn delegated(&mut self, child: Uuid) -> pb::PlatformEvent {
        let payload = EventPayload::AgentDelegated(AgentDelegatedPayload {
            child_execution_id: AgentExecutionId::from_uuid(child),
            parent_execution_id: AgentExecutionId::from_uuid(self.parent()),
            purpose: "p".to_owned(),
            subagent_name: None,
            delegation_ref: None,
        });
        self.event(self.parent(), payload)
    }

    pub fn evidence(&mut self, path: &str, content: &str) -> pb::PlatformEvent {
        let sha256 = Sha256::digest(content)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        self.evidence_of(path, &sha256, content.len() as u64)
    }

    pub fn evidence_of(&mut self, path: &str, sha256: &str, size: u64) -> pb::PlatformEvent {
        let payload = EventPayload::EvidenceCreated(EvidenceCreatedPayload {
            logical_path: path.to_owned(),
            sha256: sha256.to_owned(),
            size_bytes: size,
            media_type: "text/plain".to_owned(),
        });
        self.event(self.parent(), payload)
    }
}

/// The events as the worker writes them on stdout.
pub fn frames(events: &[pb::PlatformEvent]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for event in events {
        let body = pb::WorkerIpc {
            frame: Some(pb::worker_ipc::Frame::Event(event.clone())),
        }
        .encode_to_vec();
        bytes.extend((body.len() as u32).to_be_bytes());
        bytes.extend(body);
    }
    bytes
}

/// What the stand-ins do, and what was asked of them. Isolation is skipped unless a test says
/// otherwise: part B accepts nothing else.
pub struct Stand {
    pub may_skip: AtomicBool,
    pub no_targets: AtomicBool,
    /// Each write of a worker stream takes 100 ms.
    pub slow_write: AtomicBool,
    /// The sweep of `work/` does not return.
    pub sweep_hangs: AtomicBool,
    /// `copy_repo` waits until it is stopped.
    pub slow_copy: AtomicBool,
    /// `copy_repo` meets another name of a denied file.
    pub second_name: AtomicBool,
    /// The field with which the consent refuses; `None`: it asks for nothing.
    pub consent: Mutex<Option<&'static str>>,
    /// With a home folder here the real consent is asked, over the `grants.toml` of the node.
    pub home: Mutex<Option<PathBuf>>,
    /// The disk is full from here on: every write of a worker stream fails after its worker died,
    /// and before that from this number on.
    pub full_after: OnceLock<u64>,
    /// Logical path and the answer of `collect`. `"stopped"` waits for the stop, once.
    pub refuse: Mutex<BTreeMap<String, &'static str>>,
    pub log: Mutex<Vec<String>>,
    /// This many tree kills fail, and then this many kills of the worker alone.
    pub tree_fails: AtomicU32,
    pub child_fails: AtomicU32,
    /// The `out/` of every tree kill.
    pub kills: Mutex<Vec<PathBuf>>,
    /// This many writes of a record find no room.
    pub full_records: AtomicU32,
    /// Runs before each write of a record.
    pub on_record: Mutex<Option<Box<dyn FnMut() + Send>>>,
    /// Runs when a verdict asks for the adapter of a command.
    pub on_adapter: Mutex<Option<Box<dyn Fn() + Send>>>,
    /// Runs when the grants have been asked, before admission goes on.
    pub after_consent: Mutex<Option<Box<dyn Fn() + Send>>>,
    /// The process table is not read while this is set.
    pub table_hangs: AtomicBool,
    /// The program that is started as the launcher; `None`: the worker is started directly.
    pub launcher: Mutex<Option<PathBuf>>,
    pub proven: AtomicBool,
    /// The reason of each withdrawal.
    pub withdrawn: Mutex<Vec<&'static str>>,
    /// The step with which the launcher's check refuses.
    pub takes: Mutex<Option<&'static str>>,
    /// A subtree and a process list in folders; unset: there is none.
    pub cgroups: OnceLock<Cgroups>,
    pub proc: OnceLock<PathBuf>,
    /// Runs at each file of the evidence that is copied.
    pub on_collect: Mutex<Option<Box<dyn FnMut() + Send>>>,
    /// Runs before each kill of a tree.
    pub on_kill: Mutex<Option<Box<dyn FnMut() + Send>>>,
    /// The container runtime that stands in.
    pub engine: Mutex<Engine>,
    /// Kills of a worker alone that reached it.
    pub worker_kills: AtomicU32,
    /// The limit of each deletion of a `run/` or of a leftover.
    pub runs: Mutex<Vec<Instant>>,
    /// The limit of each deletion of the folders of a stopped attempt.
    pub ends: Mutex<Vec<Instant>>,
    /// The number of ignored entries to return from `copy_repo` (default 0).
    pub ignored_entries: AtomicU64,
}

impl Default for Stand {
    fn default() -> Stand {
        Stand {
            may_skip: true.into(),
            no_targets: false.into(),
            sweep_hangs: false.into(),
            slow_copy: false.into(),
            second_name: false.into(),
            consent: Mutex::default(),
            home: Mutex::default(),
            slow_write: false.into(),
            full_after: OnceLock::new(),
            refuse: Mutex::default(),
            log: Mutex::default(),
            tree_fails: 0.into(),
            child_fails: 0.into(),
            kills: Mutex::default(),
            full_records: 0.into(),
            on_record: Mutex::default(),
            on_adapter: Mutex::default(),
            after_consent: Mutex::default(),
            table_hangs: false.into(),
            launcher: Mutex::default(),
            proven: false.into(),
            withdrawn: Mutex::default(),
            takes: Mutex::default(),
            cgroups: OnceLock::new(),
            proc: OnceLock::new(),
            on_kill: Mutex::default(),
            on_collect: Mutex::default(),
            engine: Mutex::default(),
            worker_kills: 0.into(),
            runs: Mutex::default(),
            ends: Mutex::default(),
            ignored_entries: 0.into(),
        }
    }
}

/// The socket in `daemon.toml` of the node, and the image of its adapter.
pub fn socket(path: &str) -> Socket {
    Socket {
        path: path.into(),
        accept_rootful: false,
    }
}

pub fn image() -> ImageId {
    ImageId::parse(&format!("sha256:{}", "1".repeat(64))).unwrap()
}

/// What the container runtime answers, and what was asked of it.
#[derive(Default)]
pub struct Engine {
    /// `[container]`; `None`: no runtime is configured.
    pub runtime: Option<Socket>,
    /// The adapter is configured with this image, and its probe has passed.
    pub image: Option<ImageId>,
    /// The `readOnlyHomeFiles` of the adapter of the image.
    pub home_files: Vec<String>,
    /// The state of the container of every name; after a removal it is gone.
    pub state: Option<State>,
    /// What a kill makes of a running container; `None`: the kill changes nothing.
    pub killed: Option<State>,
    /// No call gets an answer.
    pub silent: bool,
    /// The node label of every container; `None`: that of whoever asks.
    pub label: Option<Uuid>,
    /// So many removals fail.
    pub remove_fails: u32,
    /// Held by a test: a call for a state hangs meanwhile.
    pub gate: Arc<Mutex<()>>,
    /// Every call: what, the socket and the name.
    pub calls: Vec<String>,
    pub leftovers: Vec<Leftover>,
    /// What each launcher mode was started with.
    pub launched: Vec<Launched>,
}

impl Engine {
    /// A container of another node is an error, never "gone".
    fn of(&self, node: Uuid) -> io::Result<()> {
        match self.label.is_some_and(|label| label != node) {
            true => Err(io::Error::other(
                "a container without the label of this node",
            )),
            false => Ok(()),
        }
    }

    fn call(&mut self, what: &str, at: &Socket, name: &str) -> io::Result<()> {
        self.calls
            .push(format!("{what} {} {name}", at.path.display()));
        match self.silent {
            true => Err(io::ErrorKind::TimedOut.into()),
            false => Ok(()),
        }
    }
}

struct Fake(Arc<Stand>);

/// One of the failures that are still to come.
fn fails(left: &AtomicU32) -> bool {
    // Of one thread at a time: no race between the two.
    let any = left.load(Ordering::SeqCst) > 0;
    if any {
        left.fetch_sub(1, Ordering::SeqCst);
    }
    any
}

impl Parts for Fake {
    fn checked(&self) -> bool {
        true
    }

    fn adapter(&self, framework: &AgentFrameworkId) -> Option<Adapter> {
        if let Some(hook) = lock(&self.0.on_adapter).as_ref() {
            hook();
        }
        // With an image the adapter has no program (WB-010 part D, 1.7).
        (framework.as_str() == FRAMEWORK && lock(&self.0.engine).image.is_none()).then(|| Adapter {
            health: health(),
            image: None,
        })
    }

    fn variables(&self) -> Vec<(String, PathBuf)> {
        vec![("WB_ADAPTER_TEST_AGENT_BINARY".into(), "/bin/agent".into())]
    }

    fn workspace(&self, work: &Path, name: &str) -> io::Result<Box<dyn Space>> {
        let dir = work.join(name);
        fs::create_dir_all(work)?;
        fs::create_dir(&dir)?;
        for sub in ["repo", "home", "tmp", "out", "run"] {
            fs::create_dir(dir.join(sub))?;
        }
        Ok(Box::new(Folder(dir, Arc::clone(&self.0))))
    }

    fn delete_leftover(&self, work: &Path, name: &OsStr, until: Instant) -> io::Result<()> {
        lock(&self.0.runs).push(until);
        let name = name.to_str().unwrap();
        lock(&self.0.log).push(format!("enter {name}"));
        while self.0.sweep_hangs.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(10));
        }
        lock(&self.0.log).push(format!("sweep {name}"));
        // A folder that takes all the time of its pass.
        if lock(&self.0.refuse).contains_key(name) {
            thread::sleep(until.saturating_duration_since(Instant::now()));
            return Err(io::ErrorKind::TimedOut.into());
        }
        // As the real one: a folder that is gone is deleted.
        match fs::remove_dir_all(work.join(name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    fn delete_run_of(&self, work: &Path, name: &str, until: Instant) -> io::Result<()> {
        lock(&self.0.runs).push(until);
        // A `run/` that takes all the time it gets.
        if lock(&self.0.refuse).contains_key(&format!("run {name}")) {
            thread::sleep(until.saturating_duration_since(Instant::now()));
            return Err(io::ErrorKind::TimedOut.into());
        }
        match fs::remove_dir_all(work.join(name).join("run")) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    fn delete_parts(&self, artifacts: &Path, execution: Uuid) -> io::Result<()> {
        lock(&self.0.log).push(format!("delete parts {execution}"));
        crate::evidence::delete_parts(artifacts, execution)
    }

    fn stream(
        &self,
        spool: &Mutex<Spool>,
        stream: Uuid,
        worker: Uuid,
    ) -> io::Result<Box<dyn Sink>> {
        let real = WorkerStream::create(spool, stream, worker)?;
        Ok(Box::new(Full(real, Arc::clone(&self.0))))
    }

    fn may_skip(&self, _: &Path) -> bool {
        self.0.may_skip.load(Ordering::SeqCst)
    }

    fn targets(&self, attempt: &Path) -> Option<(PathBuf, SocketAddr)> {
        (!self.0.no_targets.load(Ordering::SeqCst))
            .then(|| (attempt.join("none/target"), "127.0.0.1:9".parse().unwrap()))
    }

    fn consent(
        &self,
        data: &Path,
        project: Uuid,
        snapshot: &PolicySnapshot,
        repo: Option<&Path>,
    ) -> Result<Option<Source>, &'static str> {
        if let Some(home) = &*lock(&self.0.home) {
            let env = |name: &str| (name == "HOME").then(|| home.into());
            let answer = crate::grants::check(data, &env, project, snapshot, repo, None);
            if let Some(hook) = lock(&self.0.after_consent).as_ref() {
                hook();
            }
            return answer;
        }
        match *lock(&self.0.consent) {
            None => Ok(None),
            Some(field) => Err(field),
        }
    }

    fn launcher(&self) -> Option<PathBuf> {
        lock(&self.0.launcher).clone()
    }

    fn proven(&self) -> bool {
        self.0.proven.load(Ordering::SeqCst)
    }

    fn withdraw(&self, reason: &'static str) {
        lock(&self.0.withdrawn).push(reason);
    }

    fn takes(&self, _: &Launch, _: &Path) -> Result<(), &'static str> {
        lock(&self.0.takes).map_or(Ok(()), Err)
    }

    fn cgroups(&self) -> Option<&Cgroups> {
        self.0.cgroups.get()
    }

    fn proc(&self) -> Option<&Path> {
        self.0.proc.get().map(PathBuf::as_path)
    }

    fn table(&self, worker: Uuid) -> tree::Table {
        let stand = Arc::clone(&self.0);
        tree::Table::new(Arc::new(move |out| {
            while stand.table_hangs.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(10));
            }
            tree::read(out, worker)
        }))
    }

    fn kill(
        &self,
        table: &mut tree::Table,
        out: &Path,
        worker: Option<&tree::Worker>,
        roots: &mut tree::Roots,
    ) -> bool {
        lock(&self.0.kills).push(out.to_owned());
        if let Some(hook) = lock(&self.0.on_kill).as_mut() {
            hook();
        }
        !fails(&self.0.tree_fails) && tree::kill(table, out, worker, roots)
    }

    fn kill_worker(&self, child: &mut Child) {
        if !fails(&self.0.child_fails) {
            let _ = child.kill();
            self.0.worker_kills.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn runtime(&self) -> Option<Socket> {
        lock(&self.0.engine).runtime.clone()
    }

    fn contained(&self) -> bool {
        lock(&self.0.engine).image.is_some()
    }

    fn image(&self, framework: &AgentFrameworkId) -> Option<Adapter> {
        let engine = lock(&self.0.engine);
        let mut health = health();
        health.read_only_home_files.clone_from(&engine.home_files);
        let image = engine.image.clone()?;
        (framework.as_str() == FRAMEWORK).then_some(Adapter {
            health,
            image: Some(image),
        })
    }

    fn withdraw_contained(&self, reason: &'static str) {
        lock(&self.0.withdrawn).push(format!("container {reason}").leak());
    }

    fn contain(&self, launch: &Launched, daemon: &Path) -> Command {
        lock(&self.0.engine).launched.push(launch.clone());
        launch.command(daemon)
    }

    fn state(&self, at: &Socket, node: Uuid, name: &Name) -> io::Result<State> {
        let gate = Arc::clone(&lock(&self.0.engine).gate);
        drop(lock(&gate));
        lock(&self.0.log).push("engine state".into());
        let mut engine = lock(&self.0.engine);
        engine.call("state", at, &format!("{name:?}"))?;
        engine.of(node)?;
        Ok(engine.state.unwrap_or(State::Gone))
    }

    fn kill_container(&self, at: &Socket, node: Uuid, name: &Name) -> io::Result<()> {
        let mut engine = lock(&self.0.engine);
        engine.call("kill", at, &format!("{name:?}"))?;
        engine.of(node)?;
        if let Some(killed) = engine.killed {
            engine.state = Some(killed);
        }
        Ok(())
    }

    fn remove_container(&self, at: &Socket, node: Uuid, name: &Name) -> io::Result<()> {
        lock(&self.0.log).push("engine remove".into());
        let mut engine = lock(&self.0.engine);
        engine.call("remove", at, &format!("{name:?}"))?;
        engine.of(node)?;
        if engine.remove_fails > 0 {
            engine.remove_fails -= 1;
            return Err(io::Error::other("the removal failed"));
        }
        engine.state = None;
        Ok(())
    }

    fn containers(&self, at: &Socket, _: Uuid) -> io::Result<Vec<Leftover>> {
        let mut engine = lock(&self.0.engine);
        engine.call("list", at, "")?;
        Ok(engine.leftovers.clone())
    }

    fn write_record(&self, data: &Path, worker: Uuid, record: &Record) -> io::Result<()> {
        if fails(&self.0.full_records) {
            return Err(io::ErrorKind::StorageFull.into());
        }
        if let Some(hook) = lock(&self.0.on_record).as_mut() {
            hook();
        }
        journal::write_record(data, worker, record)
    }
}

struct Full(WorkerStream, Arc<Stand>);

impl Full {
    fn slow(&self) {
        lock(&self.1.log).push("write".into());
        if self.1.slow_write.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Sink for Full {
    fn append(&mut self, events: &[pb::PlatformEvent]) -> io::Result<()> {
        self.slow();
        let last = events.last().map_or(0, |e| e.sequence);
        if self.1.full_after.get().is_some_and(|after| last > *after) {
            return Err(io::ErrorKind::StorageFull.into());
        }
        self.0.append(events)
    }

    fn append_rest(&mut self, events: &[pb::PlatformEvent]) -> io::Result<()> {
        self.slow();
        if self.1.full_after.get().is_some() {
            return Err(io::ErrorKind::StorageFull.into());
        }
        self.0.append_rest(events)
    }

    fn last(&self) -> u64 {
        self.0.last()
    }
}

struct Folder(PathBuf, Arc<Stand>);

impl Space for Folder {
    fn copy_repo(
        &self,
        source: &Path,
        held: Option<OwnedFd>,
        _: &Deny,
        _: &dyn Fn(&str),
        stopped: &dyn Fn() -> bool,
    ) -> io::Result<u64> {
        if held.is_some() {
            lock(&self.1.log).push(format!("copy held {}", source.display()));
        }
        while self.1.slow_copy.load(Ordering::SeqCst) {
            if stopped() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            thread::sleep(Duration::from_millis(10));
        }
        if self.1.second_name.load(Ordering::SeqCst) {
            return Err(crate::workspace::second_name());
        }
        Ok(self.1.ignored_entries.load(Ordering::SeqCst))
    }

    fn move_config(&self, names: &[String]) -> io::Result<()> {
        lock(&self.1.log).push(format!("move {}", names.join(",")));
        Ok(())
    }

    fn evidence(&self, _: &Path, _: Uuid, _: Arc<Redactor>, _: u64) -> io::Result<Box<dyn Copier>> {
        Ok(Box::new(Folder(self.0.clone(), Arc::clone(&self.1))))
    }

    fn home_files(&self, files: &[PathBuf]) -> io::Result<()> {
        lock(&self.1.log).push(format!("home {files:?}"));
        Ok(())
    }

    fn delete_run(&self, until: Instant) -> io::Result<()> {
        lock(&self.1.log).push("delete run".into());
        lock(&self.1.ends).push(until);
        // As the real one: all four are tried, and the first error comes last.
        let mut first = None;
        for folder in ["run", "home", "tmp", "out"] {
            if let Err(e) = fs::remove_dir_all(self.0.join(folder)) {
                first.get_or_insert(e);
            }
        }
        first.map_or(Ok(()), Err)
    }

    fn delete(self: Box<Self>) -> io::Result<()> {
        lock(&self.1.log).push("delete".into());
        if lock(&self.1.refuse).contains_key("delete") {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        fs::remove_dir_all(&self.0)
    }
}

impl Copier for Folder {
    fn collect(
        &mut self,
        declared: &EvidenceCreatedPayload,
        stopped: &dyn Fn() -> bool,
    ) -> Result<(), Refused> {
        let path = &declared.logical_path;
        lock(&self.1.log).push(format!("collect {path}"));
        if let Some(hook) = lock(&self.1.on_collect).as_mut() {
            hook();
        }
        let answer = lock(&self.1.refuse).get(path.as_str()).copied();
        match answer {
            Some("stopped") => {
                let until = Instant::now() + Duration::from_secs(20);
                while !stopped() {
                    assert!(Instant::now() < until, "the copy is not stopped");
                    thread::sleep(Duration::from_millis(10));
                }
                lock(&self.1.refuse).remove(path.as_str());
                Err(Refused::Stopped)
            }
            Some("full") => Err(Refused::Disk(io::ErrorKind::StorageFull.into())),
            Some(_) => Err(Refused::Changed),
            None => Ok(()),
        }
    }
}

/// The start of every worker script. `$dir` is the folder of the test.
const PERL: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
# A test process that is ended leaves its workers: none lives for ever.
alarm 300;
binmode STDIN;
binmode STDOUT;
my ($worker, $stream);
sub out {
    my $bytes = shift;
    while (length $bytes) {
        my $n = syswrite STDOUT, $bytes;
        exit 20 unless $n;
        substr($bytes, 0, $n, '');
    }
}
sub varint {
    my $v = shift;
    my $o = '';
    while ($v > 127) { $o .= chr(($v & 127) | 128); $v >>= 7 }
    return $o . chr($v);
}
sub hello {
    my $pid = shift // $$;
    my $h = "\x08\x01\x18" . varint($pid);
    my $f = "\x0a" . varint(length $h) . $h;
    out(pack('N', length $f) . $f);
}
sub frame {
    my ($length, $body);
    (read(STDIN, $length, 4) || 0) == 4 or exit 20;
    read(STDIN, $body, unpack('N', $length));
    return $body;
}
sub start {
    my $body = frame();
    ($worker) = $body =~ /\x12\x24([0-9a-f-]{36})/;
    ($stream) = $body =~ /\x1a\x24([0-9a-f-]{36})/;
    return $body;
}
sub slurp {
    open my $f, '<:raw', $_[0] or die "$_[0]";
    local $/;
    return scalar <$f>;
}
sub spit {
    open my $f, '>:raw', $_[0] or die "$_[0]";
    print $f $_[1];
    close $f;
}
sub events {
    my $all = slurp("$dir/$_[0]");
    $all =~ s/aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa/$worker/g;
    $all =~ s/bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb/$stream/g;
    out($all);
}
"#;

/// A node with a real spool, the stand-ins and a worker script.
pub struct Node {
    pub tmp: TempDir,
    pub shared: Arc<Shared>,
    pub stand: Arc<Stand>,
    pub spool: Arc<Mutex<Spool>>,
    /// The daemon stream of an earlier boot, and the number of its last event.
    pub old: (Uuid, u64),
}

pub struct Options {
    pub cap: u64,
    /// Bytes that an earlier boot left unsent.
    pub old_bytes: u64,
    pub max_workers: u32,
    pub timing: attempt::Timing,
    /// A data directory with a short path, for a worker that uses the proxy's socket.
    pub short: bool,
    pub kind: Kind,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            cap: 1 << 26,
            old_bytes: 0,
            max_workers: 1,
            timing: attempt::Timing::default(),
            short: false,
            kind: Kind::Personal(OWNER),
        }
    }
}

impl Node {
    pub fn new() -> Node {
        Node::with(Options::default())
    }

    pub fn with(options: Options) -> Node {
        let tmp = if options.short {
            TempDir::short()
        } else {
            TempDir::new()
        };
        let mut old = (Uuid::nil(), 0);
        if options.old_bytes > 0 {
            let earlier = open_spool(tmp.path(), id(1), options.cap);
            let filler = pb::PlatformEvent {
                event_id: "x".repeat(10_000),
                ..Default::default()
            };
            let count = options.old_bytes / (filler.encoded_len() as u64 + 30);
            let mut earlier = lock(&earlier);
            earlier.append(vec![filler; count as usize]).unwrap();
            old = (earlier.own(), count);
        }
        let spool = open_spool(tmp.path(), id(0xb007), options.cap);
        let stand = Arc::new(Stand::default());
        let shared = shared(tmp.path(), &spool, &stand, &options);
        Node {
            tmp,
            shared,
            stand,
            spool,
            old,
        }
    }

    /// What another daemon process finds in this directory.
    pub fn restarted(&self) -> Arc<Shared> {
        self.restarted_with(&Options::default())
    }

    pub fn restarted_with(&self, options: &Options) -> Arc<Shared> {
        let spool = open_spool(self.tmp.path(), Uuid::now_v7(), 1 << 26);
        shared(self.tmp.path(), &spool, &self.stand, options)
    }

    /// The worker of the next starts: `body` after the helpers of `PERL`.
    pub fn worker(&self, body: &str) {
        let dir = self.tmp.path().to_str().unwrap();
        let script = PERL.replacen(
            "binmode STDIN;",
            &format!("our $dir = '{dir}';\nbinmode STDIN;"),
            1,
        );
        let path = self.tmp.path().join("worker");
        crate::adapters::testing::program(&path, &format!("{script}{body}\n"));
    }

    pub fn file(&self, name: &str, bytes: &[u8]) {
        fs::write(self.tmp.path().join(name), bytes).unwrap();
    }

    pub fn dispatch(&self, command: pb::Command) {
        self.shared.handle(command);
    }

    /// Waits for `done`, as every wait of a test does: no wait is without a limit. The limit
    /// guards against a hang, so no busy machine reaches it, and the failure says what the daemon
    /// wrote until then.
    pub fn until(&self, what: &str, done: impl Fn() -> bool) {
        let limit = Instant::now() + Duration::from_secs(60);
        while !done() {
            if Instant::now() >= limit {
                let mut events = self.daemon_events();
                events.retain(|e| e.payload.is_some());
                panic!(
                    "waited for {what}: told {:?}, states {:?}",
                    told(&events),
                    self.states()
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Waits until no attempt thread runs.
    pub fn wait(&self) {
        self.until("the end of the attempts", || {
            lock(&self.shared.slots).threads == 0
        });
    }

    pub fn daemon_events(&self) -> Vec<pb::PlatformEvent> {
        daemon_events(self.tmp.path())
    }

    /// The events of the only worker stream.
    pub fn worker_events(&self) -> Vec<pb::PlatformEvent> {
        streams(self.tmp.path(), true)
    }

    /// The types of the daemon events, as short words.
    pub fn told(&self) -> Vec<String> {
        told(&self.daemon_events())
    }

    pub fn log(&self) -> Vec<Value> {
        fs::read_to_string(self.tmp.path().join("commands.log"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    pub fn states(&self) -> Vec<String> {
        self.log()
            .iter()
            .map(|l| l["state"].as_str().unwrap().to_owned())
            .collect()
    }
}

pub fn open_spool(data: &Path, boot: Uuid, cap: u64) -> Arc<Mutex<Spool>> {
    let (spool, _) = Spool::open(data, NODE, boot, cap).unwrap();
    Arc::new(Mutex::new(spool))
}

pub fn shared(
    data: &Path,
    spool: &Arc<Mutex<Spool>>,
    stand: &Arc<Stand>,
    options: &Options,
) -> Arc<Shared> {
    Arc::new(Shared {
        data: data.to_owned(),
        node_id: NODE,
        kind: options.kind,
        boot_id: id(0xb007),
        max_workers: options.max_workers,
        worker: data.join("worker"),
        gauge: lock(spool).gauge(),
        spool: Arc::clone(spool),
        parts: Box::new(Fake(Arc::clone(stand))),
        redactor: Arc::new(Redactor::new(None)),
        journal: Mutex::new(Journal::open(data).unwrap()),
        machine_boot: super::tree::machine_boot(),
        timing: options.timing,
        stop: OnceLock::new(),
        slots: Mutex::default(),
        idle: Condvar::new(),
        dead: Mutex::default(),
        wake: Condvar::new(),
        passing: Mutex::default(),
        unconfirmed: Mutex::default(),
    })
}

/// Every record of the daemon streams, or of the worker streams, in the order of each stream.
fn streams(data: &Path, worker: bool) -> Vec<pb::PlatformEvent> {
    let mut events = Vec::new();
    let Ok(spool) = fs::read_dir(data.join("spool")) else {
        return events;
    };
    // A stream that is being made has no UUID for a name yet, and is renamed while it is read.
    let mut dirs: Vec<PathBuf> = spool
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let name = p.file_name().and_then(OsStr::to_str);
            name.is_some_and(|n| Uuid::parse_str(n).is_ok())
        })
        .collect();
    dirs.sort();
    for dir in dirs.into_iter().filter(|d| d.is_dir()) {
        if dir.join("meta").exists() != worker {
            continue;
        }
        let mut files: Vec<PathBuf> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().is_some_and(|n| n != "meta"))
            .collect();
        files.sort();
        for file in files {
            let bytes = fs::read(file).unwrap();
            let mut rest = &bytes[..];
            while let Some((head, tail)) = rest.split_first_chunk::<8>() {
                let length = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
                let Some((record, tail)) = tail.split_at_checked(length) else {
                    break;
                };
                events.push(pb::PlatformEvent::decode(record).unwrap());
                rest = tail;
            }
        }
    }
    events
}

pub fn daemon_events(data: &Path) -> Vec<pb::PlatformEvent> {
    streams(data, false)
}

/// `EXECUTION_FAILED` with code, reason and whether a worker may have run.
pub fn told(events: &[pb::PlatformEvent]) -> Vec<String> {
    use pb::platform_event::Payload as P;
    events
        .iter()
        .map(|e| match e.payload.as_ref().unwrap() {
            P::TaskAccepted(_) => "accepted".to_owned(),
            P::TaskRejected(p) => format!("rejected {}", p.reason),
            P::WorkerStarted(_) => "started".to_owned(),
            P::WorkerExited(_) => "exited".to_owned(),
            P::ExecutionFailed(p) => format!(
                "failed {} {} {}",
                p.error.as_ref().unwrap().code,
                p.reason.as_deref().unwrap_or("-"),
                p.worker_spawned.unwrap()
            ),
            _ => "other".to_owned(),
        })
        .collect()
}

pub fn exited(events: &[pb::PlatformEvent]) -> pb::WorkerExitedPayload {
    events
        .iter()
        .find_map(|e| match &e.payload {
            Some(pb::platform_event::Payload::WorkerExited(p)) => Some(p.clone()),
            _ => None,
        })
        .expect("no WORKER_EXITED")
}
