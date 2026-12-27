//! `commands.log`, the worker records, the events of the daemon stream and the result of an attempt
//! (docs/specs/WB-010-tasks.md 10.2, 10.3, 10.6).

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use uuid::Uuid;
use wb_domain::event::{
    EventEnvelope, EventPayload, EventSource, ExecutionError, ExecutionFailedPayload,
    ExecutionProgressPayload, PlatformEvent, ProgressKind, ResourceUsage, SourceType, StreamKind,
    TaskAcceptedPayload, TaskRejectedPayload, TaskRejectedReason, UsageAttribution,
    WorkerExitedPayload, WorkerStartedPayload,
};
use wb_domain::ids::{
    AgentExecutionId, CommandId, EventId, NodeId, OrganizationId, ProjectId, StreamId, WorkerId,
    WorkflowRunId, WorkflowTaskId, WorkspaceId,
};
use wb_domain::values::IsolationProfile;
use wb_proto::convert::event_to_proto;
use wb_proto::pb;

use crate::container::Socket;
use crate::identity;

const LOG: &str = "commands.log";
const WORKERS: &str = "workers";
/// A record is a few hundred bytes.
const RECORD_MAX: u64 = 4096;

/// The line `accepted` or `rejected`: all the ids an event needs, and nothing else of the command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub accepted: bool,
    pub node: Uuid,
    pub command: Uuid,
    pub execution: Uuid,
    pub fence: u64,
    pub attempt: u64,
    /// Unix seconds.
    pub deadline: i64,
    pub organization: Uuid,
    pub workspace: Uuid,
    pub project: Uuid,
    pub correlation: Uuid,
    pub task: Uuid,
    pub worker: Uuid,
    pub stream: Uuid,
    /// The id of `TASK_ACCEPTED` or `TASK_REJECTED`.
    pub event: Uuid,
}

impl Entry {
    /// The directory of the attempt below `work/`.
    pub fn name(&self) -> String {
        format!("{}-{}", self.execution, self.fence)
    }
}

/// The line `ended`: the chosen result, written before its events.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ended {
    /// `None`: no worker was started.
    pub exited_event: Option<Uuid>,
    pub failed_event: Option<Uuid>,
    /// Unix microseconds.
    pub occurred_at: i64,
    pub duration_ms: u64,
    /// CPU time and highest memory of the worker; `None`: not measured.
    pub cpu_ms: Option<u64>,
    pub max_rss_bytes: Option<u64>,
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
    pub final_worker_seq: u64,
    /// Only after a cut.
    pub last_read_seq: Option<u64>,
    pub failure: Option<Failure>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub code: String,
    pub reason: String,
    pub worker_spawned: bool,
}

impl Failure {
    pub fn new(code: &str, reason: &str, worker_spawned: bool) -> Failure {
        Failure {
            code: code.to_owned(),
            reason: reason.to_owned(),
            worker_spawned,
        }
    }
}

/// An accepted execution that is not closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    pub entry: Entry,
    pub spawned: bool,
    /// Of the `spawned` line of a container: its runtime, if the record cannot be read.
    pub runtime: Option<Socket>,
    pub ended: Option<Ended>,
}

#[cfg(test)]
pub type Hook = Box<dyn Fn() -> io::Result<()> + Send>;

pub struct Journal {
    file: File,
    open: BTreeMap<Uuid, Open>,
    commands: HashSet<Uuid>,
    fences: HashSet<(Uuid, u64)>,
    executions: HashSet<Uuid>,
    /// Stands for a disk that fails between the write and the `fsync`.
    #[cfg(test)]
    pub before_sync: Option<Hook>,
}

impl Journal {
    /// Cuts a last line without a newline. Any other line that cannot be read is an error, because
    /// a guess could start a worker twice.
    pub fn open(data: &Path) -> io::Result<Journal> {
        let path = data.join(LOG);
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .mode(0o600)
            .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
            .open(&path)?;
        identity::sync_dir(data)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        if whole < bytes.len() {
            file.set_len(whole as u64)?;
            file.sync_all()?;
        }
        let mut journal = Journal {
            file,
            open: BTreeMap::new(),
            commands: HashSet::new(),
            fences: HashSet::new(),
            executions: HashSet::new(),
            #[cfg(test)]
            before_sync: None,
        };
        for (number, line) in bytes[..whole].split_inclusive(|b| *b == b'\n').enumerate() {
            journal.apply(line).ok_or_else(|| {
                io::Error::other(format!("{LOG}: line {} cannot be read", number + 1))
            })?;
        }
        Ok(journal)
    }

