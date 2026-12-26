//! Domain event schema (`docs/p0/06` sections 2, 2.1 and 4). Contract C3.
//!
//! `PlatformEvent::new` is the only way to build a stored event. It checks, from the event type and
//! the stream kind alone, that the envelope has exactly the tenancy fields of section 2.1, that the
//! event type is allowed on that stream (section 4, column "Stream") and that the payload matches the
//! type. It also checks the closed vocabularies that depend on the stream and every other rule that
//! needs no database and no session (WB-001 D2): `sequence` and `schemaVersion` at least 1,
//! `correlationId` equal to the run id (the node id on the node stream), `source.type` allowed for the
//! stream kind, an `executionId` on every fenced run event, the shape of `logicalPath` and its `_daemon`
//! first segment, `sha256` and `mediaType` formats (D20), the bounds of every counter stored in a
//! Postgres column (`i64::MAX`, `attempt` `i32::MAX`; `fence` at least 1 on the worker and daemon
//! streams only, D25), and payload fields that only a daemon may set. It never panics: input comes from
//! a node and is untrusted.
//!
//! Closed vocabularies are Rust enums here and `string` fields in proto, so the stored JSON shows the
//! words of section 4. Every one has `FromStr`, so a conversion layer rejects an unknown word.
//! `EXECUTION_FAILED.reason` is the exception: it is a format-checked string, because 04 section 11
//! owns a list that grows.
//!
//! Not checked here: size limits (section 10) and every rule of ingest that needs state (section 5,
//! steps 0 to 6): stream owner, sequence continuity, session node, fence currency, referenced ids.

use std::fmt;

use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::ids::{
    AgentExecutionId, ApprovalId, CommandId, EventId, NodeId, OrganizationId, ProjectId, StreamId,
    UserId, WorkerId, WorkflowRunId, WorkflowTaskId, WorkspaceId,
};
use crate::state::{RunSubState, WorkflowRunState, WorkflowTaskState};
use crate::values::{AgentFrameworkId, CredentialMode, IsolationProfile, NodeKind, str_enum};

str_enum! {
    /// Kind of stream (06 section 3). Not carried by the envelope: the caller knows it.
    pub enum StreamKind {
        Worker => "worker",
        Daemon => "daemon",
        Run => "run",
        Node => "node",
    }
}

str_enum! {
    /// The 28 event types of 06 section 4, in the order of that table.
    pub enum EventType {
        NodeRegistered => "NODE_REGISTERED",
        NodeHeartbeat => "NODE_HEARTBEAT",
        NodeUnavailable => "NODE_UNAVAILABLE",
        TaskCreated => "TASK_CREATED",
        TaskDispatched => "TASK_DISPATCHED",
        TaskAccepted => "TASK_ACCEPTED",
        TaskRejected => "TASK_REJECTED",
        ExecutionStarted => "EXECUTION_STARTED",
        ExecutionProgress => "EXECUTION_PROGRESS",
        ExecutionWaiting => "EXECUTION_WAITING",
        ExecutionCompleted => "EXECUTION_COMPLETED",
        ExecutionFailed => "EXECUTION_FAILED",
        ExecutionCancelled => "EXECUTION_CANCELLED",
        AgentStarted => "AGENT_STARTED",
        AgentToolCall => "AGENT_TOOL_CALL",
        AgentDelegated => "AGENT_DELEGATED",
        AgentCompleted => "AGENT_COMPLETED",
        EvidenceCreated => "EVIDENCE_CREATED",
        ApprovalRequired => "APPROVAL_REQUIRED",
        ApprovalGranted => "APPROVAL_GRANTED",
        ApprovalRejected => "APPROVAL_REJECTED",
        WorkflowRunStateChanged => "WORKFLOW_RUN_STATE_CHANGED",
        WorkflowTaskStateChanged => "WORKFLOW_TASK_STATE_CHANGED",
        ExecutionLeaseExpired => "EXECUTION_LEASE_EXPIRED",
        WorkerStarted => "WORKER_STARTED",
        WorkerExited => "WORKER_EXITED",
        NodeAvailable => "NODE_AVAILABLE",
        EventsDiscarded => "EVENTS_DISCARDED",
    }
}

// ---- closed vocabularies (06 section 4) ----

str_enum! {
    /// `source.type` (06 section 2).
    pub enum SourceType {
        Platform => "platform",
        Daemon => "daemon",
        Worker => "worker",
        Agent => "agent",
    }
}

str_enum! {
    /// Type of an actor (06 section 7.1, `authorization.actor`).
    pub enum ActorKind {
        User => "user",
        System => "system",
    }
}

str_enum! {
    /// `TASK_REJECTED.reason`: 7 values.
    pub enum TaskRejectedReason {
        Capacity => "capacity",
        DeadlineExceeded => "deadline_exceeded",
        SnapshotInvalid => "snapshot_invalid",
        IsolationUnavailable => "isolation_unavailable",
        AdapterUnavailable => "adapter_unavailable",
        ConsentMissing => "consent_missing",
        PolicyUnsatisfiable => "policy_unsatisfiable",
    }
}

str_enum! {
    /// `EXECUTION_PROGRESS.kind`. `policy.denied` is allowed only on the daemon stream; `turn` and
    /// `usage` only on the worker stream.
    pub enum ProgressKind {
        Turn => "turn",
        Usage => "usage",
        PolicyDenied => "policy.denied",
    }
}

str_enum! {
    pub enum NodeUnavailableReason {
        MissedHeartbeats => "missed_heartbeats",
        Disabled => "disabled",
    }
}

str_enum! {
    pub enum WaitingReason {
        Approval => "approval",
    }
}

str_enum! {
    pub enum ApprovalKind {
        ShellCommand => "shell_command",
    }
}

str_enum! {
    pub enum PolicyDecision {
        Allowed => "allowed",
        Denied => "denied",
    }
}

str_enum! {
    pub enum ToolOutcome {
        Completed => "completed",
        Error => "error",
        Interrupted => "interrupted",
    }
}

str_enum! {
    /// `AGENT_COMPLETED.status` (03 section 3.2, `OutputStatus`).
    pub enum OutputStatus {
        Completed => "completed",
        Failed => "failed",
        Cancelled => "cancelled",
    }
}

str_enum! {
    /// `APPROVAL_REJECTED.reason`.
    pub enum ApprovalRejectReason {
        Rejected => "rejected",
        Expired => "expired",
        Cancelled => "cancelled",
    }
}

str_enum! {
    /// `EXECUTION_LEASE_EXPIRED.decision`. `fail`: idempotent task with no infrastructure budget left,
    /// E9 then T12 (WB-001 D13).
    pub enum LeaseDecision {
        Requeue => "requeue",
        Suspend => "suspend",
        NeverSent => "never_sent",
        Fail => "fail",
    }
}

str_enum! {
    /// `EVENTS_DISCARDED.reason`. `Damaged` (ADR-0032): no sender exists before WB-011 part C; a reader
    /// older than this value refuses it.
    pub enum DiscardReason {
        Fenced => "fenced",
        Rejected => "rejected",
        Damaged => "damaged",
    }
}

str_enum! {
    /// 03 section 10.
    pub enum UsageAttribution {
        Exact => "exact",
        ParentTotalOnly => "parent_total_only",
        Unavailable => "unavailable",
    }
}

str_enum! {
    /// Node health in a heartbeat (04 section 7.2).
    pub enum NodeHealth {
        Ok => "ok",
        Degraded => "degraded",
        Draining => "draining",
    }
}

str_enum! {
    /// Reason of a `degraded` heartbeat (04 section 7.2).
    pub enum DegradedReason {
        SpoolHigh => "spool_high",
        DiskLow => "disk_low",
        ProbeFailed => "probe_failed",
        CertExpiring => "cert_expiring",
        SandboxUnavailable => "sandbox_unavailable",
    }
}

// ---- shared payload parts ----

/// Who caused a state change (06 section 4, "tac nhan").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub kind: ActorKind,
    pub id: String,
}

/// 03 section 10. Money is an integer in micro-USD: no floating point anywhere in C3.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelUsage {
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// 03 section 3.2 and section 10.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceUsage {
    pub wall_clock_ms: u64,
    pub cpu_ms: Option<u64>,
    pub max_rss_bytes: Option<u64>,
    pub models: Vec<ModelUsage>,
    pub cost_micro_usd: Option<u64>,
    pub turns: Option<u32>,
    pub tool_calls: u32,
    pub tool_calls_denied: u32,
    pub subagents: u32,
    pub attribution: UsageAttribution,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventSource {
    pub kind: SourceType,
    pub id: String,
}