    fn apply(&mut self, line: &[u8]) -> Option<()> {
        let v: Value = serde_json::from_slice(line).ok()?;
        let command = id(&v, "commandId")?;
        match v["state"].as_str()? {
            state @ ("accepted" | "rejected") => {
                let entry = Entry {
                    accepted: state == "accepted",
                    node: id(&v, "nodeId")?,
                    command,
                    execution: id(&v, "executionId")?,
                    // An event of the daemon carries it (10.2): 0 is none.
                    fence: v["fence"]
                        .as_u64()
                        .filter(|fence| (1..=i64::MAX as u64).contains(fence))?,
                    attempt: v["attempt"].as_u64()?,
                    deadline: v["deadline"].as_i64()?,
                    organization: id(&v, "organizationId")?,
                    workspace: id(&v, "workspaceId")?,
                    project: id(&v, "projectId")?,
                    correlation: id(&v, "correlationId")?,
                    task: id(&v, "taskId")?,
                    worker: id(&v, "workerId")?,
                    stream: id(&v, "streamId")?,
                    event: id(&v, "eventId")?,
                };
                self.remember(&entry);
            }
            "spawned" => {
                let runtime = optional(&v, "runtimeSocket", |path| {
                    Some(Socket {
                        path: path.as_str()?.into(),
                        accept_rootful: v["acceptRootful"].as_bool()?,
                    })
                })?;
                let open = self.open.get_mut(&command)?;
                (open.spawned, open.runtime) = (true, runtime);
            }
            "ended" => {
                let failure = match v.get("code") {
                    None => None,
                    Some(code) => Some(Failure::new(
                        code.as_str().filter(|code| is_code(code))?,
                        Some(v["reason"].as_str().unwrap_or("")).filter(|r| is_reason(r))?,
                        v["workerSpawned"].as_bool()?,
                    )),
                };
                self.open.get_mut(&command)?.ended = Some(Ended {
                    exited_event: optional(&v, "exitedEventId", |_| id(&v, "exitedEventId"))?,
                    failed_event: optional(&v, "failedEventId", |_| id(&v, "failedEventId"))?,
                    occurred_at: v["occurredAt"].as_i64()?,
                    duration_ms: v["durationMs"].as_u64()?,
                    cpu_ms: optional(&v, "cpuMs", Value::as_u64)?,
                    max_rss_bytes: optional(&v, "maxRssBytes", Value::as_u64)?,
                    exit_code: optional(&v, "exitCode", |c| c.as_i64()?.try_into().ok())?,
                    signal: optional(&v, "signal", |s| s.as_str().map(str::to_owned))?,
                    final_worker_seq: v["finalWorkerSeq"]
                        .as_u64()
                        .filter(|last| *last <= i64::MAX as u64)?,
                    last_read_seq: optional(&v, "lastReadSeq", Value::as_u64)?,
                    failure,
                });
            }
            "closed" => {
                self.open.remove(&command)?;
            }
            _ => return None,
        }
        Some(())
    }

    fn remember(&mut self, entry: &Entry) {
        self.commands.insert(entry.command);
        self.fences.insert((entry.execution, entry.fence));
        self.executions.insert(entry.execution);
        if entry.accepted {
            let open = Open {
                entry: *entry,
                spawned: false,
                runtime: None,
                ended: None,
            };
            self.open.insert(entry.command, open);
        }
    }

    /// One line, `fsync`ed before the daemon acts. A line that fails is cut off again, so that the
    /// next one does not follow half of it; when that fails too, the daemon ends.
    fn line(&mut self, line: Value) -> io::Result<()> {
        let mut bytes = line.to_string().into_bytes();
        bytes.push(b'\n');
        let before = self.file.metadata()?.len();
        let written = self.file.write_all(&bytes).and_then(|()| {
            #[cfg(test)]
            if let Some(fail) = &self.before_sync {
                fail()?;
            }
            self.file.sync_all()
        });
        if let Err(e) = written {
            let cut = self
                .file
                .set_len(before)
                .and_then(|()| self.file.sync_all());
            if let Err(cut) = cut {
                super::fatal("cannot cut commands.log back", &cut);
            }
            return Err(e);
        }
        self.apply(&bytes)
            .ok_or_else(|| io::Error::other("a line that cannot be read back"))
    }

    pub fn entry(&mut self, e: &Entry) -> io::Result<()> {
        self.line(json!({
            "state": if e.accepted { "accepted" } else { "rejected" },
            "nodeId": e.node,
            "commandId": e.command,
            "executionId": e.execution,
            "fence": e.fence,
            "attempt": e.attempt,
            "deadline": e.deadline,
            "organizationId": e.organization,
            "workspaceId": e.workspace,
            "projectId": e.project,
            "correlationId": e.correlation,
            "taskId": e.task,
            "workerId": e.worker,
            "streamId": e.stream,
            "eventId": e.event,
        }))
    }

    pub fn spawned(&mut self, command: Uuid, runtime: Option<&Socket>) -> io::Result<()> {
        let mut line = json!({"state": "spawned", "commandId": command});
        if let Some(at) = runtime {
            let path = at.path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
            line["runtimeSocket"] = path.into();
            line["acceptRootful"] = at.accept_rootful.into();
        }
        self.line(line)
    }

    pub fn ended(&mut self, command: Uuid, e: &Ended) -> io::Result<()> {
        let mut line = Map::new();
        let mut put = |key: &str, value: Value| {
            if !value.is_null() {
                line.insert(key.to_owned(), value);
            }
        };
        put("state", "ended".into());
        put("commandId", json!(command));
        put("exitedEventId", json!(e.exited_event));
        put("failedEventId", json!(e.failed_event));
        put("occurredAt", e.occurred_at.into());
        put("durationMs", e.duration_ms.into());
        put("cpuMs", json!(e.cpu_ms));
        put("maxRssBytes", json!(e.max_rss_bytes));
        put("exitCode", json!(e.exit_code));
        put("signal", json!(e.signal));
        put("finalWorkerSeq", e.final_worker_seq.into());
        put("lastReadSeq", json!(e.last_read_seq));
        if let Some(f) = &e.failure {
            put("code", json!(f.code));
            put("reason", json!((!f.reason.is_empty()).then_some(&f.reason)));
            put("workerSpawned", f.worker_spawned.into());
        }
        self.line(line.into())
    }

    pub fn closed(&mut self, command: Uuid) -> io::Result<()> {
        self.line(json!({"state": "closed", "commandId": command}))
    }

    /// Step 1 of 10.2.
    pub fn seen(&self, command: Uuid, execution: Uuid, fence: u64) -> bool {
        self.commands.contains(&command) || self.fences.contains(&(execution, fence))
    }

    /// An execution that a command of this node has named.
    pub fn knows(&self, execution: Uuid) -> bool {
        self.executions.contains(&execution)
    }

    pub fn open_attempt(&self, command: Uuid) -> Option<Open> {
        self.open.get(&command).cloned()
    }

    pub fn open_attempts(&self) -> Vec<Open> {
        self.open.values().cloned().collect()
    }
}

/// The form that an event accepts for an error code (`wb-domain` `event.rs`, where the rule is
/// private and has no length), and at most 64 bytes.
pub fn is_code(code: &str) -> bool {
    let word = |w: &str| {
        !w.is_empty()
            && w.bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'))
    };
    code.len() <= 64
        && code.starts_with(|c: char| c.is_ascii_lowercase())
        && code.split('.').all(word)
}

/// The same for the reason of a failure, which is one word or none.
fn is_reason(reason: &str) -> bool {
    reason.is_empty() || (is_code(reason) && !reason.contains('.'))
}

/// An id in its canonical form only.
pub fn canonical(text: &str) -> Option<Uuid> {
    Uuid::parse_str(text).ok().filter(|u| u.to_string() == text)
}

fn id(v: &Value, key: &str) -> Option<Uuid> {
    canonical(v[key].as_str()?)
}

/// `Some(None)` without the key; `None` for a value that cannot be read.
fn optional<T>(v: &Value, key: &str, read: impl Fn(&Value) -> Option<T>) -> Option<Option<T>> {
    match v.get(key) {
        None => Some(None),
        Some(value) => read(value).map(Some),
    }
}

/// `workers/<worker_id>.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub boot_id: Uuid,
    pub machine_boot: String,
    pub command: Uuid,
    pub attempt_dir: PathBuf,
    /// Pid and start time of the worker.
    pub process: Option<(u32, String)>,
    /// The profile `container`: the runtime that alone may say that the container is gone (WB-010
    /// part D, 1.6). `None`: `process`.
    pub runtime: Option<Socket>,
}

pub fn write_record(data: &Path, worker: Uuid, record: &Record) -> io::Result<()> {
    let dir = data.join(WORKERS);
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => identity::sync_dir(data)?,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let mut json = json!({
        "bootId": record.boot_id,
        "machineBootId": record.machine_boot,
        "commandId": record.command,
        "attemptDir": record.attempt_dir.to_string_lossy(),
    });
    if let Some((pid, started_at)) = &record.process {
        json["pid"] = (*pid).into();
        json["startedAt"] = started_at.as_str().into();
    }
    if let Some(at) = &record.runtime {
        // A path that is not text would name another socket after a restart.
        let path = at.path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        json["profile"] = "container".into();
        json["runtimeSocket"] = path.into();
        json["acceptRootful"] = at.accept_rootful.into();
    }
    identity::write_file(&dir, &format!("{worker}.json"), json.to_string().as_bytes())
}

/// `None` for a missing or unreadable record: then no pid is matched.
pub fn read_record(data: &Path, worker: Uuid) -> Option<Record> {
    let path = data.join(WORKERS).join(format!("{worker}.json"));
    let v: Value = serde_json::from_str(&identity::read_small(&path, RECORD_MAX).ok()?).ok()?;
    // A record of a container that does not name its runtime is no record.
    let runtime = match v["profile"].as_str() {
        Some("container") => Some(Socket {
            path: v["runtimeSocket"].as_str()?.into(),
            accept_rootful: v["acceptRootful"].as_bool()?,
        }),
        _ => None,
    };
    Some(Record {
        runtime,
        boot_id: id(&v, "bootId")?,
        machine_boot: v["machineBootId"].as_str()?.to_owned(),
        command: id(&v, "commandId")?,
        attempt_dir: v["attemptDir"].as_str()?.into(),
        process: v["pid"]
            .as_u64()
            .and_then(|pid| pid.try_into().ok())
            .zip(v["startedAt"].as_str().map(str::to_owned)),
    })
}