// ---- payloads, one per event type (06 section 4, column "Payload chinh") ----

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeRegisteredPayload {
    pub kind: NodeKind,
    /// Owner of a personal node; `None` for a shared node.
    pub owner_user_id: Option<UserId>,
    pub cert_serial: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeUnavailablePayload {
    pub reason: NodeUnavailableReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeAvailablePayload {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskCreatedPayload {
    pub task_key: String,
    pub depends_on: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskDispatchedPayload {
    pub node_id: NodeId,
    pub attempt: u64,
    pub command_id: CommandId,
    pub lease_expires_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskAcceptedPayload {
    pub command_id: CommandId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRejectedPayload {
    pub command_id: CommandId,
    pub reason: TaskRejectedReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionStartedPayload {
    pub framework_id: AgentFrameworkId,
    pub adapter_version: String,
    pub credential_mode: CredentialMode,
}

/// `turn` and `usage` carry the counters so far; `policy.denied` carries the egress denial.
/// Fields of the other kinds stay `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionProgressPayload {
    pub kind: ProgressKind,
    pub turns: Option<u32>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub tool_calls: Option<u32>,
    pub host: Option<String>,
    pub port: Option<u16>,
    /// Denials merged since the previous event.
    pub denials: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionWaitingPayload {
    pub reason: WaitingReason,
    pub approval_request_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionCompletedPayload {
    pub output: Value,
    pub usage: Option<ResourceUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionError {
    /// Lowercase dotted code, for example `worker.orphaned`. Only the format is checked, so stored
    /// events stay readable when the catalogue of `docs/p0/09` grows.
    pub code: String,
    pub message: String,
}

/// The fields after `error` are set by the daemon's own version of the event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionFailedPayload {
    pub error: ExecutionError,
    pub worker_spawned: Option<bool>,
    pub final_worker_seq: Option<u64>,
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
    /// Lowercase snake word, for example `daemon_restart` (04 section 11 lists 14; the worker runtime
    /// adds more). Only the format is checked. `rejected` is allowed on the daemon stream only.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionCancelledPayload {
    /// `false` is allowed only on the run stream (the `cancel_grace` timer fired, 06 section 4).
    pub confirmed: bool,
    pub final_worker_seq: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentStartedPayload {
    pub cli_version: String,
    pub model: String,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentToolCallPayload {
    pub tool_name: String,
    /// Redacted and cut to the limit of 06 section 10. The result excerpt is empty when the agent
    /// stopped before the tool had a result (`outcome = interrupted`).
    pub arguments_excerpt: String,
    pub result_excerpt: String,
    pub truncated: bool,
    pub original_bytes: Option<u64>,
    pub policy_decision: PolicyDecision,
    pub outcome: ToolOutcome,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentDelegatedPayload {
    pub child_execution_id: AgentExecutionId,
    pub parent_execution_id: AgentExecutionId,
    pub purpose: String,
    /// R2: subagent type; absent when unknown. When present: 1 to 256 bytes, no control character.
    pub subagent_name: Option<String>,
    /// R2: id of the Agent tool_use; absent when unknown. Same limits as `subagent_name`.
    pub delegation_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCompletedPayload {
    pub execution_id: AgentExecutionId,
    pub status: OutputStatus,
    pub usage: Option<ResourceUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceCreatedPayload {
    pub logical_path: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub media_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRequiredPayload {
    pub approval_request_id: Uuid,
    pub kind: ApprovalKind,
    /// Redacted preview of the command.
    pub command_preview: String,
    pub cwd: String,
    /// SHA-256 of the unredacted argv and `cwd`.
    pub command_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalGrantedPayload {
    pub approval_id: ApprovalId,
    pub approver_user_id: UserId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRejectedPayload {
    pub approval_id: ApprovalId,
    pub reason: ApprovalRejectReason,
    pub approver_user_id: Option<UserId>,
}

/// `from` is `None` for R1 (a run has no state before `created`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRunStateChangedPayload {
    pub from: Option<WorkflowRunState>,
    pub to: WorkflowRunState,
    pub sub_state: Option<RunSubState>,
    pub reason: String,
    pub actor: Actor,
    pub cancel_requested: bool,
}

/// `from` is `None` for T1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowTaskStateChangedPayload {
    pub task_id: WorkflowTaskId,
    pub from: Option<WorkflowTaskState>,
    pub to: WorkflowTaskState,
    pub execution_id: Option<AgentExecutionId>,
    pub attempt: Option<u64>,
    pub reason: String,
    pub actor: Actor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionLeaseExpiredPayload {
    pub node_id: NodeId,
    pub decision: LeaseDecision,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerStartedPayload {
    pub worker_id: WorkerId,
    /// The isolation profile actually built.
    pub isolation: IsolationProfile,
    pub pid: u32,
    /// How many entries the copy of the repository left out (WB-012 12E-14). `None` means "not reported", never 0.
    pub ignored_entries: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerExitedPayload {
    pub worker_id: WorkerId,
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
    pub duration_ms: u64,
    /// Measured by the daemon.
    pub resource_usage: Option<ResourceUsage>,
    pub final_worker_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventsDiscardedPayload {
    pub stream_id: StreamId,
    pub from_seq: u64,
    pub to_seq: u64,
    pub reason: DiscardReason,
}

// ---- heartbeat (a transport message, never stored) ----

/// Capacity of a node (04 section 7.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capacity {
    pub max_workers: u32,
    pub running_workers: u32,
    pub waiting_approval: u32,
    pub spool_used_percent: u32,
    pub disk_free_bytes: u64,
    pub health: NodeHealth,
    /// Reasons of a `degraded` node.
    pub health_reasons: Vec<DegradedReason>,
}

/// One (execution, fence, worker) triple of a heartbeat or `Hello`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningExecution {
    pub execution_id: AgentExecutionId,
    pub fence: u64,
    pub worker_id: Option<WorkerId>,
}

/// `NODE_HEARTBEAT`. It is a transport message (D-03): `PlatformEvent::new` rejects it. The type
/// exists for the proto `Heartbeat` conversion and as the payload of `EventType::NodeHeartbeat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heartbeat {
    pub capacity: Capacity,
    pub running: Vec<RunningExecution>,
}

/// One variant per `EventType`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventPayload {
    NodeRegistered(NodeRegisteredPayload),
    NodeHeartbeat(Heartbeat),
    NodeUnavailable(NodeUnavailablePayload),
    TaskCreated(TaskCreatedPayload),
    TaskDispatched(TaskDispatchedPayload),
    TaskAccepted(TaskAcceptedPayload),
    TaskRejected(TaskRejectedPayload),
    ExecutionStarted(ExecutionStartedPayload),
    ExecutionProgress(ExecutionProgressPayload),
    ExecutionWaiting(ExecutionWaitingPayload),
    ExecutionCompleted(ExecutionCompletedPayload),
    ExecutionFailed(ExecutionFailedPayload),
    ExecutionCancelled(ExecutionCancelledPayload),
    AgentStarted(AgentStartedPayload),
    AgentToolCall(AgentToolCallPayload),
    AgentDelegated(AgentDelegatedPayload),
    AgentCompleted(AgentCompletedPayload),
    EvidenceCreated(EvidenceCreatedPayload),
    ApprovalRequired(ApprovalRequiredPayload),
    ApprovalGranted(ApprovalGrantedPayload),
    ApprovalRejected(ApprovalRejectedPayload),
    WorkflowRunStateChanged(WorkflowRunStateChangedPayload),
    WorkflowTaskStateChanged(WorkflowTaskStateChangedPayload),
    ExecutionLeaseExpired(ExecutionLeaseExpiredPayload),
    WorkerStarted(WorkerStartedPayload),
    WorkerExited(WorkerExitedPayload),
    NodeAvailable(NodeAvailablePayload),
    EventsDiscarded(EventsDiscardedPayload),
}

impl EventPayload {
    pub fn event_type(&self) -> EventType {
        match self {
            Self::NodeRegistered(_) => EventType::NodeRegistered,
            Self::NodeHeartbeat(_) => EventType::NodeHeartbeat,
            Self::NodeUnavailable(_) => EventType::NodeUnavailable,
            Self::TaskCreated(_) => EventType::TaskCreated,
            Self::TaskDispatched(_) => EventType::TaskDispatched,
            Self::TaskAccepted(_) => EventType::TaskAccepted,
            Self::TaskRejected(_) => EventType::TaskRejected,
            Self::ExecutionStarted(_) => EventType::ExecutionStarted,
            Self::ExecutionProgress(_) => EventType::ExecutionProgress,
            Self::ExecutionWaiting(_) => EventType::ExecutionWaiting,
            Self::ExecutionCompleted(_) => EventType::ExecutionCompleted,
            Self::ExecutionFailed(_) => EventType::ExecutionFailed,
            Self::ExecutionCancelled(_) => EventType::ExecutionCancelled,
            Self::AgentStarted(_) => EventType::AgentStarted,
            Self::AgentToolCall(_) => EventType::AgentToolCall,
            Self::AgentDelegated(_) => EventType::AgentDelegated,
            Self::AgentCompleted(_) => EventType::AgentCompleted,
            Self::EvidenceCreated(_) => EventType::EvidenceCreated,
            Self::ApprovalRequired(_) => EventType::ApprovalRequired,
            Self::ApprovalGranted(_) => EventType::ApprovalGranted,
            Self::ApprovalRejected(_) => EventType::ApprovalRejected,
            Self::WorkflowRunStateChanged(_) => EventType::WorkflowRunStateChanged,
            Self::WorkflowTaskStateChanged(_) => EventType::WorkflowTaskStateChanged,
            Self::ExecutionLeaseExpired(_) => EventType::ExecutionLeaseExpired,
            Self::WorkerStarted(_) => EventType::WorkerStarted,
            Self::WorkerExited(_) => EventType::WorkerExited,
            Self::NodeAvailable(_) => EventType::NodeAvailable,
            Self::EventsDiscarded(_) => EventType::EventsDiscarded,
        }
    }
}

// ---- envelope (06 section 2) ----

/// The fields of 06 section 2. Plain data: `PlatformEvent::new` is what validates it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventEnvelope {
    pub event_id: EventId,
    pub event_type: EventType,
    pub schema_version: u32,
    pub organization_id: OrganizationId,
    pub workspace_id: Option<WorkspaceId>,
    pub project_id: Option<ProjectId>,
    pub workflow_run_id: Option<WorkflowRunId>,
    pub task_id: Option<WorkflowTaskId>,
    pub execution_id: Option<AgentExecutionId>,
    pub node_id: Option<NodeId>,
    pub worker_id: Option<WorkerId>,
    pub stream_id: StreamId,
    pub sequence: u64,
    pub fence: Option<u64>,
    pub occurred_at: OffsetDateTime,
    /// Set by the control plane at insert. A value sent by a producer is ignored there.
    pub recorded_at: Option<OffsetDateTime>,
    pub source: EventSource,
    pub correlation_id: Uuid,
    pub causation_id: Option<Uuid>,
}

// ---- rules ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Req {
    Required,
    Optional,
    Forbidden,
}

/// Presence of the optional envelope fields on one stream kind (06 section 2.1). `organizationId`,
/// `streamId`, `sequence` and the rest are always present by type.
struct Presence {
    workspace: Req,
    project: Req,
    run: Req,
    task: Req,
    execution: Req,
    node: Req,
    worker: Req,
}

/// Every event type of the daemon stream in 06 section 4 has a fence, so the daemon stream always
/// takes the "event about an execution" row of 2.1. The row for an event "of the node only" is
/// reached through the `node` stream.
const fn presence(kind: StreamKind) -> Presence {
    use Req::{Forbidden, Optional, Required};
    match kind {
        StreamKind::Worker => Presence {
            workspace: Required,
            project: Required,
            run: Required,
            task: Required,
            execution: Required,
            node: Required,
            worker: Required,
        },
        StreamKind::Daemon => Presence {
            workspace: Required,
            project: Required,
            run: Required,
            task: Required,
            execution: Required,
            node: Required,
            worker: Optional,
        },
        StreamKind::Run => Presence {
            workspace: Required,
            project: Required,
            run: Required,
            task: Optional,
            execution: Optional,
            node: Optional,
            worker: Forbidden,
        },
        StreamKind::Node => Presence {
            workspace: Forbidden,
            project: Forbidden,
            run: Forbidden,
            task: Forbidden,
            execution: Forbidden,
            node: Required,
            worker: Forbidden,
        },
    }
}

/// Column "Fence" of 06 section 4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FenceRule {
    Never,
    Always,
    /// Present exactly when the event has an `executionId`.
    WithExecution,
}

/// Columns "Stream" and "Fence" of 06 section 4. An empty list means "never stored".
const fn rule(t: EventType) -> (&'static [StreamKind], FenceRule) {
    use EventType as T;
    use FenceRule::{Always, Never, WithExecution};
    use StreamKind::{Daemon, Node, Run, Worker};
    match t {
        T::NodeRegistered | T::NodeUnavailable | T::NodeAvailable => (&[Node], Never),
        T::NodeHeartbeat => (&[], Never),
        T::TaskCreated => (&[Run], Never),
        T::TaskDispatched => (&[Run], Always),
        T::TaskAccepted | T::TaskRejected => (&[Daemon], Always),
        T::ExecutionStarted
        | T::ExecutionWaiting
        | T::ExecutionCompleted
        | T::AgentStarted
        | T::AgentToolCall
        | T::AgentDelegated
        | T::AgentCompleted
        | T::ApprovalRequired => (&[Worker], Always),
        T::ExecutionProgress | T::ExecutionFailed | T::EvidenceCreated => {
            (&[Worker, Daemon], Always)
        }
        T::ExecutionCancelled => (&[Worker, Daemon, Run], Always),
        T::ApprovalGranted | T::ApprovalRejected | T::ExecutionLeaseExpired => (&[Run], Always),
        T::WorkflowRunStateChanged => (&[Run], Never),
        T::WorkflowTaskStateChanged => (&[Run], WithExecution),
        T::WorkerStarted | T::WorkerExited | T::EventsDiscarded => (&[Daemon], Always),
    }
}

/// `^[a-z][a-z0-9_]*$`, checked by hand (WB-001 D2).
fn valid_failure_reason(reason: &str) -> bool {
    reason
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_lowercase)
        && reason.bytes().all(code_byte)
}

/// `^[a-z][a-z0-9_]*(\.[a-z0-9_]+)*$`, checked by hand (no regex crate in the domain).
fn valid_error_code(code: &str) -> bool {
    let mut segments = code.split('.');
    let first_ok = segments.next().is_some_and(|s| {
        s.as_bytes().first().is_some_and(u8::is_ascii_lowercase) && s.bytes().all(code_byte)
    });
    first_ok && segments.all(|s| !s.is_empty() && s.bytes().all(code_byte))
}

fn code_byte(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'
}

// ---- errors ----

/// Why an event was refused. Messages name fields and vocabulary values; they never echo input text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventError {
    /// `NODE_HEARTBEAT` is a transport message and is never stored (D-03).
    HeartbeatNotStored,
    PayloadTypeMismatch {
        envelope: EventType,
        payload: EventType,
    },
    TypeNotAllowedOnStream {
        event_type: EventType,
        kind: StreamKind,
    },
    /// The stream kind requires this envelope field and it is absent.
    MissingField(&'static str),
    /// The stream kind or the event type forbids this envelope field and it is present.
    UnexpectedField(&'static str),
    /// `policy.denied` only on `daemon`; `turn` and `usage` only on `worker`.
    ProgressKindNotAllowed {
        kind: ProgressKind,
        stream: StreamKind,
    },
    /// `EXECUTION_CANCELLED.confirmed = false` is allowed only on the run stream.
    UnconfirmedCancelOffRunStream { stream: StreamKind },
    /// `EXECUTION_FAILED.error.code` is not lowercase dotted.
    InvalidErrorCode,
    /// `EXECUTION_FAILED.reason` does not match `^[a-z][a-z0-9_]*$`.
    InvalidFailureReason,
    /// `sequence` or `schemaVersion` is below 1 (06 section 2).
    BelowOne(&'static str),
    /// `correlationId` is not the run id (the node id on the node stream).
    CorrelationIdMismatch,
    /// `source.type` is not allowed for the stream kind (06 section 3).
    SourceNotAllowedOnStream {
        source: SourceType,
        stream: StreamKind,
    },
    /// A run-stream event type with a fence needs an `executionId` (06 section 2.1).
    FencedRunEventWithoutExecution,
    /// `EVIDENCE_CREATED.logicalPath` has the `_daemon/` prefix on the worker stream, or lacks it on
    /// the daemon stream (06 section 4).
    EvidencePathPrefixMismatch { stream: StreamKind },
    /// A payload field that only a daemon may set is present off the daemon stream.
    DaemonOnlyField {
        field: &'static str,
        stream: StreamKind,
    },
    /// A node-supplied counter stored in a `bigint` column is above `i64::MAX` (WB-001 D25).
    ExceedsI64Max(&'static str),
    /// A node-supplied counter stored in an `integer` column is above `i32::MAX` (WB-001 D25).
    ExceedsI32Max(&'static str),
    /// `fence` is 0 on a worker or daemon stream. 0 is legitimate on the run stream (D25).
    FenceBelowOne { stream: StreamKind },
    /// `EVIDENCE_CREATED.logicalPath` breaks the path rules of WB-001 D20.
    InvalidLogicalPath,
    /// A SHA-256 field is not 64 lowercase hex characters (D20). The name is the wire field.
    InvalidSha256(&'static str),
    /// `EVIDENCE_CREATED.mediaType` is empty, too long or has a control character (D20).
    InvalidMediaType,
    /// `AGENT_DELEGATED.subagentName` or `delegationRef` is present but empty, above 256 bytes or
    /// has a control character (R2). The name is the wire field.
    InvalidDelegationField(&'static str),
}

impl fmt::Display for EventError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HeartbeatNotStored => f.write_str("NODE_HEARTBEAT is never stored"),
            Self::PayloadTypeMismatch { envelope, payload } => {
                write!(f, "payload of {payload} under eventType {envelope}")
            }
            Self::TypeNotAllowedOnStream { event_type, kind } => {
                write!(f, "{event_type} is not allowed on a {kind} stream")
            }
            Self::MissingField(name) => write!(f, "missing envelope field {name}"),
            Self::UnexpectedField(name) => write!(f, "envelope field {name} must be absent"),
            Self::ProgressKindNotAllowed { kind, stream } => {
                write!(
                    f,
                    "EXECUTION_PROGRESS kind {kind} is not allowed on a {stream} stream"
                )
            }
            Self::UnconfirmedCancelOffRunStream { stream } => {
                write!(
                    f,
                    "EXECUTION_CANCELLED confirmed=false is not allowed on a {stream} stream"
                )
            }
            Self::InvalidErrorCode => {
                f.write_str("EXECUTION_FAILED error.code is not lowercase dotted")
            }
            Self::InvalidFailureReason => {
                f.write_str("EXECUTION_FAILED reason is not a lowercase snake word")
            }
            Self::BelowOne(name) => write!(f, "{name} must be at least 1"),
            Self::CorrelationIdMismatch => {
                f.write_str("correlationId is not the run id (the node id on a node stream)")
            }
            Self::SourceNotAllowedOnStream { source, stream } => {
                write!(
                    f,
                    "source.type {source} is not allowed on a {stream} stream"
                )
            }
            Self::FencedRunEventWithoutExecution => {
                f.write_str("a fenced run-stream event needs executionId")
            }
            Self::EvidencePathPrefixMismatch { stream } => {
                write!(
                    f,
                    "EVIDENCE_CREATED logicalPath has the wrong prefix for a {stream} stream"
                )
            }
            Self::DaemonOnlyField { field, stream } => {
                write!(
                    f,
                    "payload field {field} is allowed only on a daemon stream, not {stream}"
                )
            }
            Self::ExceedsI64Max(name) => write!(f, "{name} is above i64::MAX"),
            Self::ExceedsI32Max(name) => write!(f, "{name} is above i32::MAX"),
            Self::FenceBelowOne { stream } => {
                write!(f, "fence must be at least 1 on a {stream} stream")
            }
            Self::InvalidLogicalPath => f.write_str(
                "EVIDENCE_CREATED logicalPath must be a relative path of 1 to 1024 bytes, with \
                 segments of 1 to 255 bytes, no . or .. segment, no backslash and no control character",
            ),
            Self::InvalidSha256(name) => {
                write!(f, "{name} must be 64 lowercase hex characters")
            }
            Self::InvalidMediaType => f.write_str(
                "EVIDENCE_CREATED mediaType must be 1 to 255 bytes with no control character",
            ),
            Self::InvalidDelegationField(name) => write!(
                f,
                "AGENT_DELEGATED {name} must be 1 to 256 bytes with no control character when present"
            ),
        }
    }
}

impl std::error::Error for EventError {}

// ---- the event ----

/// A validated event. Fields are private so that `new` is the only way to build one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformEvent {
    envelope: EventEnvelope,
    payload: EventPayload,
    kind: StreamKind,
}

fn check(name: &'static str, req: Req, present: bool) -> Result<(), EventError> {
    match (req, present) {
        (Req::Required, false) => Err(EventError::MissingField(name)),
        (Req::Forbidden, true) => Err(EventError::UnexpectedField(name)),
        _ => Ok(()),
    }
}

fn daemon_only(field: &'static str, stream: StreamKind) -> EventError {
    EventError::DaemonOnlyField { field, stream }
}

/// Counters stored in a `bigint` column (D25).
fn at_most_i64(name: &'static str, v: u64) -> Result<(), EventError> {
    if i64::try_from(v).is_err() {
        return Err(EventError::ExceedsI64Max(name));
    }
    Ok(())
}

/// Counters stored in an `integer` column (D25).
fn at_most_i32(name: &'static str, v: u64) -> Result<(), EventError> {
    if i32::try_from(v).is_err() {
        return Err(EventError::ExceedsI32Max(name));
    }
    Ok(())
}

/// 64 lowercase hex characters (D20).
fn valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// D20: 1 to 1024 bytes, relative, segments of 1 to 255 bytes that are not `.` or `..`, no backslash,
/// no control character (U+0000 to U+001F, U+007F, U+0080 to U+009F). Returns the first segment.
fn logical_path_first_segment(path: &str) -> Option<&str> {
    if path.is_empty()
        || path.len() > 1024
        || path.contains('\\')
        || path.chars().any(char::is_control)
    {
        return None;
    }
    let mut segments = path.split('/');
    let first = segments.clone().next();
    segments
        .all(|s| (1..=255).contains(&s.len()) && s != "." && s != "..")
        .then_some(first)
        .flatten()
}

impl PlatformEvent {
    /// The only constructor. `kind` is the kind of the stream the event travels on.
    pub fn new(
        envelope: EventEnvelope,
        payload: EventPayload,
        kind: StreamKind,
    ) -> Result<Self, EventError> {
        let event_type = envelope.event_type;
        if payload.event_type() != event_type {
            return Err(EventError::PayloadTypeMismatch {
                envelope: event_type,
                payload: payload.event_type(),
            });
        }
        let (kinds, fence_rule) = rule(event_type);
        if event_type == EventType::NodeHeartbeat {
            return Err(EventError::HeartbeatNotStored);
        }
        if !kinds.contains(&kind) {
            return Err(EventError::TypeNotAllowedOnStream { event_type, kind });
        }

        if envelope.sequence < 1 {
            return Err(EventError::BelowOne("sequence"));
        }
        at_most_i64("sequence", envelope.sequence)?;
        if envelope.schema_version < 1 {
            return Err(EventError::BelowOne("schemaVersion"));
        }
        let source_ok = match kind {
            StreamKind::Worker => {
                matches!(envelope.source.kind, SourceType::Worker | SourceType::Agent)
            }
            StreamKind::Daemon => envelope.source.kind == SourceType::Daemon,
            StreamKind::Run | StreamKind::Node => envelope.source.kind == SourceType::Platform,
        };
        if !source_ok {
            return Err(EventError::SourceNotAllowedOnStream {
                source: envelope.source.kind,
                stream: kind,
            });
        }

        let p = presence(kind);
        check("workspaceId", p.workspace, envelope.workspace_id.is_some())?;
        check("projectId", p.project, envelope.project_id.is_some())?;
        check("workflowRunId", p.run, envelope.workflow_run_id.is_some())?;
        check("taskId", p.task, envelope.task_id.is_some())?;
        check("executionId", p.execution, envelope.execution_id.is_some())?;
        check("nodeId", p.node, envelope.node_id.is_some())?;
        check("workerId", p.worker, envelope.worker_id.is_some())?;

        let fence_req = match fence_rule {
            FenceRule::Never => Req::Forbidden,
            FenceRule::Always => Req::Required,
            FenceRule::WithExecution if envelope.execution_id.is_some() => Req::Required,
            FenceRule::WithExecution => Req::Forbidden,
        };
        check("fence", fence_req, envelope.fence.is_some())?;
        if let Some(fence) = envelope.fence {
            at_most_i64("fence", fence)?;
            // Fence 0 is legitimate on the run stream: no execution yet (D25, 06 section 2.1).
            if fence < 1 && matches!(kind, StreamKind::Worker | StreamKind::Daemon) {
                return Err(EventError::FenceBelowOne { stream: kind });
            }
        }

        let correlation_ok = if kind == StreamKind::Node {
            envelope.node_id.map(|i| i.as_uuid())
        } else {
            envelope.workflow_run_id.map(|i| i.as_uuid())
        } == Some(envelope.correlation_id);
        if !correlation_ok {
            return Err(EventError::CorrelationIdMismatch);
        }
        if kind == StreamKind::Run
            && fence_rule == FenceRule::Always
            && envelope.execution_id.is_none()
        {
            return Err(EventError::FencedRunEventWithoutExecution);
        }

        match &payload {
            EventPayload::ExecutionProgress(p) => {
                let allowed = match p.kind {
                    ProgressKind::PolicyDenied => kind == StreamKind::Daemon,
                    ProgressKind::Turn | ProgressKind::Usage => kind == StreamKind::Worker,
                };
                if !allowed {
                    return Err(EventError::ProgressKindNotAllowed {
                        kind: p.kind,
                        stream: kind,
                    });
                }
            }
            EventPayload::ExecutionCancelled(p) => {
                if let Some(seq) = p.final_worker_seq {
                    at_most_i64("finalWorkerSeq", seq)?;
                }
                if !p.confirmed && kind != StreamKind::Run {
                    return Err(EventError::UnconfirmedCancelOffRunStream { stream: kind });
                }
                if p.final_worker_seq.is_some() && kind != StreamKind::Daemon {
                    return Err(daemon_only("finalWorkerSeq", kind));
                }
            }
            EventPayload::ExecutionFailed(p) => {
                if let Some(seq) = p.final_worker_seq {
                    at_most_i64("finalWorkerSeq", seq)?;
                }
                if !valid_error_code(&p.error.code) {
                    return Err(EventError::InvalidErrorCode);
                }
                if p.reason
                    .as_deref()
                    .is_some_and(|r| !valid_failure_reason(r))
                {
                    return Err(EventError::InvalidFailureReason);
                }
                if kind != StreamKind::Daemon {
                    let field = if p.worker_spawned.is_some() {
                        Some("workerSpawned")
                    } else if p.final_worker_seq.is_some() {
                        Some("finalWorkerSeq")
                    } else if p.exit_code.is_some() {
                        Some("exitCode")
                    } else if p.signal.is_some() {
                        Some("signal")
                    } else if p.reason.as_deref() == Some("rejected") {
                        Some("reason")
                    } else {
                        None
                    };
                    if let Some(field) = field {
                        return Err(daemon_only(field, kind));
                    }
                }
            }
            EventPayload::EvidenceCreated(p) => {
                let first = logical_path_first_segment(&p.logical_path)
                    .ok_or(EventError::InvalidLogicalPath)?;
                if !valid_sha256(&p.sha256) {
                    return Err(EventError::InvalidSha256("sha256"));
                }
                at_most_i64("sizeBytes", p.size_bytes)?;
                if !(1..=255).contains(&p.media_type.len())
                    || p.media_type.chars().any(char::is_control)
                {
                    return Err(EventError::InvalidMediaType);
                }
                let daemon_path = first == "_daemon";
                if daemon_path != (kind == StreamKind::Daemon) {
                    return Err(EventError::EvidencePathPrefixMismatch { stream: kind });
                }
                if kind == StreamKind::Daemon && envelope.worker_id.is_none() {
                    return Err(EventError::MissingField("workerId"));
                }
            }
            EventPayload::AgentDelegated(p) => {
                for (name, v) in [
                    ("subagentName", &p.subagent_name),
                    ("delegationRef", &p.delegation_ref),
                ] {
                    if let Some(v) = v
                        && (!(1..=256).contains(&v.len()) || v.chars().any(char::is_control))
                    {
                        return Err(EventError::InvalidDelegationField(name));
                    }
                }
            }
            EventPayload::ApprovalRequired(p) => {
                if !valid_sha256(&p.command_sha256) {
                    return Err(EventError::InvalidSha256("commandSha256"));
                }
            }
            EventPayload::TaskDispatched(p) => at_most_i32("attempt", p.attempt)?,
            EventPayload::WorkflowTaskStateChanged(p) => {
                if let Some(attempt) = p.attempt {
                    at_most_i32("attempt", attempt)?;
                }
            }
            EventPayload::WorkerExited(p) => at_most_i64("finalWorkerSeq", p.final_worker_seq)?,
            EventPayload::EventsDiscarded(p) => {
                at_most_i64("fromSeq", p.from_seq)?;
                at_most_i64("toSeq", p.to_seq)?;
            }
            _ => {}
        }

        Ok(Self {
            envelope,
            payload,
            kind,
        })
    }

    pub fn envelope(&self) -> &EventEnvelope {
        &self.envelope
    }

    pub fn payload(&self) -> &EventPayload {
        &self.payload
    }

    pub fn stream_kind(&self) -> StreamKind {
        self.kind
    }

    pub fn event_type(&self) -> EventType {
        self.envelope.event_type
    }

    pub fn into_parts(self) -> (EventEnvelope, EventPayload, StreamKind) {
        (self.envelope, self.payload, self.kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use EventType as T;
    use StreamKind::{Daemon, Node, Run, Worker};

    /// Hand-written copy of the "Stream" column of 06 section 4, independent of `rule`.
    /// The last field is true when the event has a fence on every stream it travels on.
    const TABLE: &[(EventType, &[StreamKind], bool)] = &[
        (T::NodeRegistered, &[Node], false),
        (T::NodeUnavailable, &[Node], false),
        (T::TaskCreated, &[Run], false),
        (T::TaskDispatched, &[Run], true),
        (T::TaskAccepted, &[Daemon], true),
        (T::TaskRejected, &[Daemon], true),
        (T::ExecutionStarted, &[Worker], true),
        (T::ExecutionProgress, &[Worker, Daemon], true),
        (T::ExecutionWaiting, &[Worker], true),
        (T::ExecutionCompleted, &[Worker], true),
        (T::ExecutionFailed, &[Worker, Daemon], true),
        (T::ExecutionCancelled, &[Worker, Daemon, Run], true),
        (T::AgentStarted, &[Worker], true),
        (T::AgentToolCall, &[Worker], true),
        (T::AgentDelegated, &[Worker], true),
        (T::AgentCompleted, &[Worker], true),
        (T::EvidenceCreated, &[Worker, Daemon], true),
        (T::ApprovalRequired, &[Worker], true),
        (T::ApprovalGranted, &[Run], true),
        (T::ApprovalRejected, &[Run], true),
        (T::WorkflowRunStateChanged, &[Run], false),
        (T::WorkflowTaskStateChanged, &[Run], true),
        (T::ExecutionLeaseExpired, &[Run], true),
        (T::WorkerStarted, &[Daemon], true),
        (T::WorkerExited, &[Daemon], true),
        (T::NodeAvailable, &[Node], false),
        (T::EventsDiscarded, &[Daemon], true),
    ];

    type Mutate = fn(&mut EventEnvelope);
    type MutateFailed = fn(&mut ExecutionFailedPayload);

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn now() -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH
    }

    fn usage() -> ResourceUsage {
        ResourceUsage {
            wall_clock_ms: 1,
            cpu_ms: None,
            max_rss_bytes: None,
            models: vec![],
            cost_micro_usd: None,
            turns: Some(1),
            tool_calls: 0,
            tool_calls_denied: 0,
            subagents: 0,
            attribution: UsageAttribution::Unavailable,
        }
    }

    fn actor() -> Actor {
        Actor {
            kind: ActorKind::System,
            id: "orchestrator".into(),
        }
    }

    fn capacity() -> Capacity {
        Capacity {
            max_workers: 4,
            running_workers: 1,
            waiting_approval: 0,
            spool_used_percent: 3,
            disk_free_bytes: 1 << 30,
            health: NodeHealth::Degraded,
            health_reasons: vec![DegradedReason::DiskLow],
        }
    }

    /// A valid payload of type `t`. `kind` picks the stream-dependent vocabulary.
    fn payload(t: EventType, kind: StreamKind) -> EventPayload {
        use EventPayload as P;
        match t {
            T::NodeRegistered => P::NodeRegistered(NodeRegisteredPayload {
                kind: NodeKind::Personal,
                owner_user_id: Some(UserId::from_uuid(id(1))),
                cert_serial: "01ab".into(),
            }),
            T::NodeHeartbeat => P::NodeHeartbeat(Heartbeat {
                capacity: capacity(),
                running: vec![RunningExecution {
                    execution_id: AgentExecutionId::from_uuid(id(2)),
                    fence: 1,
                    worker_id: None,
                }],
            }),
            T::NodeUnavailable => P::NodeUnavailable(NodeUnavailablePayload {
                reason: NodeUnavailableReason::MissedHeartbeats,
            }),
            T::TaskCreated => P::TaskCreated(TaskCreatedPayload {
                task_key: "build".into(),
                depends_on: vec!["setup".into()],
            }),
            T::TaskDispatched => P::TaskDispatched(TaskDispatchedPayload {
                node_id: NodeId::from_uuid(id(3)),
                attempt: 1,
                command_id: CommandId::from_uuid(id(4)),
                lease_expires_at: now(),
            }),
            T::TaskAccepted => P::TaskAccepted(TaskAcceptedPayload {
                command_id: CommandId::from_uuid(id(4)),
            }),
            T::TaskRejected => P::TaskRejected(TaskRejectedPayload {
                command_id: CommandId::from_uuid(id(4)),
                reason: TaskRejectedReason::Capacity,
            }),
            T::ExecutionStarted => P::ExecutionStarted(ExecutionStartedPayload {
                framework_id: AgentFrameworkId::parse("claude-code").unwrap(),
                adapter_version: "1".into(),
                credential_mode: CredentialMode::CliLogin,
            }),
            T::ExecutionProgress if kind == Daemon => {
                P::ExecutionProgress(ExecutionProgressPayload {
                    kind: ProgressKind::PolicyDenied,
                    turns: None,
                    input_tokens: None,
                    output_tokens: None,
                    tool_calls: None,
                    host: Some("example.test".into()),
                    port: Some(443),
                    denials: Some(2),
                })
            }
            T::ExecutionProgress => P::ExecutionProgress(ExecutionProgressPayload {
                kind: ProgressKind::Turn,
                turns: Some(1),
                input_tokens: Some(10),
                output_tokens: Some(20),
                tool_calls: Some(0),
                host: None,
                port: None,
                denials: None,
            }),
            T::ExecutionWaiting => P::ExecutionWaiting(ExecutionWaitingPayload {
                reason: WaitingReason::Approval,
                approval_request_id: id(5),
            }),
            T::ExecutionCompleted => P::ExecutionCompleted(ExecutionCompletedPayload {
                output: serde_json::json!({"text": "ok"}),
                usage: Some(usage()),
            }),
            T::ExecutionFailed => P::ExecutionFailed(failed("worker.orphaned")),
            T::ExecutionCancelled => P::ExecutionCancelled(ExecutionCancelledPayload {
                confirmed: true,
                final_worker_seq: None,
            }),
            T::AgentStarted => P::AgentStarted(AgentStartedPayload {
                cli_version: "2".into(),
                model: "m".into(),
                capabilities: vec!["subagents".into()],
            }),
            T::AgentToolCall => P::AgentToolCall(AgentToolCallPayload {
                tool_name: "bash".into(),
                arguments_excerpt: "{}".into(),
                result_excerpt: "ok".into(),
                truncated: false,
                original_bytes: None,
                policy_decision: PolicyDecision::Allowed,
                outcome: ToolOutcome::Completed,
                duration_ms: 5,
            }),
            T::AgentDelegated => P::AgentDelegated(AgentDelegatedPayload {
                child_execution_id: AgentExecutionId::from_uuid(id(6)),
                parent_execution_id: AgentExecutionId::from_uuid(id(2)),
                purpose: "review".into(),
                subagent_name: None,
                delegation_ref: None,
            }),
            T::AgentCompleted => P::AgentCompleted(AgentCompletedPayload {
                execution_id: AgentExecutionId::from_uuid(id(6)),
                status: OutputStatus::Completed,
                usage: None,
            }),
            T::EvidenceCreated => P::EvidenceCreated(EvidenceCreatedPayload {
                logical_path: if kind == Daemon {
                    "_daemon/execution-log.jsonl".into()
                } else {
                    "out/result.json".into()
                },
                sha256: "00".repeat(32),
                size_bytes: 2,
                media_type: "application/json".into(),
            }),
            T::ApprovalRequired => P::ApprovalRequired(ApprovalRequiredPayload {
                approval_request_id: id(5),
                kind: ApprovalKind::ShellCommand,
                command_preview: "ls".into(),
                cwd: "/w".into(),
                command_sha256: "11".repeat(32),
            }),
            T::ApprovalGranted => P::ApprovalGranted(ApprovalGrantedPayload {
                approval_id: ApprovalId::from_uuid(id(7)),
                approver_user_id: UserId::from_uuid(id(1)),
            }),
            T::ApprovalRejected => P::ApprovalRejected(ApprovalRejectedPayload {
                approval_id: ApprovalId::from_uuid(id(7)),
                reason: ApprovalRejectReason::Expired,
                approver_user_id: None,
            }),
            T::WorkflowRunStateChanged => {
                P::WorkflowRunStateChanged(WorkflowRunStateChangedPayload {
                    from: None,
                    to: WorkflowRunState::Created,
                    sub_state: None,
                    reason: "submit".into(),
                    actor: actor(),
                    cancel_requested: false,
                })
            }
            T::WorkflowTaskStateChanged => {
                P::WorkflowTaskStateChanged(WorkflowTaskStateChangedPayload {
                    task_id: WorkflowTaskId::from_uuid(id(8)),
                    from: Some(WorkflowTaskState::Pending),
                    to: WorkflowTaskState::Running,
                    execution_id: Some(AgentExecutionId::from_uuid(id(2))),
                    attempt: Some(1),
                    reason: "dispatch".into(),
                    actor: actor(),
                })
            }
            T::ExecutionLeaseExpired => P::ExecutionLeaseExpired(ExecutionLeaseExpiredPayload {
                node_id: NodeId::from_uuid(id(3)),
                decision: LeaseDecision::Suspend,
            }),
            T::WorkerStarted => P::WorkerStarted(WorkerStartedPayload {
                worker_id: WorkerId::from_uuid(id(9)),
                isolation: IsolationProfile::Process,
                pid: 42,
                ignored_entries: Some(3),
            }),
            T::WorkerExited => P::WorkerExited(WorkerExitedPayload {
                worker_id: WorkerId::from_uuid(id(9)),
                exit_code: Some(0),
                signal: None,
                duration_ms: 10,
                resource_usage: Some(usage()),
                final_worker_seq: 7,
            }),
            T::NodeAvailable => P::NodeAvailable(NodeAvailablePayload {}),
            T::EventsDiscarded => P::EventsDiscarded(EventsDiscardedPayload {
                stream_id: StreamId::from_uuid(id(10)),
                from_seq: 1,
                to_seq: 3,
                reason: DiscardReason::Fenced,
            }),
        }
    }

    fn failed(code: &str) -> ExecutionFailedPayload {
        ExecutionFailedPayload {
            error: ExecutionError {
                code: code.into(),
                message: "m".into(),
            },
            worker_spawned: None,
            final_worker_seq: None,
            exit_code: None,
            signal: None,
            reason: None,
        }
    }

    /// A valid envelope for `t` on `kind`, built from the 06 section 2.1 table alone.
    fn envelope(t: EventType, kind: StreamKind, fence: bool) -> EventEnvelope {
        let full = matches!(kind, Worker | Daemon);
        let run = kind == Run;
        EventEnvelope {
            event_id: EventId::from_uuid(id(100)),
            event_type: t,
            schema_version: 1,
            organization_id: OrganizationId::from_uuid(id(11)),
            workspace_id: (full || run).then(|| WorkspaceId::from_uuid(id(12))),
            project_id: (full || run).then(|| ProjectId::from_uuid(id(13))),
            workflow_run_id: (full || run).then(|| WorkflowRunId::from_uuid(id(14))),
            task_id: full.then(|| WorkflowTaskId::from_uuid(id(8))),
            execution_id: (full || (run && fence)).then(|| AgentExecutionId::from_uuid(id(2))),
            node_id: (full || kind == Node).then(|| NodeId::from_uuid(id(3))),
            // The daemon version of EVIDENCE_CREATED carries the worker id (06 section 4).
            worker_id: (kind == Worker || (kind == Daemon && t == T::EvidenceCreated))
                .then(|| WorkerId::from_uuid(id(9))),
            stream_id: StreamId::from_uuid(id(15)),
            sequence: 1,
            fence: fence.then_some(1),
            occurred_at: now(),
            recorded_at: None,
            source: EventSource {
                kind: match kind {
                    Worker => SourceType::Worker,
                    Daemon => SourceType::Daemon,
                    Run | Node => SourceType::Platform,
                },
                id: "p".into(),
            },
            correlation_id: if kind == Node { id(3) } else { id(14) },
            causation_id: None,
        }
    }

    fn build(t: EventType, kind: StreamKind) -> Result<PlatformEvent, EventError> {
        let fence = TABLE.iter().find(|r| r.0 == t).is_some_and(|r| r.2);
        PlatformEvent::new(envelope(t, kind, fence), payload(t, kind), kind)
    }

    #[test]
    fn there_are_28_event_types_and_each_name_round_trips() {
        assert_eq!(EventType::ALL.len(), 28);
        for t in EventType::ALL {
            assert_eq!(t.as_str().parse::<EventType>().unwrap(), *t);
            assert_eq!(payload(*t, Worker).event_type(), *t);
        }
        assert!("execution_started".parse::<EventType>().is_err());
        assert!("".parse::<EventType>().is_err());
        assert_eq!(EventType::NodeAvailable.as_str(), "NODE_AVAILABLE");
        let kinds: Vec<_> = StreamKind::ALL.iter().map(|k| k.as_str()).collect();
        assert_eq!(kinds, ["worker", "daemon", "run", "node"]);
    }

    #[test]
    fn the_table_covers_every_stored_type_once() {
        assert_eq!(TABLE.len(), 27);
        for t in EventType::ALL.iter().filter(|t| **t != T::NodeHeartbeat) {
            assert_eq!(TABLE.iter().filter(|r| r.0 == *t).count(), 1, "{t}");
        }
    }

    #[test]
    fn every_stored_type_is_accepted_on_each_stream_the_table_allows() {
        for (t, kinds, _) in TABLE {
            for kind in *kinds {
                let e = build(*t, *kind).unwrap_or_else(|e| panic!("{t} on {kind}: {e}"));
                assert_eq!(e.event_type(), *t);
                assert_eq!(e.stream_kind(), *kind);
                assert_eq!(e.payload().event_type(), *t);
            }
        }
    }

    #[test]
    fn every_stored_type_is_refused_on_each_stream_the_table_does_not_allow() {
        for (t, kinds, _) in TABLE {
            for kind in StreamKind::ALL.iter().filter(|k| !kinds.contains(k)) {
                // Build the envelope for an allowed stream so only the stream kind is wrong.
                let fence = TABLE.iter().find(|r| r.0 == *t).is_some_and(|r| r.2);
                let r = PlatformEvent::new(envelope(*t, *kind, fence), payload(*t, *kind), *kind);
                assert_eq!(
                    r.unwrap_err(),
                    EventError::TypeNotAllowedOnStream {
                        event_type: *t,
                        kind: *kind
                    },
                    "{t} on {kind}"
                );
            }
        }
    }

    #[test]
    fn heartbeat_is_never_stored() {
        for kind in StreamKind::ALL {
            let r = PlatformEvent::new(
                envelope(T::NodeHeartbeat, *kind, false),
                payload(T::NodeHeartbeat, *kind),
                *kind,
            );
            assert_eq!(r.unwrap_err(), EventError::HeartbeatNotStored, "{kind}");
        }
    }

    #[test]
    fn payload_must_match_event_type() {
        let r = PlatformEvent::new(
            envelope(T::TaskAccepted, Daemon, true),
            payload(T::TaskRejected, Daemon),
            Daemon,
        );
        assert_eq!(
            r.unwrap_err(),
            EventError::PayloadTypeMismatch {
                envelope: T::TaskAccepted,
                payload: T::TaskRejected
            }
        );
    }

    // One broken envelope per stream kind (A-23).

    #[test]
    fn worker_stream_needs_every_tenancy_field() {
        let t = T::ExecutionStarted;
        let cases: [(&str, Mutate); 7] = [
            ("workspaceId", |e| e.workspace_id = None),
            ("projectId", |e| e.project_id = None),
            ("workflowRunId", |e| e.workflow_run_id = None),
            ("taskId", |e| e.task_id = None),
            ("executionId", |e| e.execution_id = None),
            ("nodeId", |e| e.node_id = None),
            ("workerId", |e| e.worker_id = None),
        ];
        for (name, strip) in cases {
            let mut e = envelope(t, Worker, true);
            strip(&mut e);
            let r = PlatformEvent::new(e, payload(t, Worker), Worker);
            assert_eq!(r.unwrap_err(), EventError::MissingField(name));
        }
        let mut e = envelope(t, Worker, true);
        e.fence = None;
        let r = PlatformEvent::new(e, payload(t, Worker), Worker);
        assert_eq!(r.unwrap_err(), EventError::MissingField("fence"));
    }

    #[test]
    fn daemon_stream_needs_execution_fields_but_not_a_worker() {
        let t = T::TaskAccepted;
        let mut e = envelope(t, Daemon, true);
        e.worker_id = Some(WorkerId::from_uuid(id(9)));
        assert!(PlatformEvent::new(e, payload(t, Daemon), Daemon).is_ok());

        // An execution event must not shed its tenancy fields to look like a node-only event.
        let mut e = envelope(t, Daemon, true);
        e.workspace_id = None;
        e.project_id = None;
        e.workflow_run_id = None;
        e.task_id = None;
        e.execution_id = None;
        e.fence = None;
        let r = PlatformEvent::new(e, payload(t, Daemon), Daemon);
        assert_eq!(r.unwrap_err(), EventError::MissingField("workspaceId"));

        let mut e = envelope(t, Daemon, true);
        e.node_id = None;
        let r = PlatformEvent::new(e, payload(t, Daemon), Daemon);
        assert_eq!(r.unwrap_err(), EventError::MissingField("nodeId"));
    }

    #[test]
    fn run_stream_has_no_worker_and_needs_run_scope() {
        let t = T::ApprovalGranted;
        let mut e = envelope(t, Run, true);
        e.worker_id = Some(WorkerId::from_uuid(id(9)));
        let r = PlatformEvent::new(e, payload(t, Run), Run);
        assert_eq!(r.unwrap_err(), EventError::UnexpectedField("workerId"));

        let mut e = envelope(t, Run, true);
        e.workflow_run_id = None;
        let r = PlatformEvent::new(e, payload(t, Run), Run);
        assert_eq!(r.unwrap_err(), EventError::MissingField("workflowRunId"));

        let mut e = envelope(t, Run, true);
        e.project_id = None;
        let r = PlatformEvent::new(e, payload(t, Run), Run);
        assert_eq!(r.unwrap_err(), EventError::MissingField("projectId"));
    }

    #[test]
    fn node_stream_carries_only_org_and_node() {
        let t = T::NodeRegistered;
        let strip: [(&str, Mutate); 6] = [
            ("workspaceId", |e| {
                e.workspace_id = Some(WorkspaceId::from_uuid(id(12)))
            }),
            ("projectId", |e| {
                e.project_id = Some(ProjectId::from_uuid(id(13)))
            }),
            ("workflowRunId", |e| {
                e.workflow_run_id = Some(WorkflowRunId::from_uuid(id(14)))
            }),
            ("taskId", |e| {
                e.task_id = Some(WorkflowTaskId::from_uuid(id(8)))
            }),
            ("executionId", |e| {
                e.execution_id = Some(AgentExecutionId::from_uuid(id(2)))
            }),
            ("workerId", |e| {
                e.worker_id = Some(WorkerId::from_uuid(id(9)))
            }),
        ];
        for (name, add) in strip {
            let mut e = envelope(t, Node, false);
            add(&mut e);
            let r = PlatformEvent::new(e, payload(t, Node), Node);
            assert_eq!(r.unwrap_err(), EventError::UnexpectedField(name));
        }
        let mut e = envelope(t, Node, false);
        e.fence = Some(1);
        let r = PlatformEvent::new(e, payload(t, Node), Node);
        assert_eq!(r.unwrap_err(), EventError::UnexpectedField("fence"));

        let mut e = envelope(t, Node, false);
        e.node_id = None;
        let r = PlatformEvent::new(e, payload(t, Node), Node);
        assert_eq!(r.unwrap_err(), EventError::MissingField("nodeId"));
    }

    #[test]
    fn fence_follows_the_event_type() {
        // Never: TASK_CREATED and WORKFLOW_RUN_STATE_CHANGED refuse a fence.
        for t in [T::TaskCreated, T::WorkflowRunStateChanged] {
            let r = PlatformEvent::new(envelope(t, Run, true), payload(t, Run), Run);
            assert_eq!(r.unwrap_err(), EventError::UnexpectedField("fence"), "{t}");
        }
        // Always: TASK_DISPATCHED needs one.
        let t = T::TaskDispatched;
        let r = PlatformEvent::new(envelope(t, Run, false), payload(t, Run), Run);
        assert_eq!(r.unwrap_err(), EventError::MissingField("fence"));
        // WORKFLOW_TASK_STATE_CHANGED: a fence exactly when there is an execution.
        let t = T::WorkflowTaskStateChanged;
        assert!(build(t, Run).is_ok());
        let mut e = envelope(t, Run, false);
        e.execution_id = None;
        assert!(PlatformEvent::new(e, payload(t, Run), Run).is_ok());
        let mut e = envelope(t, Run, true);
        e.fence = None;
        let r = PlatformEvent::new(e, payload(t, Run), Run);
        assert_eq!(r.unwrap_err(), EventError::MissingField("fence"));
        let mut e = envelope(t, Run, true);
        e.execution_id = None;
        let r = PlatformEvent::new(e, payload(t, Run), Run);
        assert_eq!(r.unwrap_err(), EventError::UnexpectedField("fence"));
    }

    #[test]
    fn progress_kind_depends_on_the_stream() {
        let t = T::ExecutionProgress;
        let progress = |kind| {
            EventPayload::ExecutionProgress(ExecutionProgressPayload {
                kind,
                turns: None,
                input_tokens: None,
                output_tokens: None,
                tool_calls: None,
                host: None,
                port: None,
                denials: None,
            })
        };
        let attempt =
            |kind, stream| PlatformEvent::new(envelope(t, stream, true), progress(kind), stream);
        assert!(attempt(ProgressKind::Turn, Worker).is_ok());
        assert!(attempt(ProgressKind::Usage, Worker).is_ok());
        assert!(attempt(ProgressKind::PolicyDenied, Daemon).is_ok());
        for (kind, stream) in [
            (ProgressKind::PolicyDenied, Worker),
            (ProgressKind::Turn, Daemon),
            (ProgressKind::Usage, Daemon),
        ] {
            assert_eq!(
                attempt(kind, stream).unwrap_err(),
                EventError::ProgressKindNotAllowed { kind, stream }
            );
        }
        assert!("policy_denied".parse::<ProgressKind>().is_err());
        assert!("progress".parse::<ProgressKind>().is_err());
        assert_eq!(
            "policy.denied".parse::<ProgressKind>().unwrap(),
            ProgressKind::PolicyDenied
        );
    }

    #[test]
    fn unconfirmed_cancel_is_allowed_only_on_the_run_stream() {
        let t = T::ExecutionCancelled;
        let cancel = |confirmed| {
            EventPayload::ExecutionCancelled(ExecutionCancelledPayload {
                confirmed,
                final_worker_seq: None,
            })
        };
        let attempt = |confirmed, stream| {
            PlatformEvent::new(envelope(t, stream, true), cancel(confirmed), stream)
        };
        assert!(attempt(false, Run).is_ok());
        for stream in [Worker, Daemon] {
            assert!(attempt(true, stream).is_ok());
            assert_eq!(
                attempt(false, stream).unwrap_err(),
                EventError::UnconfirmedCancelOffRunStream { stream }
            );
        }
        assert!(attempt(true, Run).is_ok());
    }

    #[test]
    fn task_rejected_reason_has_seven_closed_values() {
        let words = [
            "capacity",
            "deadline_exceeded",
            "snapshot_invalid",
            "isolation_unavailable",
            "adapter_unavailable",
            "consent_missing",
            "policy_unsatisfiable",
        ];
        assert_eq!(TaskRejectedReason::ALL.len(), 7);
        for w in words {
            assert_eq!(w.parse::<TaskRejectedReason>().unwrap().as_str(), w);
        }
        for bad in ["", "Capacity", "deadline-exceeded", "quota", "capacity "] {
            assert!(bad.parse::<TaskRejectedReason>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn error_code_must_be_lowercase_dotted() {
        for ok in [
            "worker.orphaned",
            "limit.output",
            "a",
            "a1",
            "a_b.c_d",
            "a.1",
        ] {
            assert!(valid_error_code(ok), "{ok:?}");
        }
        for bad in [
            "",
            ".",
            "a.",
            ".a",
            "a..b",
            "A",
            "a.B",
            "1a",
            "_a",
            "a-b",
            "a b",
            "a\n",
            "caf\u{e9}",
            "a.b.",
            "a.b c",
        ] {
            assert!(!valid_error_code(bad), "{bad:?}");
        }
        let t = T::ExecutionFailed;
        for stream in [Worker, Daemon] {
            let bad = EventPayload::ExecutionFailed(failed("Bad Code"));
            let r = PlatformEvent::new(envelope(t, stream, true), bad, stream);
            assert_eq!(r.unwrap_err(), EventError::InvalidErrorCode);
            let empty = EventPayload::ExecutionFailed(failed(""));
            let r = PlatformEvent::new(envelope(t, stream, true), empty, stream);
            assert_eq!(r.unwrap_err(), EventError::InvalidErrorCode);
        }
    }

    fn fresh(t: EventType, kind: StreamKind) -> EventEnvelope {
        let fence = TABLE.iter().find(|r| r.0 == t).is_some_and(|r| r.2);
        envelope(t, kind, fence)
    }

    #[test]
    fn sequence_and_schema_version_start_at_one() {
        for (name, set) in [
            ("sequence", (|e| e.sequence = 0) as Mutate),
            ("schemaVersion", |e| e.schema_version = 0),
        ] {
            let mut e = fresh(T::TaskCreated, Run);
            set(&mut e);
            let r = PlatformEvent::new(e, payload(T::TaskCreated, Run), Run);
            assert_eq!(r.unwrap_err(), EventError::BelowOne(name));
        }
    }

    #[test]
    fn correlation_id_is_the_run_id_or_on_a_node_stream_the_node_id() {
        for (t, kind) in [
            (T::ExecutionStarted, Worker),
            (T::TaskAccepted, Daemon),
            (T::TaskCreated, Run),
            (T::NodeRegistered, Node),
        ] {
            let mut e = fresh(t, kind);
            e.correlation_id = id(999);
            let r = PlatformEvent::new(e, payload(t, kind), kind);
            assert_eq!(r.unwrap_err(), EventError::CorrelationIdMismatch, "{t}");
        }
        // The node id is wrong on a run stream, the run id is wrong on a node stream.
        let mut e = fresh(T::TaskCreated, Run);
        e.correlation_id = id(3);
        let r = PlatformEvent::new(e, payload(T::TaskCreated, Run), Run);
        assert_eq!(r.unwrap_err(), EventError::CorrelationIdMismatch);
        let mut e = fresh(T::NodeRegistered, Node);
        e.correlation_id = id(14);
        let r = PlatformEvent::new(e, payload(T::NodeRegistered, Node), Node);
        assert_eq!(r.unwrap_err(), EventError::CorrelationIdMismatch);
    }

    #[test]
    fn source_type_follows_the_stream_kind() {
        use SourceType as S;
        let allowed: [(StreamKind, EventType, &[SourceType]); 4] = [
            (Worker, T::ExecutionStarted, &[S::Worker, S::Agent]),
            (Daemon, T::TaskAccepted, &[S::Daemon]),
            (Run, T::TaskCreated, &[S::Platform]),
            (Node, T::NodeRegistered, &[S::Platform]),
        ];
        for (kind, t, ok) in allowed {
            for source in S::ALL {
                let mut e = fresh(t, kind);
                e.source.kind = *source;
                let r = PlatformEvent::new(e, payload(t, kind), kind);
                if ok.contains(source) {
                    assert!(r.is_ok(), "{source} on {kind}");
                } else {
                    assert_eq!(
                        r.unwrap_err(),
                        EventError::SourceNotAllowedOnStream {
                            source: *source,
                            stream: kind
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn fenced_run_events_need_an_execution_id() {
        for t in [
            T::TaskDispatched,
            T::ApprovalGranted,
            T::ApprovalRejected,
            T::ExecutionLeaseExpired,
            T::ExecutionCancelled,
        ] {
            assert!(build(t, Run).is_ok(), "{t}");
            let mut e = fresh(t, Run);
            e.execution_id = None;
            let r = PlatformEvent::new(e, payload(t, Run), Run);
            assert_eq!(
                r.unwrap_err(),
                EventError::FencedRunEventWithoutExecution,
                "{t}"
            );
        }
    }

    #[test]
    fn evidence_path_prefix_and_worker_id_follow_the_stream() {
        let t = T::EvidenceCreated;
        let with_path = |path: &str, kind| {
            let mut p = match payload(t, kind) {
                EventPayload::EvidenceCreated(p) => p,
                _ => unreachable!(),
            };
            p.logical_path = path.into();
            EventPayload::EvidenceCreated(p)
        };
        let r = PlatformEvent::new(fresh(t, Worker), with_path("_daemon/x", Worker), Worker);
        assert_eq!(
            r.unwrap_err(),
            EventError::EvidencePathPrefixMismatch { stream: Worker }
        );
        let r = PlatformEvent::new(fresh(t, Daemon), with_path("out/x", Daemon), Daemon);
        assert_eq!(
            r.unwrap_err(),
            EventError::EvidencePathPrefixMismatch { stream: Daemon }
        );
        // The prefix is a path segment, not a substring.
        let r = PlatformEvent::new(fresh(t, Daemon), with_path("_daemonx/x", Daemon), Daemon);
        assert!(r.is_err());
        let mut e = fresh(t, Daemon);
        e.worker_id = None;
        let r = PlatformEvent::new(e, payload(t, Daemon), Daemon);
        assert_eq!(r.unwrap_err(), EventError::MissingField("workerId"));
        assert!(build(t, Daemon).is_ok());
        assert!(build(t, Worker).is_ok());
    }

    #[test]
    fn daemon_only_payload_fields_are_refused_off_the_daemon_stream() {
        let t = T::ExecutionFailed;
        let cases: [(&str, MutateFailed); 5] = [
            ("workerSpawned", |p| p.worker_spawned = Some(true)),
            ("finalWorkerSeq", |p| p.final_worker_seq = Some(1)),
            ("exitCode", |p| p.exit_code = Some(1)),
            ("signal", |p| p.signal = Some("KILL".into())),
            ("reason", |p| p.reason = Some("rejected".into())),
        ];
        for (field, set) in cases {
            let mut p = failed("worker.orphaned");
            set(&mut p);
            let ok = PlatformEvent::new(
                fresh(t, Daemon),
                EventPayload::ExecutionFailed(p.clone()),
                Daemon,
            );
            assert!(ok.is_ok(), "{field} on daemon");
            let r = PlatformEvent::new(fresh(t, Worker), EventPayload::ExecutionFailed(p), Worker);
            assert_eq!(
                r.unwrap_err(),
                EventError::DaemonOnlyField {
                    field,
                    stream: Worker
                }
            );
        }
        // Another reason word is allowed on the worker stream.
        let mut p = failed("worker.orphaned");
        p.reason = Some("node_shutdown".into());
        assert!(
            PlatformEvent::new(fresh(t, Worker), EventPayload::ExecutionFailed(p), Worker).is_ok()
        );

        let t = T::ExecutionCancelled;
        let cancel = || {
            EventPayload::ExecutionCancelled(ExecutionCancelledPayload {
                confirmed: true,
                final_worker_seq: Some(3),
            })
        };
        assert!(PlatformEvent::new(fresh(t, Daemon), cancel(), Daemon).is_ok());
        for stream in [Worker, Run] {
            let r = PlatformEvent::new(fresh(t, stream), cancel(), stream);
            assert_eq!(
                r.unwrap_err(),
                EventError::DaemonOnlyField {
                    field: "finalWorkerSeq",
                    stream
                }
            );
        }
    }

    #[test]
    fn failure_reason_is_a_lowercase_snake_word() {
        assert!(valid_failure_reason("exit_without_result"));
        assert!(valid_failure_reason("node_shutdown"));
        // D2 names `node.shutdown` as a worker-runtime value, but its own regex has no dot: refused.
        assert!(!valid_failure_reason("node.shutdown"));
        for bad in [
            "",
            "Exit",
            "a.b",
            "a-b",
            "1a",
            "_a",
            "a b",
            "a\n",
            "caf\u{e9}",
        ] {
            assert!(!valid_failure_reason(bad), "{bad:?}");
        }
        // All 14 reasons of 04 section 11 pass `new` on the daemon stream.
        let t = T::ExecutionFailed;
        for w in [
            "exit",
            "signal",
            "exit_without_result",
            "protocol",
            "hung",
            "workspace",
            "secret",
            "daemon_restart",
            "setup",
            "self_check",
            "stall",
            "rejected",
            "drain_timeout",
            "disabled",
        ] {
            let mut p = failed("worker.orphaned");
            p.reason = Some(w.into());
            let r = PlatformEvent::new(fresh(t, Daemon), EventPayload::ExecutionFailed(p), Daemon);
            assert!(r.is_ok(), "{w}");
        }
        let mut p = failed("worker.orphaned");
        p.reason = Some("Bad Reason".into());
        let r = PlatformEvent::new(fresh(t, Daemon), EventPayload::ExecutionFailed(p), Daemon);
        assert_eq!(r.unwrap_err(), EventError::InvalidFailureReason);
        let mut p = failed("worker.orphaned");
        p.reason = Some("".into());
        let r = PlatformEvent::new(fresh(t, Worker), EventPayload::ExecutionFailed(p), Worker);
        assert_eq!(r.unwrap_err(), EventError::InvalidFailureReason);
    }

    #[test]
    fn lease_decision_has_four_values_including_fail() {
        assert_eq!(LeaseDecision::ALL.len(), 4);
        assert_eq!(
            "fail".parse::<LeaseDecision>().unwrap(),
            LeaseDecision::Fail
        );
        assert_eq!(LeaseDecision::Fail.as_str(), "fail");
        let t = T::ExecutionLeaseExpired;
        let p = EventPayload::ExecutionLeaseExpired(ExecutionLeaseExpiredPayload {
            node_id: NodeId::from_uuid(id(3)),
            decision: LeaseDecision::Fail,
        });
        assert!(PlatformEvent::new(fresh(t, Run), p, Run).is_ok());
    }

    #[test]
    fn error_messages_do_not_echo_input() {
        let t = T::ExecutionFailed;
        let secret = "sk-SECRET-VALUE";
        let r = PlatformEvent::new(
            envelope(t, Worker, true),
            EventPayload::ExecutionFailed(failed(secret)),
            Worker,
        );
        assert!(!r.unwrap_err().to_string().contains(secret));

        // The same for the reason, the evidence path and the source id.
        let mut p = failed("worker.orphaned");
        p.reason = Some(secret.into());
        let r = PlatformEvent::new(fresh(t, Worker), EventPayload::ExecutionFailed(p), Worker);
        assert!(!r.unwrap_err().to_string().contains(secret));
        let t = T::EvidenceCreated;
        let EventPayload::EvidenceCreated(mut p) = payload(t, Worker) else {
            unreachable!()
        };
        p.logical_path = format!("_daemon/{secret}");
        let r = PlatformEvent::new(fresh(t, Worker), EventPayload::EvidenceCreated(p), Worker);
        assert!(!r.unwrap_err().to_string().contains(secret));
        let mut e = fresh(T::TaskCreated, Run);
        e.source.id = secret.into();
        e.source.kind = SourceType::Worker;
        let r = PlatformEvent::new(e, payload(T::TaskCreated, Run), Run);
        assert!(!r.unwrap_err().to_string().contains(secret));
    }

    fn evidence(
        kind: StreamKind,
        set: impl FnOnce(&mut EvidenceCreatedPayload),
    ) -> Result<PlatformEvent, EventError> {
        let t = T::EvidenceCreated;
        let EventPayload::EvidenceCreated(mut p) = payload(t, kind) else {
            unreachable!()
        };
        set(&mut p);
        PlatformEvent::new(fresh(t, kind), EventPayload::EvidenceCreated(p), kind)
    }

    #[test]
    fn logical_path_bypass_strings_are_refused_on_the_worker_stream() {
        for bad in [
            "./_daemon/execution-log.jsonl",
            "x/../_daemon/execution-log.jsonl",
            "../../etc/passwd",
            "/abs/path",
            "/abs",
            "a\0b",
            "a\nb",
            "a\u{7f}b",
            "a\u{85}b",
            "a\\b",
            "",
            "a/",
            "a//b",
            ".",
            "..",
            "a/./b",
        ] {
            let r = evidence(Worker, |p| p.logical_path = bad.into());
            assert_eq!(r.unwrap_err(), EventError::InvalidLogicalPath, "{bad:?}");
        }
        // Length bounds: 1024 bytes in total, 255 per segment.
        let seg = "a".repeat(255);
        let ok = [seg.as_str(); 4].join("/");
        assert_eq!(ok.len(), 1023);
        assert!(evidence(Worker, |p| p.logical_path = ok).is_ok());
        let r = evidence(Worker, |p| p.logical_path = "a".repeat(256));
        assert_eq!(r.unwrap_err(), EventError::InvalidLogicalPath);
        let r = evidence(Worker, |p| p.logical_path = [seg.as_str(); 5].join("/"));
        assert_eq!(r.unwrap_err(), EventError::InvalidLogicalPath);
        // The same shape rule applies on the daemon stream.
        let r = evidence(Daemon, |p| p.logical_path = "_daemon/../x".into());
        assert_eq!(r.unwrap_err(), EventError::InvalidLogicalPath);
        // The reserved word is the first segment, so the bare word is reserved too.
        let r = evidence(Worker, |p| p.logical_path = "_daemon".into());
        assert_eq!(
            r.unwrap_err(),
            EventError::EvidencePathPrefixMismatch { stream: Worker }
        );
        // A nested `_daemon` segment is an ordinary directory name.
        assert!(evidence(Worker, |p| p.logical_path = "out/_daemon/x".into()).is_ok());
    }

    fn delegated(
        set: impl FnOnce(&mut AgentDelegatedPayload),
    ) -> Result<PlatformEvent, EventError> {
        let t = T::AgentDelegated;
        let EventPayload::AgentDelegated(mut p) = payload(t, Worker) else {
            unreachable!()
        };
        set(&mut p);
        PlatformEvent::new(fresh(t, Worker), EventPayload::AgentDelegated(p), Worker)
    }

    #[test]
    fn agent_delegated_optional_fields_r2() {
        // Neither field (the shape before R2) and both fields are valid.
        assert!(delegated(|_| {}).is_ok());
        assert!(
            delegated(|p| {
                p.subagent_name = Some("general-purpose".into());
                p.delegation_ref = Some("toolu_01ABC".into());
            })
            .is_ok()
        );
        // Each field alone, and the 256-byte limit itself.
        assert!(delegated(|p| p.subagent_name = Some("a".repeat(256))).is_ok());
        assert!(delegated(|p| p.delegation_ref = Some("a".repeat(256))).is_ok());
        for (name, set) in [
            (
                "subagentName",
                (|p: &mut AgentDelegatedPayload, v: String| p.subagent_name = Some(v))
                    as fn(&mut AgentDelegatedPayload, String),
            ),
            (
                "delegationRef",
                |p: &mut AgentDelegatedPayload, v: String| p.delegation_ref = Some(v),
            ),
        ] {
            for bad in [
                String::new(),
                "a".repeat(257),
                "a\nb".into(),
                "a\0".into(),
                "a\u{7f}".into(),
                "a\u{85}".into(),
            ] {
                let r = delegated(|p| set(p, bad.clone()));
                assert_eq!(
                    r.unwrap_err(),
                    EventError::InvalidDelegationField(name),
                    "{name} {bad:?}"
                );
            }
        }
    }

    #[test]
    fn evidence_sha256_and_media_type_formats() {
        for bad in [
            "zz",
            "",
            &"0".repeat(63),
            &"0".repeat(65),
            &"A".repeat(64),
            &"g".repeat(64),
        ] {
            let r = evidence(Worker, |p| p.sha256 = bad.into());
            assert_eq!(
                r.unwrap_err(),
                EventError::InvalidSha256("sha256"),
                "{bad:?}"
            );
        }
        assert!(evidence(Worker, |p| p.sha256 = "0123456789abcdef".repeat(4)).is_ok());
        for bad in ["", "a\r\nb: c", "a\0", "a\u{7f}"] {
            let r = evidence(Worker, |p| p.media_type = bad.into());
            assert_eq!(r.unwrap_err(), EventError::InvalidMediaType, "{bad:?}");
        }
        let r = evidence(Worker, |p| p.media_type = "a".repeat(256));
        assert_eq!(r.unwrap_err(), EventError::InvalidMediaType);
        assert!(evidence(Worker, |p| p.media_type = "a".repeat(255)).is_ok());

        let t = T::ApprovalRequired;
        let EventPayload::ApprovalRequired(mut p) = payload(t, Worker) else {
            unreachable!()
        };
        p.command_sha256 = "zz".into();
        let r = PlatformEvent::new(fresh(t, Worker), EventPayload::ApprovalRequired(p), Worker);
        assert_eq!(r.unwrap_err(), EventError::InvalidSha256("commandSha256"));
    }

    #[test]
    fn size_bytes_is_bounded_by_i64() {
        assert!(evidence(Worker, |p| p.size_bytes = i64::MAX as u64).is_ok());
        for v in [i64::MAX as u64 + 1, u64::MAX] {
            let r = evidence(Worker, |p| p.size_bytes = v);
            assert_eq!(r.unwrap_err(), EventError::ExceedsI64Max("sizeBytes"));
        }
    }

    #[test]
    fn sequence_and_fence_are_bounded_by_i64() {
        let ok = i64::MAX as u64;
        for (t, kind) in [
            (T::ExecutionStarted, Worker),
            (T::TaskAccepted, Daemon),
            (T::TaskDispatched, Run),
        ] {
            let mut e = fresh(t, kind);
            e.sequence = ok;
            e.fence = Some(ok);
            assert!(PlatformEvent::new(e, payload(t, kind), kind).is_ok(), "{t}");
            for v in [ok + 1, u64::MAX] {
                let mut e = fresh(t, kind);
                e.sequence = v;
                let r = PlatformEvent::new(e, payload(t, kind), kind);
                assert_eq!(r.unwrap_err(), EventError::ExceedsI64Max("sequence"));
                let mut e = fresh(t, kind);
                e.fence = Some(v);
                let r = PlatformEvent::new(e, payload(t, kind), kind);
                assert_eq!(r.unwrap_err(), EventError::ExceedsI64Max("fence"));
            }
        }
    }

    #[test]
    fn fence_zero_is_refused_on_worker_and_daemon_streams_but_not_on_the_run_stream() {
        for (t, kind) in [(T::ExecutionStarted, Worker), (T::TaskAccepted, Daemon)] {
            let mut e = fresh(t, kind);
            e.fence = Some(0);
            let r = PlatformEvent::new(e, payload(t, kind), kind);
            assert_eq!(r.unwrap_err(), EventError::FenceBelowOne { stream: kind });
        }
        // E2 sets fence 0 on the run stream: T2, E11 from Queued and E9 `policy.revoked`.
        for t in [
            T::WorkflowTaskStateChanged,
            T::ExecutionLeaseExpired,
            T::ExecutionCancelled,
            T::TaskDispatched,
        ] {
            let mut e = fresh(t, Run);
            e.fence = Some(0);
            assert!(PlatformEvent::new(e, payload(t, Run), Run).is_ok(), "{t}");
        }
    }

    #[test]
    fn counters_stored_in_columns_are_bounded() {
        let big = i64::MAX as u64 + 1;
        // finalWorkerSeq on three event types.
        let t = T::ExecutionFailed;
        let mut p = failed("worker.orphaned");
        p.final_worker_seq = Some(big);
        let r = PlatformEvent::new(fresh(t, Daemon), EventPayload::ExecutionFailed(p), Daemon);
        assert_eq!(r.unwrap_err(), EventError::ExceedsI64Max("finalWorkerSeq"));
        let t = T::ExecutionCancelled;
        let cancel = |seq| {
            EventPayload::ExecutionCancelled(ExecutionCancelledPayload {
                confirmed: true,
                final_worker_seq: Some(seq),
            })
        };
        let r = PlatformEvent::new(fresh(t, Daemon), cancel(u64::MAX), Daemon);
        assert_eq!(r.unwrap_err(), EventError::ExceedsI64Max("finalWorkerSeq"));
        assert!(PlatformEvent::new(fresh(t, Daemon), cancel(big - 1), Daemon).is_ok());
        let t = T::WorkerExited;
        let EventPayload::WorkerExited(mut p) = payload(t, Daemon) else {
            unreachable!()
        };
        p.final_worker_seq = big;
        let r = PlatformEvent::new(fresh(t, Daemon), EventPayload::WorkerExited(p), Daemon);
        assert_eq!(r.unwrap_err(), EventError::ExceedsI64Max("finalWorkerSeq"));
        // fromSeq and toSeq.
        let t = T::EventsDiscarded;
        for (name, set) in [
            (
                "fromSeq",
                (|p: &mut EventsDiscardedPayload| p.from_seq = u64::MAX) as fn(&mut _),
            ),
            ("toSeq", |p| p.to_seq = u64::MAX),
        ] {
            let EventPayload::EventsDiscarded(mut p) = payload(t, Daemon) else {
                unreachable!()
            };
            set(&mut p);
            let r = PlatformEvent::new(fresh(t, Daemon), EventPayload::EventsDiscarded(p), Daemon);
            assert_eq!(r.unwrap_err(), EventError::ExceedsI64Max(name));
        }
        // attempt is an integer column.
        let max = i32::MAX as u64;
        let t = T::TaskDispatched;
        let dispatched = |attempt| {
            let EventPayload::TaskDispatched(mut p) = payload(t, Run) else {
                unreachable!()
            };
            p.attempt = attempt;
            EventPayload::TaskDispatched(p)
        };
        assert!(PlatformEvent::new(fresh(t, Run), dispatched(max), Run).is_ok());
        let r = PlatformEvent::new(fresh(t, Run), dispatched(max + 1), Run);
        assert_eq!(r.unwrap_err(), EventError::ExceedsI32Max("attempt"));
        let t = T::WorkflowTaskStateChanged;
        let changed = |attempt| {
            let EventPayload::WorkflowTaskStateChanged(mut p) = payload(t, Run) else {
                unreachable!()
            };
            p.attempt = attempt;
            EventPayload::WorkflowTaskStateChanged(p)
        };
        assert!(PlatformEvent::new(fresh(t, Run), changed(Some(max)), Run).is_ok());
        assert!(PlatformEvent::new(fresh(t, Run), changed(None), Run).is_ok());
        let r = PlatformEvent::new(fresh(t, Run), changed(Some(u64::MAX)), Run);
        assert_eq!(r.unwrap_err(), EventError::ExceedsI32Max("attempt"));
    }

    #[test]
    fn new_error_messages_do_not_echo_input() {
        let secret = "sk-SECRET-VALUE";
        let errs = [
            evidence(Worker, |p| p.logical_path = format!("../{secret}")).unwrap_err(),
            evidence(Worker, |p| p.sha256 = secret.into()).unwrap_err(),
            evidence(Worker, |p| p.media_type = format!("{secret}\n")).unwrap_err(),
        ];
        for e in errs {
            assert!(!e.to_string().contains(secret), "{e}");
        }
    }

    #[test]
    fn state_changed_payloads_take_no_from_state_for_the_first_row() {
        // R1 and T1 have no from-state (05 sections 2 and 3): `from` is `None`, and it is accepted.
        assert!(build(T::WorkflowRunStateChanged, Run).is_ok());
        let t = T::WorkflowTaskStateChanged;
        let mut p = match payload(t, Run) {
            EventPayload::WorkflowTaskStateChanged(p) => p,
            _ => unreachable!(),
        };
        p.from = None;
        p.to = WorkflowTaskState::Pending;
        p.execution_id = None;
        let mut e = envelope(t, Run, false);
        e.execution_id = None;
        assert!(PlatformEvent::new(e, EventPayload::WorkflowTaskStateChanged(p), Run).is_ok());
    }
}