pub fn remove_record(data: &Path, worker: Uuid) -> io::Result<()> {
    let dir = data.join(WORKERS);
    match fs::remove_file(dir.join(format!("{worker}.json"))) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        removed => removed.and_then(|()| identity::sync_dir(&dir)),
    }
}

pub fn now() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1000) as i64
}

/// An event of the daemon stream. The spool sets stream and number.
fn daemon_event(
    e: &Entry,
    id: Uuid,
    occurred_at: i64,
    causation_id: Option<Uuid>,
    payload: EventPayload,
) -> pb::PlatformEvent {
    let envelope = EventEnvelope {
        event_id: EventId::from_uuid(id),
        event_type: payload.event_type(),
        schema_version: 1,
        organization_id: OrganizationId::from_uuid(e.organization),
        workspace_id: Some(WorkspaceId::from_uuid(e.workspace)),
        project_id: Some(ProjectId::from_uuid(e.project)),
        workflow_run_id: Some(WorkflowRunId::from_uuid(e.correlation)),
        task_id: Some(WorkflowTaskId::from_uuid(e.task)),
        execution_id: Some(AgentExecutionId::from_uuid(e.execution)),
        node_id: Some(NodeId::from_uuid(e.node)),
        worker_id: e.accepted.then(|| WorkerId::from_uuid(e.worker)),
        stream_id: StreamId::from_uuid(e.stream),
        sequence: 1,
        fence: Some(e.fence),
        occurred_at: OffsetDateTime::from_unix_timestamp_nanos(i128::from(occurred_at) * 1000)
            .unwrap_or(OffsetDateTime::UNIX_EPOCH),
        recorded_at: None,
        source: EventSource {
            kind: SourceType::Daemon,
            id: e.node.to_string(),
        },
        correlation_id: e.correlation,
        causation_id,
    };
    // Every id is a UUID and the fence is in range (10.2), codes are fixed words.
    let event = PlatformEvent::new(envelope, payload, StreamKind::Daemon);
    event_to_proto(&event.expect("a daemon event is valid"))
}

/// `EXECUTION_PROGRESS` `policy.denied`: the target of the latest refusal of the proxy, and the
/// refusals since the previous such event (06 section 4).
pub fn policy_denied(e: &Entry, host: &str, port: u16, denials: u32) -> pb::PlatformEvent {
    let payload = EventPayload::ExecutionProgress(ExecutionProgressPayload {
        kind: ProgressKind::PolicyDenied,
        turns: None,
        input_tokens: None,
        output_tokens: None,
        tool_calls: None,
        host: Some(host.to_owned()),
        port: Some(port),
        denials: Some(denials),
    });
    daemon_event(e, Uuid::now_v7(), now(), None, payload)
}

pub fn task_accepted(e: &Entry) -> pb::PlatformEvent {
    let payload = EventPayload::TaskAccepted(TaskAcceptedPayload {
        command_id: CommandId::from_uuid(e.command),
    });
    daemon_event(e, e.event, now(), None, payload)
}

pub fn task_rejected(e: &Entry, reason: TaskRejectedReason) -> pb::PlatformEvent {
    let payload = EventPayload::TaskRejected(TaskRejectedPayload {
        command_id: CommandId::from_uuid(e.command),
        reason,
    });
    daemon_event(e, e.event, now(), None, payload)
}

pub fn worker_started(
    e: &Entry,
    pid: u32,
    isolation: IsolationProfile,
    ignored_entries: u64,
) -> pb::PlatformEvent {
    let payload = EventPayload::WorkerStarted(WorkerStartedPayload {
        worker_id: WorkerId::from_uuid(e.worker),
        isolation,
        pid,
        ignored_entries: Some(ignored_entries),
    });
    daemon_event(e, Uuid::now_v7(), now(), None, payload)
}

/// The daemon measures CPU time and memory only; without either there is nothing to report.
fn usage(ended: &Ended) -> Option<ResourceUsage> {
    (ended.cpu_ms.is_some() || ended.max_rss_bytes.is_some()).then(|| ResourceUsage {
        wall_clock_ms: ended.duration_ms,
        cpu_ms: ended.cpu_ms,
        max_rss_bytes: ended.max_rss_bytes,
        models: Vec::new(),
        cost_micro_usd: None,
        turns: None,
        tool_calls: 0,
        tool_calls_denied: 0,
        subagents: 0,
        attribution: UsageAttribution::Unavailable,
    })
}

/// `WORKER_EXITED` and `EXECUTION_FAILED` of an `ended` line, with its ids.
pub fn end_events(e: &Entry, ended: &Ended) -> Vec<pb::PlatformEvent> {
    let mut events = Vec::new();
    if let Some(id) = ended.exited_event {
        let payload = EventPayload::WorkerExited(WorkerExitedPayload {
            worker_id: WorkerId::from_uuid(e.worker),
            exit_code: ended.exit_code,
            signal: ended.signal.clone(),
            duration_ms: ended.duration_ms,
            resource_usage: usage(ended),
            final_worker_seq: ended.final_worker_seq,
        });
        events.push(daemon_event(e, id, ended.occurred_at, None, payload));
    }
    if let (Some(id), Some(failure)) = (ended.failed_event, &ended.failure) {
        let message = match ended.last_read_seq {
            Some(read) => format!(
                "worker stream cut after {} of {read}",
                ended.final_worker_seq
            ),
            None if failure.reason.is_empty() => failure.code.clone(),
            None => format!("{} ({})", failure.code, failure.reason),
        };
        let started = ended.exited_event.is_some();
        let payload = EventPayload::ExecutionFailed(ExecutionFailedPayload {
            error: ExecutionError {
                code: failure.code.clone(),
                message,
            },
            worker_spawned: Some(failure.worker_spawned),
            final_worker_seq: started.then_some(ended.final_worker_seq),
            exit_code: ended.exit_code,
            signal: ended.signal.clone(),
            reason: (!failure.reason.is_empty()).then(|| failure.reason.clone()),
        });
        let cause = ended.exited_event;
        events.push(daemon_event(e, id, ended.occurred_at, cause, payload));
    }
    events
}

/// Step 3 of 10.3: the result of an attempt that the last daemon left without one. `stream` is the
/// last number of the worker's stream and whether it has an end event.
pub fn restarted(spawned: bool, (last, has_end): (u64, bool)) -> Ended {
    let failure = match (spawned, has_end) {
        (true, true) => None,
        (true, false) => Some(Failure::new("worker.orphaned", "daemon_restart", true)),
        (false, _) => Some(Failure::new("worker.spawn_failed", "daemon_restart", false)),
    };
    Ended {
        // Nothing was measured: the daemon that saw the worker is gone.
        cpu_ms: None,
        max_rss_bytes: None,
        exited_event: spawned.then(Uuid::now_v7),
        failed_event: failure.as_ref().map(|_| Uuid::now_v7()),
        occurred_at: now(),
        final_worker_seq: if spawned { last } else { 0 },
        failure,
        ..Ended::default()
    }
}

/// What is known about a worker that is gone.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// The worker's end event is in the spool.
    pub end_stored: bool,
    /// Code and reason of 04 section 11, when the daemon stopped the worker.
    pub stopped_for: Option<(&'static str, &'static str)>,
    /// `disabled` or `stopped`, when `Cancel(node_shutdown)` was the cause.
    pub shutdown: Option<&'static str>,
    /// A full disk cut the stream or stopped the copy of the two files.
    pub full: bool,
    /// The code of an `EXECUTION_FAILED` that the cut lost.
    pub lost_code: Option<String>,
    /// `result_missing` or `transcript_missing`, when `EXECUTION_COMPLETED` was held back.
    pub held_back: Option<&'static str>,
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
}

/// The table of 10.6: first match. `None`: the daemon records nothing.
pub fn result(f: &Facts) -> Option<Failure> {
    Some(if f.end_stored {
        return None;
    } else if let Some((code, reason)) = f.stopped_for {
        Failure::new(code, reason, true)
    } else if let Some(reason) = f.shutdown {
        Failure::new("node.shutdown", reason, true)
    } else if f.full {
        // The code is the worker's: taken only in its known form.
        let code = f.lost_code.as_deref().filter(|code| is_code(code));
        let code = code.unwrap_or("spool.full");
        Failure::new(code, "stall", true)
    } else if let Some(reason) = f.held_back {
        Failure::new("evidence.missing", reason, true)
    } else {
        match (f.exit_code, &f.signal) {
            (Some(0), _) => Failure::new("worker.crashed", "exit_without_result", true),
            (Some(30), _) => Failure::new("sandbox.setup_failed", "self_check", false),
            (Some(31), _) => Failure::new("worker.crashed", "exit", false),
            (None, Some(_)) => Failure::new("worker.crashed", "signal", true),
            _ => Failure::new("worker.crashed", "exit", true),
        }
    })
}

#[cfg(test)]
pub(super) mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use wb_proto::convert::event_from_proto;

    use super::*;
    use crate::identity::testing::TempDir;

    pub fn entry(command: u128) -> Entry {
        let id = Uuid::from_u128;
        Entry {
            accepted: true,
            node: id(1),
            command: id(command),
            execution: id(command + 1000),
            fence: 1,
            attempt: 1,
            deadline: 2_000_000_000,
            organization: id(2),
            workspace: id(3),
            project: id(4),
            correlation: id(5),
            task: id(6),
            worker: id(command + 2000),
            stream: id(command + 3000),
            event: id(command + 4000),
        }
    }

    #[test]
    fn the_lines_are_read_back() {
        let tmp = TempDir::new();
        let mut log = Journal::open(tmp.path()).unwrap();
        let (a, mut r) = (entry(10), entry(11));
        r.accepted = false;
        log.entry(&a).unwrap();
        log.entry(&r).unwrap();
        log.spawned(a.command, None).unwrap();
        let mut ended = restarted(true, (7, false));
        ended.exit_code = Some(3);
        ended.last_read_seq = Some(9);
        log.ended(a.command, &ended).unwrap();
        let again = Journal::open(tmp.path()).unwrap();
        let open = again.open_attempts();
        assert_eq!(
            open,
            [Open {
                entry: a,
                spawned: true,
                runtime: None,
                ended: Some(ended)
            }]
        );
        assert!(again.seen(a.command, Uuid::nil(), 0));
        assert!(again.seen(Uuid::nil(), r.execution, r.fence));
        assert!(!again.seen(Uuid::nil(), r.execution, r.fence + 1));
        assert!(again.knows(a.execution) && !again.knows(a.command));
        let mode = fs::metadata(tmp.path().join(LOG)).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o600);
        drop(again);
        log.closed(a.command).unwrap();
        let again = Journal::open(tmp.path()).unwrap();
        assert!(again.open_attempts().is_empty() && again.knows(a.execution));
    }

    #[test]
    fn the_usage_of_a_worker_is_kept_in_the_line_and_in_the_event() {
        let tmp = TempDir::new();
        let a = entry(10);
        let mut log = Journal::open(tmp.path()).unwrap();
        log.entry(&a).unwrap();
        log.spawned(a.command, None).unwrap();
        let measured = |cpu_ms, max_rss_bytes| {
            let mut ended = restarted(true, (7, true));
            (ended.duration_ms, ended.cpu_ms, ended.max_rss_bytes) = (50, cpu_ms, max_rss_bytes);
            ended
        };
        // A kernel without `memory.peak` gives the CPU time alone.
        for (cpu, memory) in [(Some(12), Some(4096)), (Some(12), None), (None, None)] {
            let ended = measured(cpu, memory);
            log.ended(a.command, &ended).unwrap();
            let again = Journal::open(tmp.path()).unwrap();
            let read = again.open_attempts()[0].ended.clone().unwrap();
            // Built again from the line, the event is the same.
            assert_eq!(end_events(&a, &read), end_events(&a, &ended));
            let events = end_events(&a, &read);
            let Some(pb::platform_event::Payload::WorkerExited(exited)) = &events[0].payload else {
                panic!("no WORKER_EXITED");
            };
            let usage = exited.resource_usage.as_ref();
            let got = usage.map(|u| (u.wall_clock_ms, u.cpu_ms, u.max_rss_bytes));
            assert_eq!(got, cpu.map(|_| (50, cpu, memory)));
            if let Some(usage) = usage {
                assert_eq!(usage.attribution, "unavailable");
                assert!(usage.models.is_empty() && usage.tool_calls == 0);
            }
        }
    }

    #[test]
    fn a_cut_last_line_is_dropped_and_any_other_bad_line_is_an_error() {
        let tmp = TempDir::new();
        let path = tmp.path().join(LOG);
        Journal::open(tmp.path())
            .unwrap()
            .entry(&entry(10))
            .unwrap();
        let whole = fs::read(&path).unwrap();
        fs::write(&path, [&whole[..], b"{\"state\":\"spaw"].concat()).unwrap();
        assert!(!Journal::open(tmp.path()).unwrap().open_attempts()[0].spawned);
        assert_eq!(fs::read(&path).unwrap(), whole);
        let changed = |from: &str, to: &str| {
            let text = String::from_utf8(whole.clone()).unwrap();
            assert!(text.contains(from), "{text}");
            text.replace(from, to)
        };
        let ended = |code: &str| {
            let id = entry(10).command;
            format!(
                "{}{{\"state\":\"ended\",\"commandId\":\"{id}\",\"code\":\"{code}\",\"reason\":\"x\",\
                 \"message\":\"x\",\"workerSpawned\":true,\"occurredAt\":1,\
                 \"durationMs\":1,\"finalWorkerSeq\":0}}\n",
                String::from_utf8(whole.clone()).unwrap()
            )
        };
        // The same line with a code of the right form is read.
        fs::write(&path, ended("agent.failed")).unwrap();
        assert!(Journal::open(tmp.path()).is_ok());
        for bad in [
            "x\n".to_owned(),
            "{\"state\":\"spawned\",\"commandId\":\"00000000-0000-0000-0000-0000000000FF\"}\n"
                .to_owned(),
            changed("\"fence\":1", "\"fence\":0"),
            changed("\"fence\":1", "\"fence\":9223372036854775808"),
            ended("Not A Code"),
            ended("1.2"),
            ended("agent.failed").replace(
                "\"finalWorkerSeq\":0",
                "\"finalWorkerSeq\":9223372036854775808",
            ),
            ended("agent.failed").replace("\"reason\":\"x\"", "\"reason\":\"No Reason\""),
            ended(&"a.".repeat(40)),
        ] {
            fs::write(&path, [bad.as_bytes(), &whole[..]].concat()).unwrap();
            let why = Journal::open(tmp.path()).err().map(|e| e.to_string());
            assert!(why.is_some_and(|why| why.contains("line ")), "{bad}");
        }
    }

    #[test]
    fn a_line_that_fails_halfway_is_cut_back() {
        let tmp = TempDir::new();
        let path = tmp.path().join(LOG);
        let mut log = Journal::open(tmp.path()).unwrap();
        log.entry(&entry(10)).unwrap();
        let whole = fs::read(&path).unwrap();
        log.before_sync = Some(Box::new(|| Err(io::ErrorKind::StorageFull.into())));
        let failed = log.spawned(entry(10).command, None).unwrap_err();
        assert_eq!(failed.kind(), io::ErrorKind::StorageFull);
        assert_eq!(fs::read(&path).unwrap(), whole);
        assert!(!log.open_attempts()[0].spawned);
        log.before_sync = None;
        log.spawned(entry(10).command, None).unwrap();
        assert!(Journal::open(tmp.path()).unwrap().open_attempts()[0].spawned);
    }

    #[test]
    fn a_record_is_read_back_with_and_without_a_process() {
        let tmp = TempDir::new();
        let worker = Uuid::from_u128(9);
        let mut record = Record {
            runtime: None,
            boot_id: Uuid::from_u128(1),
            machine_boot: "m".into(),
            command: Uuid::from_u128(2),
            attempt_dir: tmp.path().join("work/x 1"),
            process: None,
        };
        write_record(tmp.path(), worker, &record).unwrap();
        assert_eq!(read_record(tmp.path(), worker), Some(record.clone()));
        record.process = Some((42, "Thu Dec 24".into()));
        write_record(tmp.path(), worker, &record).unwrap();
        assert_eq!(read_record(tmp.path(), worker), Some(record));
        remove_record(tmp.path(), worker).unwrap();
        remove_record(tmp.path(), worker).unwrap();
        assert_eq!(read_record(tmp.path(), worker), None);
    }

    #[test]
    fn each_row_of_the_result_table() {
        let facts = Facts::default;
        let row =
            |f: Facts| result(&f).map(|r| format!("{} {} {}", r.code, r.reason, r.worker_spawned));
        let exit = |code| Facts {
            exit_code: Some(code),
            ..facts()
        };
        // What the daemon writes it can read back after a restart.
        for code in [
            "worker.crashed",
            "worker.orphaned",
            "worker.spawn_failed",
            "limit.output",
            "limit.wall_clock",
            "node.shutdown",
            "spool.full",
            "evidence.missing",
            "sandbox.setup_failed",
        ] {
            assert!(is_code(code), "{code}");
        }
        for reason in [
            "",
            "daemon_restart",
            "exit_without_result",
            "protocol",
            "hung",
            "stall",
            "self_check",
            "exit",
            "signal",
            "stopped",
            "disabled",
            "result_missing",
            "transcript_missing",
        ] {
            assert!(is_reason(reason), "{reason}");
        }
        // Each row wins over every row below it.
        let all = Facts {
            end_stored: true,
            stopped_for: Some(("limit.output", "output")),
            shutdown: Some("disabled"),
            full: true,
            lost_code: None,
            held_back: Some("result_missing"),
            exit_code: Some(30),
            signal: None,
        };
        assert_eq!(row(all.clone()), None);
        let mut f = Facts {
            end_stored: false,
            ..all
        };
        assert_eq!(row(f.clone()).unwrap(), "limit.output output true");
        f.stopped_for = None;
        assert_eq!(row(f.clone()).unwrap(), "node.shutdown disabled true");
        f.shutdown = None;
        assert_eq!(row(f.clone()).unwrap(), "spool.full stall true");
        f.lost_code = Some("limit.wall_clock".into());
        assert_eq!(row(f.clone()).unwrap(), "limit.wall_clock stall true");
        // A code of another form, or too long, is not copied into an event of the daemon.
        for code in [
            "a.".repeat(32_520),
            "1.2".into(),
            "_._".into(),
            "agent.".into(),
            "agent.Failed".into(),
            "a".repeat(65),
        ] {
            f.lost_code = Some(code);
            assert_eq!(row(f.clone()).unwrap(), "spool.full stall true");
        }
        f.full = false;
        assert_eq!(row(f).unwrap(), "evidence.missing result_missing true");
        assert_eq!(
            row(exit(0)).unwrap(),
            "worker.crashed exit_without_result true"
        );
        assert_eq!(
            row(exit(30)).unwrap(),
            "sandbox.setup_failed self_check false"
        );
        assert_eq!(row(exit(31)).unwrap(), "worker.crashed exit false");
        for code in [10, 11, 12, 20, 70] {
            assert_eq!(row(exit(code)).unwrap(), "worker.crashed exit true");
        }
        let signal = Facts {
            signal: Some("SIGKILL".into()),
            ..facts()
        };
        assert_eq!(row(signal).unwrap(), "worker.crashed signal true");
    }

    #[test]
    fn a_restart_chooses_by_the_lines_and_the_stream() {
        let code = |e: &Ended| {
            e.failure
                .as_ref()
                .map(|f| (f.code.clone(), f.worker_spawned))
        };
        let orphan = restarted(true, (4, false));
        assert_eq!(code(&orphan), Some(("worker.orphaned".into(), true)));
        assert_eq!(orphan.final_worker_seq, 4);
        assert!(orphan.exited_event.is_some() && orphan.failed_event.is_some());
        let done = restarted(true, (4, true));
        assert_eq!(code(&done), None);
        assert!(done.exited_event.is_some() && done.failed_event.is_none());
        let never = restarted(false, (0, false));
        assert_eq!(code(&never), Some(("worker.spawn_failed".into(), false)));
        assert!(never.exited_event.is_none());
    }

    #[test]
    fn the_events_of_a_line_keep_their_ids_and_the_failure_follows_the_exit() {
        let e = entry(10);
        let mut ended = restarted(true, (3, false));
        ended.last_read_seq = Some(8);
        let events = end_events(&e, &ended);
        assert_eq!(events, end_events(&e, &ended));
        assert_eq!(events[0].event_id, ended.exited_event.unwrap().to_string());
        assert_eq!(events[1].event_id, ended.failed_event.unwrap().to_string());
        assert_eq!(
            events[1].causation_id.as_deref(),
            Some(&*events[0].event_id)
        );
        let Some(pb::platform_event::Payload::ExecutionFailed(failed)) = &events[1].payload else {
            panic!("no failure");
        };
        assert_eq!(
            failed.error.as_ref().unwrap().message,
            "worker stream cut after 3 of 8"
        );
        let mut rejected = e;
        rejected.accepted = false;
        let started = worker_started(&e, 7, IsolationProfile::Process, 0);
        // A copy that left nothing out says 0; it does not say nothing.
        let Some(pb::platform_event::Payload::WorkerStarted(payload)) = &started.payload else {
            panic!("no WORKER_STARTED");
        };
        assert_eq!(payload.ignored_entries, Some(0));
        let counted = worker_started(&e, 7, IsolationProfile::Process, 5);
        let Some(pb::platform_event::Payload::WorkerStarted(payload)) = &counted.payload else {
            panic!("no WORKER_STARTED");
        };
        assert_eq!(payload.ignored_entries, Some(5));
        for event in events
            .into_iter()
            .chain([task_accepted(&e), started, counted])
            .chain([task_rejected(&rejected, TaskRejectedReason::Capacity)])
        {
            event_from_proto(event, StreamKind::Daemon).unwrap();
        }
    }

    /// The `spawned` line of a container names its runtime too; a line without one, as `process`
    /// writes it, stays readable.
    #[test]
    fn the_spawned_line_of_a_container_keeps_its_runtime() {
        let tmp = TempDir::new();
        let (a, b) = (entry(1), entry(2));
        let at = Socket {
            path: "/run/r.sock".into(),
            accept_rootful: true,
        };
        let mut log = Journal::open(tmp.path()).unwrap();
        for (entry, runtime) in [(a, Some(&at)), (b, None)] {
            log.entry(&entry).unwrap();
            log.spawned(entry.command, runtime).unwrap();
        }
        drop(log);
        let log = Journal::open(tmp.path()).unwrap();
        let read = |command| log.open_attempt(command).unwrap();
        assert_eq!(read(a.command).runtime, Some(at));
        assert_eq!(read(b.command).runtime, None);
        assert!(read(b.command).spawned);
    }

    /// WB-010 part D, 1.6: after a restart the record says which runtime answers for the attempt.
    #[test]
    fn a_record_of_a_container_keeps_its_runtime() {
        let tmp = TempDir::new();
        let worker = Uuid::from_u128(7);
        let mut record = Record {
            boot_id: Uuid::from_u128(1),
            machine_boot: "m".to_owned(),
            command: Uuid::from_u128(2),
            attempt_dir: "/d/work/x".into(),
            process: None,
            runtime: None,
        };
        let stored = || {
            fs::read_to_string(tmp.path().join("workers").join(format!("{worker}.json"))).unwrap()
        };
        for runtime in [
            None,
            Some(Socket {
                path: "/run/r.sock".into(),
                accept_rootful: true,
            }),
        ] {
            record.runtime = runtime;
            write_record(tmp.path(), worker, &record).unwrap();
            assert_eq!(read_record(tmp.path(), worker), Some(record.clone()));
            assert_eq!(stored().contains("container"), record.runtime.is_some());
        }
        // A container without its runtime is no record: nothing says that it is `process`.
        let broken = stored().replace("runtimeSocket", "x");
        let file = tmp.path().join("workers").join(format!("{worker}.json"));
        fs::write(file, broken).unwrap();
        assert_eq!(read_record(tmp.path(), worker), None);
    }
}
