//! Q-06: conversions between `workbench.node.v1` and the domain (A-19 to A-23, WB-001 contract 2.10,
//! decisions D2, D7, D8).
//!
//! Written from the spec, not from `src/convert.rs`:
//! - the stream kind, fence rule and tenancy shape of every sample come from `docs/p0/06` §2.1 and §4;
//! - the stored JSON of A-20 is checked against hand-written literals, so a bug that is symmetric
//!   (wrong on write and wrong on read the same way) cannot pass a plain round trip;
//! - every negative case first proves that the unmutated message converts, then breaks exactly one
//!   thing and asserts the exact refusal, so a test cannot pass for a different reason.
//!
//! The policy snapshot inside `DISPATCH_TASK` is the fixture of `wb-domain` (read only).

use std::collections::{BTreeMap, BTreeSet};

use prost::Message;
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use pb::platform_event::Payload as PbPayload;
use wb_domain::command::{
    self, ApprovalDecision, Authorization, CancelExecutionPayload, CancelReason, Command,
    CommandEnvelope, CommandError, CommandPayload, CommandType, CredentialInjection,
    DispatchTaskPayload, ResolveApprovalPayload, StopWorkerPayload, StopWorkerReason,
    WorkspaceDescriptor,
};
use wb_domain::event::{
    Actor, ActorKind, AgentCompletedPayload, AgentDelegatedPayload, AgentStartedPayload,
    AgentToolCallPayload, ApprovalGrantedPayload, ApprovalKind, ApprovalRejectReason,
    ApprovalRejectedPayload, ApprovalRequiredPayload, Capacity, DegradedReason, DiscardReason,
    EventEnvelope, EventError, EventPayload, EventSource, EventType, EventsDiscardedPayload,
    EvidenceCreatedPayload, ExecutionCancelledPayload, ExecutionCompletedPayload, ExecutionError,
    ExecutionFailedPayload, ExecutionLeaseExpiredPayload, ExecutionProgressPayload,
    ExecutionStartedPayload, ExecutionWaitingPayload, Heartbeat, LeaseDecision, ModelUsage,
    NodeAvailablePayload, NodeHealth, NodeRegisteredPayload, NodeUnavailablePayload,
    NodeUnavailableReason, OutputStatus, PlatformEvent, PolicyDecision, ProgressKind,
    ResourceUsage, RunningExecution, SourceType, StreamKind, TaskAcceptedPayload,
    TaskCreatedPayload, TaskDispatchedPayload, TaskRejectedPayload, TaskRejectedReason,
    ToolOutcome, UsageAttribution, WaitingReason, WorkerExitedPayload, WorkerStartedPayload,
    WorkflowRunStateChangedPayload, WorkflowTaskStateChangedPayload,
};
use wb_domain::ids::{
    AgentExecutionId, ApprovalId, CommandId, EventId, ExecutionPolicySnapshotId, NodeId,
    OrganizationId, ProjectId, SecretRefId, StreamId, UserId, WorkerId, WorkflowRunId,
    WorkflowTaskId, WorkspaceId,
};
use wb_domain::policy::{PolicySnapshot, Timestamp};
use wb_domain::state::{RunSubState, WorkflowRunState, WorkflowTaskState};
use wb_domain::values::{AgentFrameworkId, CredentialMode, IsolationProfile, NodeKind};
use wb_proto::convert::{
    ConvertError, command_from_proto, command_to_proto, event_from_proto, event_to_proto,
    heartbeat_from_proto, heartbeat_to_proto, payload_from_json, payload_to_json,
};
use wb_proto::pb;

// ---------------------------------------------------------------------------------------------
// ids, times
// ---------------------------------------------------------------------------------------------

const BASE: u128 = 0x0195_d8a0_0000_7000_8000_0000_0000_0000;

/// A canonical (lowercase, hyphenated) UUID, distinct per `n`.
fn u(n: u128) -> Uuid {
    Uuid::from_u128(BASE + n)
}

const ORG: u128 = 1;
const WS: u128 = 2;
const PROJECT: u128 = 3;
const RUN: u128 = 4;
const TASK: u128 = 5;
const EXEC: u128 = 6;
const NODE: u128 = 7;
const WORKER: u128 = 8;
const USER: u128 = 9;
const OTHER: u128 = 999;

fn exec() -> AgentExecutionId {
    AgentExecutionId::from_uuid(u(EXEC))
}
fn node() -> NodeId {
    NodeId::from_uuid(u(NODE))
}
fn worker() -> WorkerId {
    WorkerId::from_uuid(u(WORKER))
}
fn user() -> UserId {
    UserId::from_uuid(u(USER))
}
fn task() -> WorkflowTaskId {
    WorkflowTaskId::from_uuid(u(TASK))
}

fn ts(secs: i64, nanos: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(secs) * 1_000_000_000 + i128::from(nanos))
        .unwrap()
}

// ---------------------------------------------------------------------------------------------
// envelope shape, from docs/p0/06 section 2.1 and section 4
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fence {
    Never,
    Always,
    WithExecution,
}

/// Column "Fence" of the table in 06 section 4.
fn fence_column(t: EventType) -> Fence {
    use EventType as T;
    match t {
        T::NodeRegistered
        | T::NodeUnavailable
        | T::NodeAvailable
        | T::TaskCreated
        | T::WorkflowRunStateChanged => Fence::Never,
        T::WorkflowTaskStateChanged => Fence::WithExecution,
        _ => Fence::Always,
    }
}

/// Envelope of a valid event of `kind` carrying `p` (06 section 2.1). `seq` varies the optional
/// envelope fields (`recordedAt`, `causationId`) so both presence states are exercised (a wire
/// `recordedAt` is dropped on the way back, D26).
fn envelope(kind: StreamKind, p: &EventPayload, seq: u64) -> EventEnvelope {
    use EventType as T;
    let t = p.event_type();
    let tenancy = kind != StreamKind::Node;
    let payload_execution = match p {
        EventPayload::WorkflowTaskStateChanged(x) => x.execution_id,
        _ => None,
    };
    let (task_id, execution_id, node_id, worker_id) = match kind {
        StreamKind::Worker => (Some(task()), Some(exec()), Some(node()), Some(worker())),
        // "worker: có nếu có worker": a worker exists for everything except the daemon's verdict
        // on a command that never started one.
        StreamKind::Daemon => (
            Some(task()),
            Some(exec()),
            Some(node()),
            (!matches!(t, T::TaskAccepted | T::TaskRejected)).then(worker),
        ),
        StreamKind::Run => match t {
            T::TaskCreated => (Some(task()), None, None, None),
            T::WorkflowRunStateChanged => (None, None, None, None),
            T::WorkflowTaskStateChanged => (Some(task()), payload_execution, None, None),
            _ => (Some(task()), Some(exec()), Some(node()), None),
        },
        StreamKind::Node => (None, None, Some(node()), None),
    };
    let fence = match fence_column(t) {
        Fence::Never => None,
        Fence::Always => Some(3),
        Fence::WithExecution => execution_id.map(|_| 3),
    };
    let source = match kind {
        StreamKind::Worker
            if matches!(t, T::AgentStarted | T::AgentToolCall | T::AgentCompleted) =>
        {
            EventSource {
                kind: SourceType::Agent,
                id: "claude-code".into(),
            }
        }
        StreamKind::Worker => EventSource {
            kind: SourceType::Worker,
            id: "worker-8".into(),
        },
        StreamKind::Daemon => EventSource {
            kind: SourceType::Daemon,
            id: "daemon-7".into(),
        },
        StreamKind::Run | StreamKind::Node => EventSource {
            kind: SourceType::Platform,
            id: "control-plane".into(),
        },
    };
    EventEnvelope {
        event_id: EventId::from_uuid(u(100 + u128::from(seq))),
        event_type: t,
        schema_version: 1,
        organization_id: OrganizationId::from_uuid(u(ORG)),
        workspace_id: tenancy.then(|| WorkspaceId::from_uuid(u(WS))),
        project_id: tenancy.then(|| ProjectId::from_uuid(u(PROJECT))),
        workflow_run_id: tenancy.then(|| WorkflowRunId::from_uuid(u(RUN))),
        task_id,
        execution_id,
        node_id,
        worker_id,
        stream_id: StreamId::from_uuid(u(20
            + match kind {
                StreamKind::Worker => 0,
                StreamKind::Daemon => 1,
                StreamKind::Run => 2,
                StreamKind::Node => 3,
            })),
        sequence: seq,
        fence,
        occurred_at: ts(1_765_000_000 + seq as i64, 123_456_789),
        recorded_at: (seq & 1 == 0).then(|| ts(1_765_000_100, 5_000)),
        source,
        // 06 section 2: the run id; on the node stream the node id.
        correlation_id: if kind == StreamKind::Node {
            u(NODE)
        } else {
            u(RUN)
        },
        causation_id: (seq % 3 < 1).then(|| u(40)),
    }
}

fn event(kind: StreamKind, p: EventPayload, seq: u64) -> PlatformEvent {
    let e = envelope(kind, &p, seq);
    PlatformEvent::new(e, p, kind).expect("a sample of the shape of 06 section 2.1 is valid")
}

/// D26: `recordedAt` is set by the control plane at insert; a value from the wire is dropped. So an
/// event that went through the wire equals the original with `recorded_at` cleared.
fn without_recorded_at(e: &PlatformEvent) -> PlatformEvent {
    let mut env = e.envelope().clone();
    env.recorded_at = None;
    PlatformEvent::new(env, e.payload().clone(), e.stream_kind()).expect("still valid")
}

// ---------------------------------------------------------------------------------------------
// payload samples (every one of the 27 stored types, plus edge variants)
// ---------------------------------------------------------------------------------------------

fn usage_full() -> ResourceUsage {
    ResourceUsage {
        wall_clock_ms: 9_000,
        cpu_ms: Some(4_000),
        max_rss_bytes: Some(1_048_576),
        models: vec![ModelUsage {
            model: "claude-x".into(),
            input_tokens: 100,
            output_tokens: 50,
        }],
        cost_micro_usd: Some(12_345),
        turns: Some(3),
        tool_calls: 4,
        tool_calls_denied: 1,
        subagents: 2,
        attribution: UsageAttribution::Exact,
    }
}

/// Every optional is `Some(0)` and every counter is 0: a value of 0 is present, not absent.
fn usage_zero() -> ResourceUsage {
    ResourceUsage {
        wall_clock_ms: 0,
        cpu_ms: Some(0),
        max_rss_bytes: Some(0),
        models: vec![],
        cost_micro_usd: Some(0),
        turns: Some(0),
        tool_calls: 0,
        tool_calls_denied: 0,
        subagents: 0,
        attribution: UsageAttribution::Unavailable,
    }
}

fn usage_absent() -> ResourceUsage {
    ResourceUsage {
        cpu_ms: None,
        max_rss_bytes: None,
        cost_micro_usd: None,
        turns: None,
        ..usage_full()
    }
}

fn user_actor() -> Actor {
    Actor {
        kind: ActorKind::User,
        id: u(USER).to_string(),
    }
}

fn system_actor() -> Actor {
    Actor {
        kind: ActorKind::System,
        id: "orchestrator".into(),
    }
}

const SHA: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

/// One sample of each of the 27 stored event types, on the stream 06 section 4 names.
fn base_samples() -> Vec<(StreamKind, EventPayload)> {
    use EventPayload as P;
    use StreamKind::{Daemon, Node, Run, Worker};
    vec![
        (
            Node,
            P::NodeRegistered(NodeRegisteredPayload {
                kind: NodeKind::Personal,
                owner_user_id: Some(user()),
                cert_serial: "0a1b2c3d".into(),
            }),
        ),
        (
            Node,
            P::NodeUnavailable(NodeUnavailablePayload {
                reason: NodeUnavailableReason::MissedHeartbeats,
            }),
        ),
        (
            Run,
            P::TaskCreated(TaskCreatedPayload {
                task_key: "build".into(),
                depends_on: vec!["lint".into(), "fmt".into()],
            }),
        ),
        (
            Run,
            P::TaskDispatched(TaskDispatchedPayload {
                node_id: node(),
                attempt: 3,
                command_id: CommandId::from_uuid(u(50)),
                lease_expires_at: ts(1_765_000_000, 0),
            }),
        ),
        (
            Daemon,
            P::TaskAccepted(TaskAcceptedPayload {
                command_id: CommandId::from_uuid(u(50)),
            }),
        ),
        (
            Daemon,
            P::TaskRejected(TaskRejectedPayload {
                command_id: CommandId::from_uuid(u(50)),
                reason: TaskRejectedReason::Capacity,
            }),
        ),
        (
            Worker,
            P::ExecutionStarted(ExecutionStartedPayload {
                framework_id: AgentFrameworkId::parse("claude-code").unwrap(),
                adapter_version: "1.2.3".into(),
                credential_mode: CredentialMode::CliLogin,
            }),
        ),
        (
            Worker,
            P::ExecutionProgress(ExecutionProgressPayload {
                kind: ProgressKind::Turn,
                turns: Some(2),
                input_tokens: Some(1_200),
                output_tokens: Some(340),
                tool_calls: Some(5),
                host: None,
                port: None,
                denials: None,
            }),
        ),
        (
            Worker,
            P::ExecutionWaiting(ExecutionWaitingPayload {
                reason: WaitingReason::Approval,
                approval_request_id: u(60),
            }),
        ),
        (
            Worker,
            P::ExecutionCompleted(ExecutionCompletedPayload {
                // D8: free-form numbers are floats in a sample.
                output: json!({"passed": 3.0, "ok": true, "names": ["a", "b"],
                    "nested": {"ratio": 0.5, "none": null}}),
                usage: Some(usage_full()),
            }),
        ),
        (
            Worker,
            P::ExecutionFailed(ExecutionFailedPayload {
                error: ExecutionError {
                    code: "limit.output".into(),
                    message: "output too large".into(),
                },
                worker_spawned: None,
                final_worker_seq: None,
                exit_code: None,
                signal: None,
                reason: None,
            }),
        ),
        (
            Worker,
            P::ExecutionCancelled(ExecutionCancelledPayload {
                confirmed: true,
                final_worker_seq: None,
            }),
        ),
        (
            Worker,
            P::AgentStarted(AgentStartedPayload {
                cli_version: "2.0.1".into(),
                model: "model-1".into(),
                capabilities: vec!["subagents".into(), "mcp".into()],
            }),
        ),
        (
            Worker,
            P::AgentToolCall(AgentToolCallPayload {
                tool_name: "fs.read".into(),
                arguments_excerpt: "{\"path\":\"a.rs\"}".into(),
                result_excerpt: "fn main() {}".into(),
                truncated: true,
                original_bytes: Some(20_000),
                policy_decision: PolicyDecision::Allowed,
                outcome: ToolOutcome::Completed,
                duration_ms: 1_250,
            }),
        ),
        (
            Worker,
            P::AgentDelegated(AgentDelegatedPayload {
                child_execution_id: AgentExecutionId::from_uuid(u(61)),
                parent_execution_id: exec(),
                purpose: "review the diff".into(),
                subagent_name: None,
                delegation_ref: None,
            }),
        ),
        (
            Worker,
            P::AgentCompleted(AgentCompletedPayload {
                execution_id: exec(),
                status: OutputStatus::Completed,
                usage: Some(usage_full()),
            }),
        ),
        (
            Worker,
            P::EvidenceCreated(EvidenceCreatedPayload {
                logical_path: "reports/out.json".into(),
                sha256: SHA.into(),
                size_bytes: 2_048,
                media_type: "application/json".into(),
            }),
        ),
        (
            Worker,
            P::ApprovalRequired(ApprovalRequiredPayload {
                approval_request_id: u(60),
                kind: ApprovalKind::ShellCommand,
                command_preview: "git push origin main".into(),
                cwd: "/work/repo".into(),
                command_sha256: SHA.into(),
            }),
        ),
        (
            Run,
            P::ApprovalGranted(ApprovalGrantedPayload {
                approval_id: ApprovalId::from_uuid(u(62)),
                approver_user_id: user(),
            }),
        ),
        (
            Run,
            P::ApprovalRejected(ApprovalRejectedPayload {
                approval_id: ApprovalId::from_uuid(u(62)),
                reason: ApprovalRejectReason::Expired,
                approver_user_id: None,
            }),
        ),
        (
            Run,
            P::WorkflowRunStateChanged(WorkflowRunStateChangedPayload {
                from: None,
                to: WorkflowRunState::Created,
                sub_state: None,
                reason: "submitted".into(),
                actor: user_actor(),
                cancel_requested: false,
            }),
        ),
        (
            Run,
            P::WorkflowTaskStateChanged(WorkflowTaskStateChangedPayload {
                task_id: task(),
                from: None,
                to: WorkflowTaskState::Pending,
                execution_id: None,
                attempt: None,
                reason: "created".into(),
                actor: system_actor(),
            }),
        ),
        (
            Run,
            P::ExecutionLeaseExpired(ExecutionLeaseExpiredPayload {
                node_id: node(),
                decision: LeaseDecision::Requeue,
            }),
        ),
        (
            Daemon,
            P::WorkerStarted(WorkerStartedPayload {
                worker_id: worker(),
                isolation: IsolationProfile::Container,
                pid: 4_242,
                ignored_entries: Some(3),
            }),
        ),
        (
            Daemon,
            P::WorkerExited(WorkerExitedPayload {
                worker_id: worker(),
                exit_code: Some(0),
                signal: None,
                duration_ms: 5_000,
                resource_usage: Some(usage_full()),
                final_worker_seq: 41,
            }),
        ),
        (Node, P::NodeAvailable(NodeAvailablePayload {})),
        (
            Daemon,
            P::EventsDiscarded(EventsDiscardedPayload {
                stream_id: StreamId::from_uuid(u(21)),
                from_seq: 5,
                to_seq: 9,
                reason: DiscardReason::Fenced,
            }),
        ),
    ]
}

/// Edge variants with teeth: `Some(0)` and `Some(false)` optionals (present, not absent), default
/// non-optionals (`false`, `0`, empty string, empty list), absent optionals, the other streams a type
/// may use (06 section 4), and every value of the closed vocabularies.
fn variant_samples() -> Vec<(StreamKind, EventPayload)> {
    use EventPayload as P;
    use StreamKind::{Daemon, Node, Run, Worker};
    let mut v = vec![
        (
            Node,
            P::NodeRegistered(NodeRegisteredPayload {
                kind: NodeKind::Shared,
                owner_user_id: None,
                cert_serial: "ff".into(),
            }),
        ),
        (
            Run,
            P::TaskCreated(TaskCreatedPayload {
                task_key: "solo".into(),
                depends_on: vec![],
            }),
        ),
        (
            Run,
            P::TaskDispatched(TaskDispatchedPayload {
                node_id: node(),
                attempt: 0,
                command_id: CommandId::from_uuid(u(51)),
                lease_expires_at: ts(1_765_000_123, 456_000_000),
            }),
        ),
        (
            Worker,
            P::ExecutionProgress(ExecutionProgressPayload {
                kind: ProgressKind::Usage,
                turns: Some(0),
                input_tokens: Some(0),
                output_tokens: Some(0),
                tool_calls: Some(0),
                host: None,
                port: None,
                denials: None,
            }),
        ),
        (
            Daemon,
            P::ExecutionProgress(ExecutionProgressPayload {
                kind: ProgressKind::PolicyDenied,
                turns: None,
                input_tokens: None,
                output_tokens: None,
                tool_calls: None,
                host: Some("evil.example.com".into()),
                port: Some(443),
                denials: Some(2),
            }),
        ),
        (
            Worker,
            P::ExecutionCompleted(ExecutionCompletedPayload {
                output: Value::Null,
                usage: None,
            }),
        ),
        (
            Worker,
            P::ExecutionCompleted(ExecutionCompletedPayload {
                output: json!("done"),
                usage: Some(usage_zero()),
            }),
        ),
        (
            Worker,
            P::ExecutionCompleted(ExecutionCompletedPayload {
                output: json!([1.5, {"k": []}, false]),
                usage: Some(usage_absent()),
            }),
        ),
        (
            Worker,
            P::ExecutionFailed(ExecutionFailedPayload {
                error: ExecutionError {
                    code: "adapter.crashed".into(),
                    message: String::new(),
                },
                worker_spawned: None,
                final_worker_seq: None,
                exit_code: None,
                signal: None,
                reason: Some("exit_without_result".into()),
            }),
        ),
        (
            Daemon,
            P::ExecutionFailed(ExecutionFailedPayload {
                error: ExecutionError {
                    code: "worker.orphaned".into(),
                    message: "gone".into(),
                },
                worker_spawned: Some(false),
                final_worker_seq: Some(0),
                exit_code: Some(0),
                signal: Some("SIGKILL".into()),
                reason: Some("rejected".into()),
            }),
        ),
        (
            Daemon,
            P::ExecutionFailed(ExecutionFailedPayload {
                error: ExecutionError {
                    code: "daemon.restart".into(),
                    message: "restart".into(),
                },
                worker_spawned: Some(true),
                final_worker_seq: Some(17),
                exit_code: Some(-9),
                signal: None,
                reason: Some("daemon_restart".into()),
            }),
        ),
        (
            Daemon,
            P::ExecutionCancelled(ExecutionCancelledPayload {
                confirmed: true,
                final_worker_seq: Some(0),
            }),
        ),
        (
            Run,
            P::ExecutionCancelled(ExecutionCancelledPayload {
                confirmed: false,
                final_worker_seq: None,
            }),
        ),
        (
            Worker,
            P::AgentStarted(AgentStartedPayload {
                cli_version: String::new(),
                model: String::new(),
                capabilities: vec![],
            }),
        ),
        (
            Worker,
            P::AgentToolCall(AgentToolCallPayload {
                tool_name: "shell.exec".into(),
                arguments_excerpt: "rm -rf".into(),
                result_excerpt: String::new(),
                truncated: false,
                original_bytes: Some(0),
                policy_decision: PolicyDecision::Denied,
                outcome: ToolOutcome::Interrupted,
                duration_ms: 0,
            }),
        ),
        (
            Worker,
            P::AgentToolCall(AgentToolCallPayload {
                tool_name: "fs.write".into(),
                arguments_excerpt: String::new(),
                result_excerpt: "boom".into(),
                truncated: false,
                original_bytes: None,
                policy_decision: PolicyDecision::Allowed,
                outcome: ToolOutcome::Error,
                duration_ms: 7,
            }),
        ),
        (
            Worker,
            P::AgentCompleted(AgentCompletedPayload {
                execution_id: AgentExecutionId::from_uuid(u(61)),
                status: OutputStatus::Cancelled,
                usage: None,
            }),
        ),
        (
            Daemon,
            P::EvidenceCreated(EvidenceCreatedPayload {
                logical_path: "_daemon/execution-log.jsonl".into(),
                sha256: SHA.into(),
                size_bytes: 0,
                media_type: "application/x-ndjson".into(),
            }),
        ),
        (
            Run,
            P::ApprovalRejected(ApprovalRejectedPayload {
                approval_id: ApprovalId::from_uuid(u(62)),
                reason: ApprovalRejectReason::Rejected,
                approver_user_id: Some(user()),
            }),
        ),
        (
            Run,
            P::WorkflowRunStateChanged(WorkflowRunStateChangedPayload {
                from: Some(WorkflowRunState::Running),
                to: WorkflowRunState::Running,
                sub_state: Some(RunSubState::WaitingForApproval),
                reason: "approval_required".into(),
                actor: system_actor(),
                cancel_requested: true,
            }),
        ),
        (
            Run,
            P::WorkflowTaskStateChanged(WorkflowTaskStateChangedPayload {
                task_id: task(),
                from: Some(WorkflowTaskState::Running),
                to: WorkflowTaskState::Retrying,
                execution_id: Some(exec()),
                attempt: Some(0),
                reason: "retry".into(),
                actor: user_actor(),
            }),
        ),
        (
            Daemon,
            P::WorkerExited(WorkerExitedPayload {
                worker_id: worker(),
                exit_code: None,
                signal: Some("SIGTERM".into()),
                duration_ms: 0,
                resource_usage: None,
                final_worker_seq: 0,
            }),
        ),
        (
            Daemon,
            P::WorkerExited(WorkerExitedPayload {
                worker_id: worker(),
                exit_code: Some(-1),
                signal: None,
                duration_ms: 1,
                resource_usage: Some(usage_zero()),
                final_worker_seq: 1,
            }),
        ),
        (
            Daemon,
            P::EventsDiscarded(EventsDiscardedPayload {
                stream_id: StreamId::from_uuid(u(21)),
                from_seq: 0,
                to_seq: 0,
                reason: DiscardReason::Rejected,
            }),
        ),
    ];
    v.push((
        Daemon,
        P::EventsDiscarded(EventsDiscardedPayload {
            stream_id: StreamId::from_uuid(u(21)),
            from_seq: 1,
            to_seq: 2,
            reason: DiscardReason::Damaged,
        }),
    ));
    for r in TaskRejectedReason::ALL {
        v.push((
            Daemon,
            P::TaskRejected(TaskRejectedPayload {
                command_id: CommandId::from_uuid(u(50)),
                reason: *r,
            }),
        ));
    }
    for d in LeaseDecision::ALL {
        v.push((
            Run,
            P::ExecutionLeaseExpired(ExecutionLeaseExpiredPayload {
                node_id: node(),
                decision: *d,
            }),
        ));
    }
    v.push((
        Node,
        P::NodeUnavailable(NodeUnavailablePayload {
            reason: NodeUnavailableReason::Disabled,
        }),
    ));
    v.push((
        Worker,
        P::ExecutionStarted(ExecutionStartedPayload {
            framework_id: AgentFrameworkId::parse("a").unwrap(),
            adapter_version: String::new(),
            credential_mode: CredentialMode::ApiKey,
        }),
    ));
    v.push((
        Daemon,
        P::WorkerStarted(WorkerStartedPayload {
            worker_id: worker(),
            isolation: IsolationProfile::Process,
            pid: 0,
            ignored_entries: None,
        }),
    ));
    v
}

fn all_samples() -> Vec<(StreamKind, EventPayload)> {
    let mut v = base_samples();
    v.extend(variant_samples());
    v
}

fn sample(t: EventType, kind: StreamKind) -> EventPayload {
    all_samples()
        .into_iter()
        .find(|(k, p)| *k == kind && p.event_type() == t)
        .unwrap_or_else(|| panic!("no sample of {t} on {kind}"))
        .1
}

/// Event numbers of `event.proto`, written out so a renumbering is seen.
fn wire_number(t: EventType) -> i32 {
    use EventType as T;
    match t {
        T::NodeRegistered => 1,
        T::NodeHeartbeat => 2,
        T::NodeUnavailable => 3,
        T::TaskCreated => 4,
        T::TaskDispatched => 5,
        T::TaskAccepted => 6,
        T::TaskRejected => 7,
        T::ExecutionStarted => 8,
        T::ExecutionProgress => 9,
        T::ExecutionWaiting => 10,
        T::ExecutionCompleted => 11,
        T::ExecutionFailed => 12,
        T::ExecutionCancelled => 13,
        T::AgentStarted => 14,
        T::AgentToolCall => 15,
        T::AgentDelegated => 16,
        T::AgentCompleted => 17,
        T::EvidenceCreated => 18,
        T::ApprovalRequired => 19,
        T::ApprovalGranted => 20,
        T::ApprovalRejected => 21,
        T::WorkflowRunStateChanged => 22,
        T::WorkflowTaskStateChanged => 23,
        T::ExecutionLeaseExpired => 24,
        T::WorkerStarted => 25,
        T::WorkerExited => 26,
        T::NodeAvailable => 27,
        T::EventsDiscarded => 28,
    }
}

// ---------------------------------------------------------------------------------------------
// negative-case harness
// ---------------------------------------------------------------------------------------------

fn wire_of(kind: StreamKind, p: EventPayload) -> pb::PlatformEvent {
    event_to_proto(&event(kind, p, 7))
}

/// Converts the wire event of sample `p` after `f` broke it. First proves that the unmutated message
/// converts to the original, so the refusal that follows is caused by `f` alone.
fn broken(
    kind: StreamKind,
    p: EventPayload,
    f: impl FnOnce(&mut pb::PlatformEvent),
) -> Result<PlatformEvent, ConvertError> {
    let ok = event(kind, p, 7);
    let mut w = event_to_proto(&ok);
    assert_eq!(
        event_from_proto(w.clone(), kind).as_ref(),
        Ok(&ok),
        "control: the unmutated message must convert"
    );
    f(&mut w);
    event_from_proto(w, kind)
}

fn event_err(r: Result<PlatformEvent, ConvertError>) -> EventError {
    match r {
        Err(ConvertError::Event(e)) => e,
        other => panic!("expected an EventError, got {other:?}"),
    }
}

macro_rules! setp {
    ($e:expr, $variant:ident, $m:ident => $body:expr) => {
        match $e.payload.as_mut() {
            Some(PbPayload::$variant($m)) => {
                $body;
            }
            _ => panic!("sample has another payload variant"),
        }
    };
}

// =============================================================================================
// A-19: every event type, domain -> proto binary -> domain
// =============================================================================================

#[test]
fn a19_samples_cover_exactly_the_27_stored_event_types() {
    assert_eq!(EventType::ALL.len(), 28);
    let want: BTreeSet<&str> = EventType::ALL
        .iter()
        .filter(|t| **t != EventType::NodeHeartbeat)
        .map(|t| t.as_str())
        .collect();
    assert_eq!(want.len(), 27);
    let got: BTreeSet<&str> = base_samples()
        .iter()
        .map(|(_, p)| p.event_type().as_str())
        .collect();
    assert_eq!(base_samples().len(), 27, "one base sample per stored type");
    assert_eq!(got, want);
}

#[test]
fn a19_every_event_type_round_trips_through_proto_binary() {
    for (i, (kind, payload)) in all_samples().into_iter().enumerate() {
        let t = payload.event_type();
        let original = event(kind, payload, i as u64 + 1);
        let wire = event_to_proto(&original);
        assert_eq!(wire.event_type, wire_number(t), "{t}: wire event type");
        assert!(wire.payload.is_some(), "{t}: oneof payload is set");

        let bytes = wire.encode_to_vec();
        let decoded = pb::PlatformEvent::decode(bytes.as_slice()).expect("decodes");
        assert_eq!(decoded, wire, "{t} on {kind}: proto binary round trip");
        let back = event_from_proto(decoded, kind)
            .unwrap_or_else(|e| panic!("{t} on {kind}: back to the domain failed: {e}"));
        assert_eq!(back, without_recorded_at(&original), "{t} on {kind}");
        assert_eq!(back.stream_kind(), kind);
    }
}

#[test]
fn a19_presence_is_kept_zero_is_not_absent() {
    // (`task_changed_with_execution` is defined with the D25 tests below.)
    // An explicit fence 0 stays present; an absent fence stays absent (proto3 optional). Fence 0 is
    // legal on the run stream only (D25; 05 E2: a task change with an execution before any fence).
    let p = task_changed_with_execution();
    let mut env = envelope(StreamKind::Run, &p, 1);
    env.fence = Some(0);
    let e = PlatformEvent::new(env, p, StreamKind::Run).unwrap();
    let w = event_to_proto(&e);
    assert_eq!(w.fence, Some(0));
    let back = event_from_proto(
        pb::PlatformEvent::decode(w.encode_to_vec().as_slice()).unwrap(),
        StreamKind::Run,
    )
    .unwrap();
    assert_eq!(back.envelope().fence, Some(0));

    // Node event: fence absent, workspace absent.
    let n = event(
        StreamKind::Node,
        sample(EventType::NodeAvailable, StreamKind::Node),
        1,
    );
    let w = event_to_proto(&n);
    assert_eq!(w.fence, None);
    assert_eq!(w.workspace_id, None);
    assert_eq!(w.worker_id, None);
}

#[test]
fn a19_a_hand_written_wire_event_converts_to_the_expected_domain_value() {
    // Wire first: independent of event_to_proto.
    let w = pb::PlatformEvent {
        event_id: u(100).to_string(),
        event_type: 13, // EXECUTION_CANCELLED
        schema_version: 1,
        organization_id: u(ORG).to_string(),
        workspace_id: Some(u(WS).to_string()),
        project_id: Some(u(PROJECT).to_string()),
        workflow_run_id: Some(u(RUN).to_string()),
        task_id: Some(u(TASK).to_string()),
        execution_id: Some(u(EXEC).to_string()),
        node_id: Some(u(NODE).to_string()),
        worker_id: Some(u(WORKER).to_string()),
        stream_id: u(20).to_string(),
        sequence: 9,
        fence: Some(1),
        // D26: a wire value of recordedAt is not read.
        recorded_at: Some(pbjson_types::Timestamp {
            seconds: 1_765_000_050,
            nanos: 0,
        }),
        occurred_at: Some(pbjson_types::Timestamp {
            seconds: 1_765_000_000,
            nanos: 500,
        }),
        source: Some(pb::EventSource {
            r#type: "worker".into(),
            id: "worker-8".into(),
        }),
        correlation_id: u(RUN).to_string(),
        payload: Some(PbPayload::ExecutionCancelled(
            pb::ExecutionCancelledPayload {
                confirmed: true,
                final_worker_seq: None,
            },
        )),
        ..Default::default()
    };
    let e = event_from_proto(w.clone(), StreamKind::Worker).unwrap();
    let v = e.envelope();
    assert_eq!(v.event_type, EventType::ExecutionCancelled);
    assert_eq!(v.sequence, 9);
    assert_eq!(v.fence, Some(1));
    assert_eq!(v.execution_id, Some(exec()));
    assert_eq!(v.occurred_at, ts(1_765_000_000, 500));
    assert_eq!(v.recorded_at, None);
    assert_eq!(v.source.kind, SourceType::Worker);
    assert_eq!(
        e.payload(),
        &EventPayload::ExecutionCancelled(ExecutionCancelledPayload {
            confirmed: true,
            final_worker_seq: None
        })
    );
    // Everything but the dropped recordedAt comes back out.
    assert_eq!(
        event_to_proto(&e),
        pb::PlatformEvent {
            recorded_at: None,
            ..w
        }
    );
}

// ---- NODE_HEARTBEAT goes through heartbeat_* ----

fn heartbeats() -> Vec<Heartbeat> {
    vec![
        Heartbeat {
            capacity: Capacity {
                max_workers: 4,
                running_workers: 2,
                waiting_approval: 1,
                spool_used_percent: 80,
                disk_free_bytes: 10_000_000_000,
                health: NodeHealth::Degraded,
                health_reasons: vec![DegradedReason::SpoolHigh, DegradedReason::CertExpiring],
            },
            running: vec![
                RunningExecution {
                    execution_id: exec(),
                    fence: 3,
                    worker_id: Some(worker()),
                },
                RunningExecution {
                    execution_id: AgentExecutionId::from_uuid(u(61)),
                    fence: 0,
                    worker_id: None,
                },
            ],
        },
        Heartbeat {
            capacity: Capacity {
                max_workers: 0,
                running_workers: 0,
                waiting_approval: 0,
                spool_used_percent: 0,
                disk_free_bytes: 0,
                health: NodeHealth::Ok,
                health_reasons: vec![],
            },
            running: vec![],
        },
        Heartbeat {
            capacity: Capacity {
                max_workers: 1,
                running_workers: 1,
                waiting_approval: 0,
                spool_used_percent: 100,
                disk_free_bytes: u64::MAX,
                health: NodeHealth::Draining,
                health_reasons: vec![
                    DegradedReason::DiskLow,
                    DegradedReason::ProbeFailed,
                    DegradedReason::SandboxUnavailable,
                ],
            },
            running: vec![],
        },
    ]
}

#[test]
fn a19_node_heartbeat_round_trips_through_heartbeat_conversions() {
    for h in heartbeats() {
        let wire = heartbeat_to_proto(&h);
        let decoded = pb::Heartbeat::decode(wire.encode_to_vec().as_slice()).unwrap();
        assert_eq!(decoded, wire);
        assert_eq!(heartbeat_from_proto(decoded).unwrap(), h);
    }
}

#[test]
fn a19_heartbeat_refusals() {
    let good = heartbeat_to_proto(&heartbeats().remove(0));
    assert!(heartbeat_from_proto(good.clone()).is_ok(), "control");

    let mut w = good.clone();
    w.capacity = None;
    assert!(matches!(
        heartbeat_from_proto(w),
        Err(ConvertError::Missing(_))
    ));
    for bad in ["", "OK", "healthy", "ok "] {
        let mut w = good.clone();
        w.capacity.as_mut().unwrap().health = bad.into();
        assert!(
            matches!(heartbeat_from_proto(w), Err(ConvertError::Unknown(_))),
            "health {bad:?}"
        );
    }
    let mut w = good.clone();
    w.capacity
        .as_mut()
        .unwrap()
        .health_reasons
        .push("bogus".into());
    assert!(matches!(
        heartbeat_from_proto(w),
        Err(ConvertError::Unknown(_))
    ));
    let mut w = good.clone();
    w.running[0].execution_id = u(6).to_string().to_uppercase();
    assert!(matches!(
        heartbeat_from_proto(w),
        Err(ConvertError::Invalid(_))
    ));
    let mut w = good;
    w.running[0].worker_id = Some("not-a-uuid".into());
    assert!(matches!(
        heartbeat_from_proto(w),
        Err(ConvertError::Invalid(_))
    ));
}

#[test]
fn a19_a_heartbeat_is_not_a_stored_event() {
    // NODE_HEARTBEAT on the event path: no payload, or another payload, is refused.
    let mut w = wire_of(
        StreamKind::Node,
        sample(EventType::NodeAvailable, StreamKind::Node),
    );
    w.event_type = wire_number(EventType::NodeHeartbeat);
    assert_eq!(
        event_err(event_from_proto(w.clone(), StreamKind::Node)),
        EventError::PayloadTypeMismatch {
            envelope: EventType::NodeHeartbeat,
            payload: EventType::NodeAvailable
        }
    );
    w.payload = None;
    assert!(matches!(
        event_from_proto(w, StreamKind::Node),
        Err(ConvertError::Missing(_))
    ));
}

// =============================================================================================
// A-20: stored JSON (payload_to_json / payload_from_json) and the D8 facts
// =============================================================================================

#[test]
fn a20_every_stored_type_round_trips_through_json() {
    for (kind, payload) in all_samples() {
        let t = payload.event_type();
        let json = payload_to_json(&payload);
        assert!(json.is_object(), "{t}: a payload is a JSON object");
        let back = payload_from_json(t, json.clone())
            .unwrap_or_else(|e| panic!("{t} on {kind}: read back failed: {e}"));
        assert_eq!(back, payload, "{t} on {kind}");
        // Stable: writing what was read gives the same JSON.
        assert_eq!(payload_to_json(&back), json, "{t}: write is stable");
    }
}

#[test]
fn a20_the_stored_json_is_the_protobuf_json_mapping() {
    let id = |n| u(n).to_string();
    // (payload, literal) pairs, written by hand from the D8 rules: lowerCamelCase keys, 64-bit
    // integers as strings, 32-bit integers as numbers, defaults omitted, optionals written when set.
    let cases: Vec<(EventPayload, Value)> = vec![
        (
            sample(EventType::TaskDispatched, StreamKind::Run),
            json!({
                "nodeId": id(NODE),
                "attempt": "3",
                "commandId": id(50),
                "leaseExpiresAt": "2025-12-06T05:46:40+00:00",
            }),
        ),
        (
            sample(EventType::TaskCreated, StreamKind::Run),
            json!({"taskKey": "build", "dependsOn": ["lint", "fmt"]}),
        ),
        (
            EventPayload::TaskCreated(TaskCreatedPayload {
                task_key: "solo".into(),
                depends_on: vec![],
            }),
            json!({"taskKey": "solo"}),
        ),
        (
            EventPayload::NodeAvailable(NodeAvailablePayload {}),
            json!({}),
        ),
        (
            EventPayload::NodeRegistered(NodeRegisteredPayload {
                kind: NodeKind::Shared,
                owner_user_id: None,
                cert_serial: "0a1b".into(),
            }),
            json!({"kind": "shared", "certSerial": "0a1b"}),
        ),
        (
            sample(EventType::NodeRegistered, StreamKind::Node),
            json!({"kind": "personal", "ownerUserId": id(USER), "certSerial": "0a1b2c3d"}),
        ),
        (
            EventPayload::ExecutionCancelled(ExecutionCancelledPayload {
                confirmed: false,
                final_worker_seq: None,
            }),
            json!({}),
        ),
        (
            EventPayload::ExecutionCancelled(ExecutionCancelledPayload {
                confirmed: true,
                final_worker_seq: Some(0),
            }),
            json!({"confirmed": true, "finalWorkerSeq": "0"}),
        ),
        (
            EventPayload::ExecutionFailed(ExecutionFailedPayload {
                error: ExecutionError {
                    code: "worker.orphaned".into(),
                    message: "gone".into(),
                },
                worker_spawned: Some(false),
                final_worker_seq: Some(0),
                exit_code: Some(0),
                signal: Some("SIGKILL".into()),
                reason: Some("rejected".into()),
            }),
            json!({
                "error": {"code": "worker.orphaned", "message": "gone"},
                "workerSpawned": false,
                "finalWorkerSeq": "0",
                "exitCode": 0,
                "signal": "SIGKILL",
                "reason": "rejected",
            }),
        ),
        (
            EventPayload::ExecutionFailed(ExecutionFailedPayload {
                error: ExecutionError {
                    code: "limit.output".into(),
                    message: String::new(),
                },
                worker_spawned: None,
                final_worker_seq: None,
                exit_code: None,
                signal: None,
                reason: None,
            }),
            json!({"error": {"code": "limit.output"}}),
        ),
        (
            sample(EventType::ExecutionProgress, StreamKind::Worker),
            json!({"kind": "turn", "turns": 2, "inputTokens": "1200", "outputTokens": "340", "toolCalls": 5}),
        ),
        (
            EventPayload::ExecutionProgress(ExecutionProgressPayload {
                kind: ProgressKind::Usage,
                turns: Some(0),
                input_tokens: Some(0),
                output_tokens: Some(0),
                tool_calls: Some(0),
                host: None,
                port: None,
                denials: None,
            }),
            json!({"kind": "usage", "turns": 0, "inputTokens": "0", "outputTokens": "0", "toolCalls": 0}),
        ),
        (
            sample(EventType::ExecutionProgress, StreamKind::Daemon),
            json!({"kind": "policy.denied", "host": "evil.example.com", "port": 443, "denials": 2}),
        ),
        (
            sample(EventType::AgentToolCall, StreamKind::Worker),
            json!({
                "toolName": "fs.read",
                "argumentsExcerpt": "{\"path\":\"a.rs\"}",
                "resultExcerpt": "fn main() {}",
                "truncated": true,
                "originalBytes": "20000",
                "policyDecision": "allowed",
                "outcome": "completed",
                "durationMs": "1250",
            }),
        ),
        (
            EventPayload::AgentToolCall(AgentToolCallPayload {
                tool_name: "shell.exec".into(),
                arguments_excerpt: "rm".into(),
                result_excerpt: String::new(),
                truncated: false,
                original_bytes: Some(0),
                policy_decision: PolicyDecision::Denied,
                outcome: ToolOutcome::Interrupted,
                duration_ms: 0,
            }),
            json!({
                "toolName": "shell.exec",
                "argumentsExcerpt": "rm",
                "originalBytes": "0",
                "policyDecision": "denied",
                "outcome": "interrupted",
            }),
        ),
        (
            sample(EventType::EvidenceCreated, StreamKind::Worker),
            json!({"logicalPath": "reports/out.json", "sha256": SHA, "sizeBytes": "2048",
                   "mediaType": "application/json"}),
        ),
        (
            sample(EventType::WorkerStarted, StreamKind::Daemon),
            json!({"workerId": id(WORKER), "isolation": "container", "pid": 4242,
                   "ignoredEntries": "3"}),
        ),
        (
            EventPayload::WorkerStarted(WorkerStartedPayload {
                worker_id: worker(),
                isolation: IsolationProfile::Process,
                pid: 1,
                ignored_entries: None,
            }),
            json!({"workerId": id(WORKER), "isolation": "process", "pid": 1}),
        ),
        (
            EventPayload::WorkerStarted(WorkerStartedPayload {
                worker_id: worker(),
                isolation: IsolationProfile::Process,
                pid: 1,
                ignored_entries: Some(0),
            }),
            json!({"workerId": id(WORKER), "isolation": "process", "pid": 1,
                   "ignoredEntries": "0"}),
        ),
        (
            EventPayload::WorkerExited(WorkerExitedPayload {
                worker_id: worker(),
                exit_code: None,
                signal: Some("SIGTERM".into()),
                duration_ms: 0,
                resource_usage: None,
                final_worker_seq: 0,
            }),
            json!({"workerId": id(WORKER), "signal": "SIGTERM"}),
        ),
        (
            sample(EventType::EventsDiscarded, StreamKind::Daemon),
            json!({"streamId": id(21), "fromSeq": "5", "toSeq": "9", "reason": "fenced"}),
        ),
        (
            sample(EventType::WorkflowRunStateChanged, StreamKind::Run),
            json!({"to": "created", "reason": "submitted",
                   "actor": {"type": "user", "id": id(USER)}}),
        ),
        (
            EventPayload::WorkflowRunStateChanged(WorkflowRunStateChangedPayload {
                from: Some(WorkflowRunState::Running),
                to: WorkflowRunState::Running,
                sub_state: Some(RunSubState::WaitingForApproval),
                reason: "approval_required".into(),
                actor: system_actor(),
                cancel_requested: true,
            }),
            json!({"from": "running", "to": "running", "subState": "waiting_for_approval",
                   "reason": "approval_required",
                   "actor": {"type": "system", "id": "orchestrator"},
                   "cancelRequested": true}),
        ),
        (
            EventPayload::WorkflowTaskStateChanged(WorkflowTaskStateChangedPayload {
                task_id: task(),
                from: Some(WorkflowTaskState::Running),
                to: WorkflowTaskState::Retrying,
                execution_id: Some(exec()),
                attempt: Some(0),
                reason: "retry".into(),
                actor: user_actor(),
            }),
            json!({"taskId": id(TASK), "from": "running", "to": "retrying",
                   "executionId": id(EXEC), "attempt": "0", "reason": "retry",
                   "actor": {"type": "user", "id": id(USER)}}),
        ),
        (
            EventPayload::ExecutionLeaseExpired(ExecutionLeaseExpiredPayload {
                node_id: node(),
                decision: LeaseDecision::Fail,
            }),
            json!({"nodeId": id(NODE), "decision": "fail"}),
        ),
        (
            EventPayload::ApprovalRejected(ApprovalRejectedPayload {
                approval_id: ApprovalId::from_uuid(u(62)),
                reason: ApprovalRejectReason::Expired,
                approver_user_id: None,
            }),
            json!({"approvalId": id(62), "reason": "expired"}),
        ),
        (
            sample(EventType::ExecutionCompleted, StreamKind::Worker),
            json!({
                "output": {"passed": 3.0, "ok": true, "names": ["a", "b"],
                           "nested": {"ratio": 0.5, "none": null}},
                "usage": {
                    "wallClockMs": "9000", "cpuMs": "4000", "maxRssBytes": "1048576",
                    "models": [{"model": "claude-x", "inputTokens": "100", "outputTokens": "50"}],
                    "costMicroUsd": "12345", "turns": 3, "toolCalls": 4, "toolCallsDenied": 1,
                    "subagents": 2, "attribution": "exact",
                },
            }),
        ),
    ];
    for (payload, literal) in cases {
        let t = payload.event_type();
        assert_eq!(payload_to_json(&payload), literal, "{t}: write");
        let read = payload_from_json(t, literal.clone())
            .unwrap_or_else(|e| panic!("{t}: the literal does not read: {e}"));
        assert_eq!(read, payload, "{t}: read");
        assert_eq!(payload_to_json(&read), literal, "{t}: literal is stable");
    }
}

fn delegated_with(name: Option<&str>, reference: Option<&str>) -> EventPayload {
    EventPayload::AgentDelegated(AgentDelegatedPayload {
        child_execution_id: AgentExecutionId::from_uuid(u(61)),
        parent_execution_id: exec(),
        purpose: "review the diff".into(),
        subagent_name: name.map(Into::into),
        delegation_ref: reference.map(Into::into),
    })
}

#[test]
fn r2_agent_delegated_fields_round_trip_through_json_and_proto() {
    let t = EventType::AgentDelegated;
    let with = delegated_with(Some("general-purpose"), Some("toolu_01ABC"));
    let json = payload_to_json(&with);
    // pbjson names are camelCase.
    assert_eq!(json["subagentName"], "general-purpose");
    assert_eq!(json["delegationRef"], "toolu_01ABC");
    assert_eq!(payload_from_json(t, json.clone()).unwrap(), with);
    assert_eq!(
        payload_to_json(&payload_from_json(t, json).unwrap()),
        payload_to_json(&with)
    );
    // Binary round trip of the whole event keeps them.
    let e = event(StreamKind::Worker, with, 7);
    let bytes = event_to_proto(&e).encode_to_vec();
    let back = event_from_proto(
        pb::PlatformEvent::decode(bytes.as_slice()).unwrap(),
        StreamKind::Worker,
    );
    assert_eq!(back.as_ref(), Ok(&e));
    // Only one of the two.
    for p in [
        delegated_with(Some("explorer"), None),
        delegated_with(None, Some("toolu_2")),
    ] {
        let j = payload_to_json(&p);
        assert_eq!(payload_from_json(t, j).unwrap(), p);
    }
}

#[test]
fn r2_old_agent_delegated_payload_is_unchanged() {
    // A payload without the R2 fields writes no key for them, so stored JSON and its hash bytes
    // are those of before R2; the literal below is the pre-R2 stored form.
    let t = EventType::AgentDelegated;
    let old = json!({"childExecutionId": u(61), "parentExecutionId": u(EXEC), "purpose": "review the diff"});
    let read = payload_from_json(t, old.clone()).unwrap();
    assert_eq!(read, delegated_with(None, None));
    let written = payload_to_json(&read);
    assert_eq!(written, old);
    assert_eq!(
        written.to_string(),
        old.to_string(),
        "same bytes, not only same value"
    );
    // Binary: no tag 4 or 5 when absent.
    let m = pb::AgentDelegatedPayload {
        child_execution_id: u(61).to_string(),
        parent_execution_id: u(EXEC).to_string(),
        purpose: "review the diff".into(),
        subagent_name: None,
        delegation_ref: None,
    };
    let b = m.encode_to_vec();
    let mut old_bytes = Vec::new();
    for (tag, v) in [
        (1u8, &m.child_execution_id),
        (2, &m.parent_execution_id),
        (3, &m.purpose),
    ] {
        old_bytes.push(tag << 3 | 2);
        old_bytes.push(u8::try_from(v.len()).unwrap());
        old_bytes.extend_from_slice(v.as_bytes());
    }
    assert_eq!(b, old_bytes);
}

#[test]
fn r2_agent_delegated_invalid_fields_are_refused_on_the_wire_and_in_json() {
    let t = EventType::AgentDelegated;
    for (field, bad) in [
        ("subagentName", String::new()),
        ("subagentName", "a".repeat(257)),
        ("delegationRef", "a\u{1}b".into()),
    ] {
        let mut j = payload_to_json(&delegated_with(None, None));
        j[field] = json!(bad);
        let p = payload_from_json(t, j).unwrap();
        let r = PlatformEvent::new(envelope(StreamKind::Worker, &p, 7), p, StreamKind::Worker);
        assert_eq!(r.unwrap_err(), EventError::InvalidDelegationField(field));
    }
    let r = broken(StreamKind::Worker, delegated_with(Some("x"), None), |w| {
        setp!(w, AgentDelegated, m => m.delegation_ref = Some(String::new()));
    });
    assert_eq!(
        event_err(r),
        EventError::InvalidDelegationField("delegationRef")
    );
}

#[test]
fn a20_event_names_never_reach_the_stored_payload() {
    // D8: closed vocabularies are strings; no EVENT_TYPE_ name is written.
    for (_, payload) in all_samples() {
        let text = payload_to_json(&payload).to_string();
        assert!(!text.contains("EVENT_TYPE_"), "{text}");
        assert!(!text.contains("COMMAND_TYPE_"), "{text}");
    }
}

#[test]
fn a20_free_form_numbers_are_floats() {
    let completed = |output: Value| {
        EventPayload::ExecutionCompleted(ExecutionCompletedPayload {
            output,
            usage: None,
        })
    };
    // Write: an integer in a free-form field is written as a float.
    let w = payload_to_json(&completed(json!({"n": 1})));
    assert_eq!(w, json!({"output": {"n": 1.0}}));
    assert!(w["output"]["n"].is_f64(), "1 is written as 1.0");

    // Read: `1` comes back as an f64 in the domain value.
    let r = payload_from_json(EventType::ExecutionCompleted, json!({"output": {"n": 1}})).unwrap();
    let EventPayload::ExecutionCompleted(c) = &r else {
        panic!("wrong payload")
    };
    assert_eq!(c.output, json!({"n": 1.0}));
    assert!(c.output["n"].is_f64());

    // The ceiling on write is unchanged; on read (D21) an integer outside +-(2^53 - 1) is rewritten
    // as an f64 instead of being refused. Expected values are hand-written literals.
    let read_n = |v: Value| {
        let r = payload_from_json(
            EventType::ExecutionCompleted,
            json!({ "output": { "n": v } }),
        )
        .unwrap_or_else(|e| panic!("read failed: {e}"));
        let EventPayload::ExecutionCompleted(c) = r else {
            panic!("wrong payload")
        };
        c.output["n"].clone()
    };
    for (stored, want) in [
        (json!(9_007_199_254_740_991_u64), 9_007_199_254_740_991.0),
        (json!(9_007_199_254_740_992_u64), 9_007_199_254_740_992.0),
        (json!(9_007_199_254_740_993_u64), 9_007_199_254_740_992.0),
        (json!(u64::MAX), 18_446_744_073_709_551_616.0),
        (json!(-9_007_199_254_740_991_i64), -9_007_199_254_740_991.0),
        (json!(-9_007_199_254_740_992_i64), -9_007_199_254_740_992.0),
        (json!(i64::MIN), -9_223_372_036_854_775_808.0),
    ] {
        let n = read_n(stored.clone());
        assert!(n.is_f64(), "{stored} is read as a float, got {n}");
        assert_eq!(n.as_f64(), Some(want), "{stored}");
    }
    // Nested inside an array and an object the same rule holds.
    let r = payload_from_json(
        EventType::ExecutionCompleted,
        json!({"output": [[9_007_199_254_740_992_u64], {"k": -9_007_199_254_740_992_i64}]}),
    )
    .unwrap();
    let EventPayload::ExecutionCompleted(c) = r else {
        panic!("wrong payload")
    };
    assert_eq!(
        c.output,
        json!([[9_007_199_254_740_992.0], {"k": -9_007_199_254_740_992.0}])
    );
}

#[test]
fn a20_writing_an_integer_above_2_pow_53_does_not_fail() {
    // Domain -> JSON cannot fail: the number is cast to f64 (known ceiling, C4). It must not panic.
    let p = EventPayload::ExecutionCompleted(ExecutionCompletedPayload {
        output: json!({"n": 9_007_199_254_740_993_u64}),
        usage: None,
    });
    let w = payload_to_json(&p);
    assert_eq!(w["output"]["n"].as_f64(), Some(9_007_199_254_740_992.0));
}

#[test]
fn a20_timestamp_is_written_with_plus_00_00_and_read_with_any_offset() {
    let p = sample(EventType::TaskDispatched, StreamKind::Run);
    let w = payload_to_json(&p);
    assert_eq!(w["leaseExpiresAt"], "2025-12-06T05:46:40+00:00");
    for form in [
        "2025-12-06T05:46:40+00:00",
        "2025-12-06T05:46:40Z",
        "2025-12-06T12:46:40+07:00",
    ] {
        let mut v = w.clone();
        v["leaseExpiresAt"] = json!(form);
        assert_eq!(
            payload_from_json(EventType::TaskDispatched, v).unwrap(),
            p,
            "{form}"
        );
    }
    let mut v = w;
    v["leaseExpiresAt"] = json!("yesterday");
    assert!(payload_from_json(EventType::TaskDispatched, v).is_err());
}

#[test]
fn a20_reading_is_strict() {
    let id = |n| u(n).to_string();
    let accepted = json!({"commandId": id(50)});
    assert!(
        payload_from_json(EventType::TaskAccepted, accepted.clone()).is_ok(),
        "control"
    );

    // An unknown field, and a field of another message.
    assert_eq!(
        payload_from_json(
            EventType::TaskAccepted,
            json!({"commandId": id(50), "extra": 1})
        ),
        Err(ConvertError::Json)
    );
    assert!(payload_from_json(EventType::TaskCreated, accepted.clone()).is_err());
    // A wrong type.
    assert_eq!(
        payload_from_json(EventType::TaskAccepted, json!({"commandId": 5})),
        Err(ConvertError::Json)
    );
    assert!(payload_from_json(EventType::TaskAccepted, json!([])).is_err());
    assert!(payload_from_json(EventType::TaskAccepted, Value::Null).is_err());
    assert!(payload_from_json(EventType::TaskAccepted, json!("x")).is_err());
    // An id must be the canonical spelling.
    for bad in [id(50).to_uppercase(), "not-a-uuid".into(), String::new()] {
        assert!(
            matches!(
                payload_from_json(EventType::TaskAccepted, json!({"commandId": bad})),
                Err(ConvertError::Invalid(_))
            ),
            "{bad:?}"
        );
    }
    // An unknown word of a closed vocabulary.
    assert!(matches!(
        payload_from_json(
            EventType::TaskRejected,
            json!({"commandId": id(50), "reason": "nope"})
        ),
        Err(ConvertError::Unknown(_))
    ));
    // The port is a u16 in the domain: 65535 is accepted, 65536 refused, not truncated.
    let denied = |port: u64| {
        payload_from_json(
            EventType::ExecutionProgress,
            json!({"kind": "policy.denied", "host": "h.example.com", "port": port}),
        )
    };
    assert!(denied(65_535).is_ok());
    assert!(denied(65_536).is_err());
    assert!(denied(4_294_967_295).is_err());
    assert!(
        payload_from_json(
            EventType::ExecutionProgress,
            json!({"kind": "turn", "port": -1})
        )
        .is_err()
    );
}

#[test]
fn a20_node_heartbeat_is_never_stored() {
    assert_eq!(
        payload_from_json(EventType::NodeHeartbeat, json!({})),
        Err(ConvertError::Event(EventError::HeartbeatNotStored))
    );
    let h = EventPayload::NodeHeartbeat(heartbeats().remove(0));
    // The transport message has a JSON form (not stored); it is an object, never a panic.
    assert!(payload_to_json(&h).is_object());
}

// =============================================================================================
// A-21: closed vocabularies and stream-dependent values
// =============================================================================================

const BAD_WORDS: [&str; 4] = ["", "unknown", "UPPER", "a b"];

#[test]
fn a21_every_valid_task_rejected_reason_converts_and_an_unknown_one_is_refused() {
    let words: BTreeSet<&str> = TaskRejectedReason::ALL.iter().map(|r| r.as_str()).collect();
    assert_eq!(
        words,
        BTreeSet::from([
            "capacity",
            "deadline_exceeded",
            "snapshot_invalid",
            "isolation_unavailable",
            "adapter_unavailable",
            "consent_missing",
            "policy_unsatisfiable"
        ])
    );
    for w in &words {
        let ok = broken(
            StreamKind::Daemon,
            sample(EventType::TaskRejected, StreamKind::Daemon),
            |e| setp!(e, TaskRejected, m => m.reason = (*w).into()),
        );
        assert!(ok.is_ok(), "{w}: {ok:?}");
    }
    let mut bad = BAD_WORDS.to_vec();
    bad.extend([
        "Capacity",
        "capacity ",
        "policy-unsatisfiable",
        "deadline exceeded",
    ]);
    for w in bad {
        let r = broken(
            StreamKind::Daemon,
            sample(EventType::TaskRejected, StreamKind::Daemon),
            |e| setp!(e, TaskRejected, m => m.reason = w.into()),
        );
        assert!(matches!(r, Err(ConvertError::Unknown(_))), "{w:?}: {r:?}");
    }
}

#[test]
fn a21_an_unknown_progress_kind_is_refused() {
    let mut bad = BAD_WORDS.to_vec();
    bad.extend(["Turn", "policy_denied", "policy.denied ", "tool"]);
    for w in bad {
        let r = broken(
            StreamKind::Worker,
            sample(EventType::ExecutionProgress, StreamKind::Worker),
            |e| setp!(e, ExecutionProgress, m => m.kind = w.into()),
        );
        assert!(matches!(r, Err(ConvertError::Unknown(_))), "{w:?}: {r:?}");
    }
}

#[test]
fn a21_policy_denied_progress_is_allowed_on_the_daemon_stream_only() {
    // Daemon: accepted (control inside `broken`, then a no-op change).
    assert!(
        broken(
            StreamKind::Daemon,
            sample(EventType::ExecutionProgress, StreamKind::Daemon),
            |_| {}
        )
        .is_ok()
    );
    // Worker: refused with the exact rule.
    let r = broken(
        StreamKind::Worker,
        sample(EventType::ExecutionProgress, StreamKind::Worker),
        |e| {
            setp!(e, ExecutionProgress, m => {
                m.kind = "policy.denied".into();
                m.host = Some("evil.example.com".into());
                m.port = Some(443);
            })
        },
    );
    assert_eq!(
        event_err(r),
        EventError::ProgressKindNotAllowed {
            kind: ProgressKind::PolicyDenied,
            stream: StreamKind::Worker
        }
    );
    // The reverse: turn and usage belong to the worker stream (06 section 4).
    for kind in ["turn", "usage"] {
        let r = broken(
            StreamKind::Daemon,
            sample(EventType::ExecutionProgress, StreamKind::Daemon),
            |e| setp!(e, ExecutionProgress, m => m.kind = kind.into()),
        );
        assert_eq!(
            event_err(r),
            EventError::ProgressKindNotAllowed {
                kind: if kind == "turn" {
                    ProgressKind::Turn
                } else {
                    ProgressKind::Usage
                },
                stream: StreamKind::Daemon
            }
        );
    }
}

#[test]
fn a21_unconfirmed_cancel_is_allowed_on_the_run_stream_only() {
    // Run: confirmed = false is the cancel_grace timer (control inside `broken`).
    assert!(
        broken(
            StreamKind::Run,
            sample(EventType::ExecutionCancelled, StreamKind::Run),
            |_| {}
        )
        .is_ok()
    );
    for kind in [StreamKind::Worker, StreamKind::Daemon] {
        let r = broken(
            kind,
            sample(EventType::ExecutionCancelled, kind),
            |e| setp!(e, ExecutionCancelled, m => m.confirmed = false),
        );
        assert_eq!(
            event_err(r),
            EventError::UnconfirmedCancelOffRunStream { stream: kind },
            "{kind}"
        );
    }
}

#[test]
fn a21_every_closed_vocabulary_refuses_an_unknown_word() {
    type Setter = Box<dyn Fn(&mut pb::PlatformEvent, &str)>;
    use StreamKind::{Daemon, Node, Run, Worker};
    let sorted = |t: EventType, k: StreamKind| sample(t, k);
    let cases: Vec<(&str, StreamKind, EventPayload, Setter)> = vec![
        (
            "NODE_REGISTERED.kind",
            Node,
            sorted(EventType::NodeRegistered, Node),
            Box::new(|e, w| setp!(e, NodeRegistered, m => m.kind = w.into())),
        ),
        (
            "NODE_UNAVAILABLE.reason",
            Node,
            sorted(EventType::NodeUnavailable, Node),
            Box::new(|e, w| setp!(e, NodeUnavailable, m => m.reason = w.into())),
        ),
        (
            "EXECUTION_STARTED.credentialMode",
            Worker,
            sorted(EventType::ExecutionStarted, Worker),
            Box::new(|e, w| setp!(e, ExecutionStarted, m => m.credential_mode = w.into())),
        ),
        (
            "EXECUTION_WAITING.reason",
            Worker,
            sorted(EventType::ExecutionWaiting, Worker),
            Box::new(|e, w| setp!(e, ExecutionWaiting, m => m.reason = w.into())),
        ),
        (
            "AGENT_TOOL_CALL.policyDecision",
            Worker,
            sorted(EventType::AgentToolCall, Worker),
            Box::new(|e, w| setp!(e, AgentToolCall, m => m.policy_decision = w.into())),
        ),
        (
            "AGENT_TOOL_CALL.outcome",
            Worker,
            sorted(EventType::AgentToolCall, Worker),
            Box::new(|e, w| setp!(e, AgentToolCall, m => m.outcome = w.into())),
        ),
        (
            "AGENT_COMPLETED.status",
            Worker,
            sorted(EventType::AgentCompleted, Worker),
            Box::new(|e, w| setp!(e, AgentCompleted, m => m.status = w.into())),
        ),
        (
            "AGENT_COMPLETED.usage.attribution",
            Worker,
            sorted(EventType::AgentCompleted, Worker),
            Box::new(
                |e, w| setp!(e, AgentCompleted, m => m.usage.as_mut().unwrap().attribution = w.into()),
            ),
        ),
        (
            "EXECUTION_COMPLETED.usage.attribution",
            Worker,
            sorted(EventType::ExecutionCompleted, Worker),
            Box::new(
                |e, w| setp!(e, ExecutionCompleted, m => m.usage.as_mut().unwrap().attribution = w.into()),
            ),
        ),
        (
            "WORKER_EXITED.resourceUsage.attribution",
            Daemon,
            sorted(EventType::WorkerExited, Daemon),
            Box::new(
                |e, w| setp!(e, WorkerExited, m => m.resource_usage.as_mut().unwrap().attribution = w.into()),
            ),
        ),
        (
            "APPROVAL_REQUIRED.kind",
            Worker,
            sorted(EventType::ApprovalRequired, Worker),
            Box::new(|e, w| setp!(e, ApprovalRequired, m => m.kind = w.into())),
        ),
        (
            "APPROVAL_REJECTED.reason",
            Run,
            sorted(EventType::ApprovalRejected, Run),
            Box::new(|e, w| setp!(e, ApprovalRejected, m => m.reason = w.into())),
        ),
        (
            "WORKFLOW_RUN_STATE_CHANGED.to",
            Run,
            sorted(EventType::WorkflowRunStateChanged, Run),
            Box::new(|e, w| setp!(e, WorkflowRunStateChanged, m => m.to = w.into())),
        ),
        (
            "WORKFLOW_RUN_STATE_CHANGED.from",
            Run,
            sorted(EventType::WorkflowRunStateChanged, Run),
            Box::new(|e, w| setp!(e, WorkflowRunStateChanged, m => m.from = Some(w.into()))),
        ),
        (
            "WORKFLOW_RUN_STATE_CHANGED.subState",
            Run,
            sorted(EventType::WorkflowRunStateChanged, Run),
            Box::new(|e, w| setp!(e, WorkflowRunStateChanged, m => m.sub_state = Some(w.into()))),
        ),
        (
            "WORKFLOW_RUN_STATE_CHANGED.actor.type",
            Run,
            sorted(EventType::WorkflowRunStateChanged, Run),
            Box::new(
                |e, w| setp!(e, WorkflowRunStateChanged, m => m.actor.as_mut().unwrap().r#type = w.into()),
            ),
        ),
        (
            "WORKFLOW_TASK_STATE_CHANGED.to",
            Run,
            sorted(EventType::WorkflowTaskStateChanged, Run),
            Box::new(|e, w| setp!(e, WorkflowTaskStateChanged, m => m.to = w.into())),
        ),
        (
            "WORKFLOW_TASK_STATE_CHANGED.from",
            Run,
            sorted(EventType::WorkflowTaskStateChanged, Run),
            Box::new(|e, w| setp!(e, WorkflowTaskStateChanged, m => m.from = Some(w.into()))),
        ),
        (
            "WORKFLOW_TASK_STATE_CHANGED.actor.type",
            Run,
            sorted(EventType::WorkflowTaskStateChanged, Run),
            Box::new(
                |e, w| setp!(e, WorkflowTaskStateChanged, m => m.actor.as_mut().unwrap().r#type = w.into()),
            ),
        ),
        (
            "EXECUTION_LEASE_EXPIRED.decision",
            Run,
            sorted(EventType::ExecutionLeaseExpired, Run),
            Box::new(|e, w| setp!(e, ExecutionLeaseExpired, m => m.decision = w.into())),
        ),
        (
            "WORKER_STARTED.isolation",
            Daemon,
            sorted(EventType::WorkerStarted, Daemon),
            Box::new(|e, w| setp!(e, WorkerStarted, m => m.isolation = w.into())),
        ),
        (
            "EVENTS_DISCARDED.reason",
            Daemon,
            sorted(EventType::EventsDiscarded, Daemon),
            Box::new(|e, w| setp!(e, EventsDiscarded, m => m.reason = w.into())),
        ),
    ];
    for (name, kind, payload, set) in cases {
        for w in BAD_WORDS {
            let r = broken(kind, payload.clone(), |e| set(e, w));
            assert!(
                matches!(r, Err(ConvertError::Unknown(_))),
                "{name} = {w:?}: {r:?}"
            );
        }
    }
}

#[test]
fn a21_an_unknown_enum_number_or_unspecified_is_refused() {
    for n in [0, 29, 99, -1, i32::MAX] {
        let r = broken(
            StreamKind::Node,
            sample(EventType::NodeAvailable, StreamKind::Node),
            |e| e.event_type = n,
        );
        match (n, r) {
            (0, Err(ConvertError::Unspecified(_))) => {}
            (_, Err(ConvertError::Unknown(_))) if n != 0 => {}
            (n, r) => panic!("event type {n}: {r:?}"),
        }
    }
}

// =============================================================================================
// A-22: the four commands
// =============================================================================================

const SNAPSHOT: &str = include_str!("../../wb-domain/tests/fixtures/policy_snapshot.json");
/// `agentExecutionId` of the fixture: the envelope of every command targets it.
const SNAP_EXEC: &str = "7f3c2a10-5b1e-4c8d-9a47-2e6d0b9f1c22";
/// `id` of the fixture (D30: `input.policySnapshotId` and `authorization.policySnapshotId` name it).
const SNAP_ID: &str = "7f3c2a10-5b1e-4c8d-9a47-2e6d0b9f1c11";
/// `credential.mode` of the fixture (D30: `input.credentialMode` equals it).
const SNAP_MODE: &str = "api-key";

fn snapshot() -> PolicySnapshot {
    PolicySnapshot::from_json(SNAPSHOT.as_bytes())
        .expect("the wb-domain fixture parses")
        .sealed()
}

fn cmd_exec() -> AgentExecutionId {
    SNAP_EXEC.parse().unwrap()
}

fn cts(s: &str) -> Timestamp {
    Timestamp::parse(s).unwrap()
}

/// `AgentExecutionInput` in the D8 normal form: lowerCamelCase, 64-bit integers as strings, no field
/// at its default, free-form numbers as floats.
fn input_json() -> Value {
    json!({
        "executionId": SNAP_EXEC,
        "taskId": u(30).to_string(),
        "agentDefinitionId": u(31).to_string(),
        "prompt": "run the tests",
        "context": {"files": ["a.rs"], "depth": 2.5, "flag": true, "none": null},
        "tools": [{"name": "fs.read", "limit": 3.0}],
        "permissions": [{"scope": "read"}],
        "timeoutMs": "60000",
        "attempt": "1",
        "fence": "3",
        "policySnapshotId": SNAP_ID,
        "credentialMode": SNAP_MODE,
        "agentDefinition": {
            "version": 1,
            "frameworkId": "claude-code",
            "model": "model-1",
            "maxTurns": 20,
            "outputSchema": {"type": "object", "maxItems": 3.0},
            "subagents": [{"name": "r", "description": "d", "prompt": "p", "tools": ["fs.read"]}],
            "frameworkOptions": {"k": 1.5},
        },
    })
}

fn cmd_envelope(i: usize) -> CommandEnvelope {
    let (actor, on_behalf_of, policy_snapshot_id, reason, causation_id) = match i {
        0 => (
            command::Actor::System("orchestrator".into()),
            Some(user()),
            Some(ExecutionPolicySnapshotId::from_uuid(
                SNAP_ID.parse().unwrap(),
            )),
            Some("submitted".to_string()),
            Some(u(41)),
        ),
        _ => (command::Actor::User(user()), None, None, None, None),
    };
    CommandEnvelope {
        command_id: CommandId::from_uuid(u(70 + i as u128)),
        idempotency_key: format!("cmd:{SNAP_EXEC}:3:{i}"),
        node_id: node(),
        execution_id: cmd_exec(),
        fence: 3,
        issued_at: cts("2026-12-15T08:30:00.123456Z"),
        deadline: cts("2026-12-15T08:31:00.000000Z"),
        authorization: Authorization {
            actor,
            on_behalf_of,
            policy_snapshot_id,
            reason,
        },
        correlation_id: u(RUN),
        causation_id,
    }
}

/// Organization, workspace and project of the sample dispatch: three values, so a swap shows.
const SCOPE: [u128; 3] = [90, 91, 92];

fn dispatch(input: Value, workspace: WorkspaceDescriptor) -> CommandPayload {
    let s = snapshot();
    CommandPayload::DispatchTask(Box::new(DispatchTaskPayload {
        organization_id: OrganizationId::from_uuid(u(SCOPE[0])),
        workspace_id: WorkspaceId::from_uuid(u(SCOPE[1])),
        project_id: ProjectId::from_uuid(u(SCOPE[2])),
        input,
        policy_hash: s.hash.clone(),
        policy_snapshot: s,
        secret_refs: vec![SecretRefId::from_uuid(u(80)), SecretRefId::from_uuid(u(81))],
        workspace,
        lease_ms: 60_000,
        // 0 is the proto default: must survive the round trip as 0.
        grace_ms: 0,
        kill_grace_ms: 2_000,
        credential_injection: CredentialInjection::Relay,
    }))
}

fn local_workspace() -> WorkspaceDescriptor {
    WorkspaceDescriptor {
        repo_path: Some("/work/repo".into()),
        repo_url: None,
        revision: Some("main".into()),
    }
}

fn payloads() -> Vec<CommandPayload> {
    vec![
        dispatch(input_json(), local_workspace()),
        CommandPayload::CancelExecution(CancelExecutionPayload {
            grace_ms: 5_000,
            kill_grace_ms: 0,
            reason: CancelReason::Timeout,
        }),
        CommandPayload::StopWorker(StopWorkerPayload {
            worker_id: worker(),
            reason: StopWorkerReason::CancelUnconfirmed,
        }),
        CommandPayload::ResolveApproval(ResolveApprovalPayload {
            approval_id: ApprovalId::from_uuid(u(62)),
            approval_request_id: u(60),
            command_sha256: SHA.into(),
            decision: ApprovalDecision::Rejected,
            reason: Some("not now".into()),
        }),
    ]
}

fn command(i: usize) -> Command {
    Command::new(cmd_envelope(i), payloads().remove(i)).expect("a valid command")
}

const NAMES: [&str; 4] = [
    "DISPATCH_TASK",
    "CANCEL_EXECUTION",
    "STOP_WORKER",
    "RESOLVE_APPROVAL",
];

/// Wire form of command `i`, broken by `f`, then back to the domain. First proves the unbroken wire
/// converts to the original.
fn broken_command(i: usize, f: impl FnOnce(&mut pb::Command)) -> Result<Command, ConvertError> {
    let c = command(i);
    let mut w = command_to_proto(&c).expect("a valid command converts");
    assert_eq!(
        command_from_proto(w.clone()).as_ref(),
        Ok(&c),
        "control: the unmutated {} converts",
        NAMES[i]
    );
    f(&mut w);
    command_from_proto(w)
}

/// Sets `fence` on the envelope and on every copy of it.
fn set_fence(c: &mut pb::Command, n: u64) {
    c.fence = Some(n);
    match c.payload.as_mut().unwrap() {
        pb::command::Payload::DispatchTask(p) => p.input.as_mut().unwrap().fence = n,
        pb::command::Payload::CancelExecution(p) => p.fence = n,
        pb::command::Payload::StopWorker(p) => p.fence = n,
        pb::command::Payload::ResolveApproval(p) => p.fence = n,
    }
}

#[test]
fn a22_the_four_commands_round_trip_through_proto_binary() {
    for (i, name) in NAMES.iter().enumerate() {
        let c = command(i);
        assert_eq!(
            c.command_type().as_str(),
            *name,
            "sample {i} is the command it claims"
        );
        let wire = command_to_proto(&c).unwrap();
        // The envelope carries nodeId, executionId and fence (D7).
        assert_eq!(wire.node_id, u(NODE).to_string(), "{}", name);
        assert_eq!(wire.execution_id.as_deref(), Some(SNAP_EXEC), "{}", name);
        assert_eq!(wire.fence, Some(3), "{}", name);
        let decoded = pb::Command::decode(wire.encode_to_vec().as_slice()).unwrap();
        assert_eq!(decoded, wire, "{}", name);
        let back = command_from_proto(decoded).unwrap();
        assert_eq!(back, c, "{}", name);
        assert_eq!(back.command_type(), c.command_type());
    }
}

#[test]
fn a22_dispatch_variants_round_trip() {
    // Shared node: https URL, no revision; a user actor with every optional absent.
    let ws = WorkspaceDescriptor {
        repo_path: None,
        repo_url: Some("https://git.example.com/r.git".into()),
        revision: None,
    };
    let c = Command::new(cmd_envelope(1), dispatch(input_json(), ws)).unwrap();
    let back = command_from_proto(command_to_proto(&c).unwrap()).unwrap();
    assert_eq!(back, c);

    // ResolveApproval without a reason.
    let mut p = payloads().remove(3);
    if let CommandPayload::ResolveApproval(r) = &mut p {
        r.reason = None;
        r.decision = ApprovalDecision::Granted;
    }
    let c = Command::new(cmd_envelope(3), p).unwrap();
    assert_eq!(
        command_from_proto(command_to_proto(&c).unwrap()).unwrap(),
        c
    );
    // Every vocabulary value of the other three payloads.
    for reason in CancelReason::ALL {
        let c = Command::new(
            cmd_envelope(1),
            CommandPayload::CancelExecution(CancelExecutionPayload {
                grace_ms: 1,
                kill_grace_ms: 1,
                reason: *reason,
            }),
        )
        .unwrap();
        assert_eq!(
            command_from_proto(command_to_proto(&c).unwrap()).unwrap(),
            c
        );
    }
    for reason in StopWorkerReason::ALL {
        let c = Command::new(
            cmd_envelope(2),
            CommandPayload::StopWorker(StopWorkerPayload {
                worker_id: worker(),
                reason: *reason,
            }),
        )
        .unwrap();
        assert_eq!(
            command_from_proto(command_to_proto(&c).unwrap()).unwrap(),
            c
        );
    }
}

#[test]
fn a22_dispatch_input_is_the_pbjson_normal_form() {
    let c = command(0);
    let CommandPayload::DispatchTask(p) = command_from_proto(command_to_proto(&c).unwrap())
        .unwrap()
        .payload()
        .clone()
    else {
        panic!("not a dispatch")
    };
    assert_eq!(p.input, input_json(), "the normal form is a fixed point");
    assert_eq!(p.input["timeoutMs"], "60000", "64-bit integers are strings");
    assert_eq!(p.input["attempt"], "1");
    assert_eq!(p.input["fence"], "3");
    assert_eq!(
        p.input["agentDefinition"]["version"], 1,
        "32-bit is a number"
    );
    assert!(
        p.input.get("workspacePath").is_none(),
        "defaults are omitted"
    );

    // A free-form integer is written back as a float (D8).
    let mut input = input_json();
    input["context"] = json!({"n": 1});
    let c = Command::new(cmd_envelope(0), dispatch(input, local_workspace())).unwrap();
    let back = command_from_proto(command_to_proto(&c).unwrap()).unwrap();
    let CommandPayload::DispatchTask(p) = back.payload() else {
        panic!("not a dispatch")
    };
    assert_eq!(p.input["context"], json!({"n": 1.0}));
    assert!(p.input["context"]["n"].is_f64());
}

#[test]
fn a22_a_payload_copy_that_differs_from_the_envelope_is_refused() {
    // The copy of executionId and fence in each payload (and inside the DISPATCH_TASK input) must
    // equal the envelope. A different canonical UUID, so the refusal is "mismatch", not "invalid".
    let other = u(OTHER).to_string();
    for (i, name) in NAMES.iter().enumerate() {
        let r = broken_command(i, |c| match c.payload.as_mut().unwrap() {
            pb::command::Payload::DispatchTask(p) => {
                p.input.as_mut().unwrap().execution_id = other.clone()
            }
            pb::command::Payload::CancelExecution(p) => p.execution_id = other.clone(),
            pb::command::Payload::StopWorker(p) => p.execution_id = other.clone(),
            pb::command::Payload::ResolveApproval(p) => p.execution_id = other.clone(),
        });
        assert!(
            matches!(r, Err(ConvertError::Mismatch(_))),
            "{} executionId copy: {r:?}",
            name
        );
        let r = broken_command(i, |c| match c.payload.as_mut().unwrap() {
            pb::command::Payload::DispatchTask(p) => p.input.as_mut().unwrap().fence = 4,
            pb::command::Payload::CancelExecution(p) => p.fence = 4,
            pb::command::Payload::StopWorker(p) => p.fence = 4,
            pb::command::Payload::ResolveApproval(p) => p.fence = 4,
        });
        assert!(
            matches!(r, Err(ConvertError::Mismatch(_))),
            "{} fence copy: {r:?}",
            name
        );
        // The envelope is the one that moved.
        let r = broken_command(i, |c| c.execution_id = Some(other.clone()));
        assert!(
            matches!(r, Err(ConvertError::Mismatch(_))),
            "{} envelope executionId: {r:?}",
            name
        );
        let r = broken_command(i, |c| c.fence = Some(4));
        assert!(
            matches!(r, Err(ConvertError::Mismatch(_))),
            "{} envelope fence: {r:?}",
            name
        );
    }
}

#[test]
fn a22_a_missing_envelope_fence_or_execution_id_is_refused() {
    for (i, name) in NAMES.iter().enumerate() {
        // D7: required on all four commands.
        let r = broken_command(i, |c| c.fence = None);
        assert!(
            matches!(r, Err(ConvertError::Missing(_))),
            "{} fence: {r:?}",
            name
        );
        let r = broken_command(i, |c| c.execution_id = None);
        assert!(
            matches!(r, Err(ConvertError::Missing(_))),
            "{} executionId: {r:?}",
            name
        );
    }
}

#[test]
fn a22_fence_range_is_1_to_i64_max() {
    for (i, name) in NAMES.iter().enumerate() {
        for bad in [0, i64::MAX as u64 + 1, u64::MAX] {
            let r = broken_command(i, |c| set_fence(c, bad));
            assert!(
                matches!(
                    r,
                    Err(ConvertError::Command(CommandError::Invalid("fence")))
                ),
                "{} fence {bad}: {r:?}",
                name
            );
        }
        for good in [1, i64::MAX as u64] {
            let r = broken_command(i, |c| set_fence(c, good));
            assert!(r.is_ok(), "{} fence {good}: {r:?}", name);
        }
    }
}

#[test]
fn a22_envelope_rules_of_d7() {
    let key_err = |k: String| {
        broken_command(1, |c| c.idempotency_key = k)
            == Err(ConvertError::Command(CommandError::Invalid(
                "idempotencyKey",
            )))
    };
    assert!(key_err(String::new()));
    assert!(key_err("a".repeat(256)));
    assert!(key_err("has space".into()));
    assert!(key_err("caf\u{e9}".into()));
    assert!(key_err("tab\there".into()));
    assert!(broken_command(1, |c| c.idempotency_key = "a".repeat(255)).is_ok());
    assert!(broken_command(1, |c| c.idempotency_key = "k".into()).is_ok());

    // deadline must be later than issuedAt.
    let same = pbjson_types::Timestamp {
        seconds: 1_800_000_000,
        nanos: 0,
    };
    let r = broken_command(1, |c| {
        c.issued_at = Some(same);
        c.deadline = Some(same);
    });
    assert_eq!(
        r,
        Err(ConvertError::Command(CommandError::Invalid("deadline")))
    );
    let r = broken_command(1, |c| {
        c.issued_at = Some(pbjson_types::Timestamp {
            seconds: 1_800_000_001,
            nanos: 0,
        });
        c.deadline = Some(same);
    });
    assert_eq!(
        r,
        Err(ConvertError::Command(CommandError::Invalid("deadline")))
    );
    let r = broken_command(1, |c| {
        c.issued_at = Some(same);
        c.deadline = Some(pbjson_types::Timestamp {
            seconds: 1_800_000_000,
            nanos: 1_000, // one microsecond later
        });
    });
    assert!(r.is_ok(), "{r:?}");
}

#[test]
fn a22_command_type_and_payload_must_agree() {
    // UPLOAD_ARTIFACT has no payload in P0: constructing it is an error.
    let r = broken_command(1, |c| {
        c.command_type = pb::CommandType::UploadArtifact as i32
    });
    assert_eq!(
        r,
        Err(ConvertError::Command(CommandError::NotConstructible(
            CommandType::UploadArtifact
        )))
    );
    let r = broken_command(1, |c| c.command_type = 0);
    assert!(matches!(r, Err(ConvertError::Unspecified(_))), "{r:?}");
    for n in [6, 99, -1] {
        let r = broken_command(1, |c| c.command_type = n);
        assert!(matches!(r, Err(ConvertError::Unknown(_))), "{n}: {r:?}");
    }
    let r = broken_command(1, |c| c.command_type = pb::CommandType::StopWorker as i32);
    assert!(matches!(r, Err(ConvertError::Mismatch(_))), "{r:?}");
    let r = broken_command(1, |c| c.payload = None);
    assert!(matches!(r, Err(ConvertError::Missing(_))), "{r:?}");
}

#[test]
fn a22_closed_vocabularies_of_commands() {
    // CANCEL_EXECUTION.reason is user or timeout only: node_shutdown exists only in IpcCancel (D7).
    for w in ["", "node_shutdown", "User", "cancel"] {
        let r = broken_command(1, |c| {
            if let Some(pb::command::Payload::CancelExecution(p)) = c.payload.as_mut() {
                p.reason = w.into()
            }
        });
        assert!(
            matches!(r, Err(ConvertError::Unknown(_))),
            "cancel {w:?}: {r:?}"
        );
    }
    for w in ["", "killed", "Fenced"] {
        let r = broken_command(2, |c| {
            if let Some(pb::command::Payload::StopWorker(p)) = c.payload.as_mut() {
                p.reason = w.into()
            }
        });
        assert!(
            matches!(r, Err(ConvertError::Unknown(_))),
            "stop {w:?}: {r:?}"
        );
    }
    for w in ["", "approved", "Granted"] {
        let r = broken_command(3, |c| {
            if let Some(pb::command::Payload::ResolveApproval(p)) = c.payload.as_mut() {
                p.decision = w.into()
            }
        });
        assert!(
            matches!(r, Err(ConvertError::Unknown(_))),
            "decision {w:?}: {r:?}"
        );
    }
    for w in ["", "pipe", "ENV"] {
        let r = broken_command(0, |c| {
            if let Some(pb::command::Payload::DispatchTask(p)) = c.payload.as_mut() {
                p.credential_injection = w.into()
            }
        });
        assert!(
            matches!(r, Err(ConvertError::Unknown(_))),
            "injection {w:?}: {r:?}"
        );
    }
    let r = broken_command(1, |c| {
        c.authorization
            .as_mut()
            .unwrap()
            .actor
            .as_mut()
            .unwrap()
            .r#type = "robot".into()
    });
    assert!(matches!(r, Err(ConvertError::Unknown(_))), "{r:?}");
}

#[test]
fn a22_ids_inside_commands_are_canonical_uuids() {
    let up = u(USER).to_string().to_uppercase();
    let r = broken_command(1, |c| c.command_id = u(70).to_string().to_uppercase());
    assert!(matches!(r, Err(ConvertError::Invalid(_))), "{r:?}");
    let r = broken_command(1, |c| c.node_id = "x".into());
    assert!(matches!(r, Err(ConvertError::Invalid(_))), "{r:?}");
    let r = broken_command(1, |c| c.correlation_id = u(RUN).to_string().to_uppercase());
    assert!(matches!(r, Err(ConvertError::Invalid(_))), "{r:?}");
    let r = broken_command(1, |c| c.causation_id = Some("x".into()));
    assert!(matches!(r, Err(ConvertError::Invalid(_))), "{r:?}");
    let r = broken_command(1, |c| {
        c.authorization.as_mut().unwrap().on_behalf_of = Some(up.clone())
    });
    assert!(matches!(r, Err(ConvertError::Invalid(_))), "{r:?}");
    let r = broken_command(2, |c| {
        if let Some(pb::command::Payload::StopWorker(p)) = c.payload.as_mut() {
            p.worker_id = u(WORKER).to_string().to_uppercase()
        }
    });
    assert!(matches!(r, Err(ConvertError::Invalid(_))), "{r:?}");
    // Missing required messages.
    let r = broken_command(1, |c| c.authorization = None);
    assert!(matches!(r, Err(ConvertError::Missing(_))), "{r:?}");
    let r = broken_command(1, |c| c.issued_at = None);
    assert!(matches!(r, Err(ConvertError::Missing(_))), "{r:?}");
    let r = broken_command(0, |c| {
        if let Some(pb::command::Payload::DispatchTask(p)) = c.payload.as_mut() {
            p.input = None
        }
    });
    assert!(matches!(r, Err(ConvertError::Missing(_))), "{r:?}");
    let r = broken_command(0, |c| {
        if let Some(pb::command::Payload::DispatchTask(p)) = c.payload.as_mut() {
            p.workspace = None
        }
    });
    assert!(matches!(r, Err(ConvertError::Missing(_))), "{r:?}");
}

// ---- WB-010: the scope of a dispatch and the new fields of IpcStart --------------------------

/// The three scope ids of a `DISPATCH_TASK`, by the name a refusal gives.
fn scope_of(c: &mut pb::Command) -> [(&'static str, &mut String); 3] {
    let Some(pb::command::Payload::DispatchTask(p)) = &mut c.payload else {
        panic!("not a dispatch")
    };
    [
        ("organizationId", &mut p.organization_id),
        ("workspaceId", &mut p.workspace_id),
        ("projectId", &mut p.project_id),
    ]
}

#[test]
fn wb010_the_three_scope_ids_of_a_dispatch_survive_both_directions() {
    let mut wire = command_to_proto(&command(0)).unwrap();
    let sent = scope_of(&mut wire).map(|(_, v)| v.clone());
    assert_eq!(sent, SCOPE.map(|n| u(n).to_string()));
    let read = pb::Command::decode(wire.encode_to_vec().as_slice()).unwrap();
    let back = command_from_proto(read).unwrap();
    let CommandPayload::DispatchTask(p) = back.payload() else {
        panic!("not a dispatch")
    };
    let domain = [
        p.organization_id.as_uuid(),
        p.workspace_id.as_uuid(),
        p.project_id.as_uuid(),
    ];
    assert_eq!(domain, SCOPE.map(u));
}

#[test]
fn wb010_an_empty_or_malformed_scope_id_is_refused_by_its_name() {
    let good = "abcdef00-0000-4000-8000-000000000001";
    let malformed = [
        "x".to_string(),
        " ".to_string(),
        good.to_uppercase(),
        good.replace('-', ""),
        format!("{{{good}}}"),
        format!("urn:uuid:{good}"),
        format!("{good} "),
        good[..35].to_string(),
    ];
    for i in 0..3 {
        let with = |text: &str| {
            let mut name = "";
            let result = broken_command(0, |c| {
                let (field, value) = scope_of(c).into_iter().nth(i).unwrap();
                name = field;
                *value = text.to_string();
            });
            (result, name)
        };
        // Control: the canonical spelling is taken, so each refusal below is about the text.
        assert!(with(good).0.is_ok());
        let (result, name) = with("");
        assert_eq!(result, Err(ConvertError::Missing(name)));
        for bad in &malformed {
            let (result, name) = with(bad);
            assert_eq!(result, Err(ConvertError::Invalid(name)), "{bad:?}");
        }
    }
}

/// A sender from before the three fields writes nothing for them: the dispatch is refused, never
/// taken with an empty scope.
#[test]
fn wb010_a_dispatch_without_the_scope_ids_is_refused() {
    let mut wire = command_to_proto(&command(0)).unwrap();
    let full = wire.encode_to_vec().len();
    for (_, value) in scope_of(&mut wire) {
        value.clear();
    }
    let old = wire.encode_to_vec();
    // Tag, length and 36 characters for each of the three: they are not on the wire at all.
    assert!(full - old.len() >= 3 * 38, "{full} and {}", old.len());
    let read = pb::Command::decode(old.as_slice()).unwrap();
    assert_eq!(
        command_from_proto(read),
        Err(ConvertError::Missing("organizationId"))
    );
}

/// The field numbers, written by hand: `IpcStart` has no converter, so the wire is the contract.
#[test]
fn wb010_the_new_fields_have_their_numbers_on_the_wire_in_both_directions() {
    use prost::encoding::{string, uint64};
    let text = |s: &str| s.to_string();

    let mut bytes = Vec::new();
    for (number, value) in [(10, "org"), (11, "ws"), (12, "project")] {
        string::encode(number, &text(value), &mut bytes);
    }
    let dispatch = pb::DispatchTaskPayload {
        organization_id: text("org"),
        workspace_id: text("ws"),
        project_id: text("project"),
        ..Default::default()
    };
    assert_eq!(dispatch.encode_to_vec(), bytes);
    assert_eq!(
        pb::DispatchTaskPayload::decode(bytes.as_slice()).unwrap(),
        dispatch
    );

    let mut bytes = Vec::new();
    for (number, value) in [(11, "org"), (12, "ws"), (13, "project")] {
        string::encode(number, &text(value), &mut bytes);
    }
    uint64::encode(14, &5_000, &mut bytes);
    uint64::encode(15, &u64::MAX, &mut bytes);
    string::encode(16, &text("192.0.2.1:9"), &mut bytes);
    let start = pb::IpcStart {
        organization_id: text("org"),
        workspace_id: text("ws"),
        project_id: text("project"),
        grace_ms: 5_000,
        kill_grace_ms: u64::MAX,
        sandbox_check_address: text("192.0.2.1:9"),
        ..Default::default()
    };
    assert_eq!(start.encode_to_vec(), bytes);
    assert_eq!(pb::IpcStart::decode(bytes.as_slice()).unwrap(), start);
}

#[test]
fn a22_dispatch_snapshot_rules() {
    // A hash that is not the hash of the snapshot.
    let r = broken_command(0, |c| {
        if let Some(pb::command::Payload::DispatchTask(p)) = c.payload.as_mut() {
            p.policy_snapshot_hash = format!("sha256:{}", "0".repeat(64))
        }
    });
    assert_eq!(
        r,
        Err(ConvertError::Command(CommandError::PolicyHashMismatch))
    );
    // A snapshot that belongs to another execution (sealed, so its own hash is right).
    let mut other = snapshot();
    other.agent_execution_id = AgentExecutionId::from_uuid(u(OTHER));
    let other = other.sealed();
    let r = broken_command(0, |c| {
        if let Some(pb::command::Payload::DispatchTask(p)) = c.payload.as_mut() {
            p.policy_snapshot = other.to_json();
            p.policy_snapshot_hash = other.hash.clone();
        }
    });
    assert_eq!(
        r,
        Err(ConvertError::Command(
            CommandError::SnapshotExecutionMismatch
        ))
    );
    // Bytes that are not a snapshot.
    for bytes in [&b""[..], b"not json", b"{}", b"[]", b"\xff\xfe"] {
        let r = broken_command(0, |c| {
            if let Some(pb::command::Payload::DispatchTask(p)) = c.payload.as_mut() {
                p.policy_snapshot = bytes.to_vec()
            }
        });
        assert!(
            matches!(r, Err(ConvertError::Command(_))),
            "{bytes:?}: {r:?}"
        );
    }
    // leaseMs is greater than 0.
    let r = broken_command(0, |c| {
        if let Some(pb::command::Payload::DispatchTask(p)) = c.payload.as_mut() {
            p.lease_ms = 0
        }
    });
    assert_eq!(
        r,
        Err(ConvertError::Command(CommandError::Invalid("leaseMs")))
    );
    // A workspace with both or neither of repoPath and repoUrl, or a non-https URL.
    for ws in [
        pb::WorkspaceDescriptor::default(),
        pb::WorkspaceDescriptor {
            repo_path: Some("/work/repo".into()),
            repo_url: Some("https://git.example.com/r.git".into()),
            revision: None,
        },
        pb::WorkspaceDescriptor {
            repo_path: None,
            repo_url: Some("http://git.example.com/r.git".into()),
            revision: None,
        },
        pb::WorkspaceDescriptor {
            repo_path: Some("relative/path".into()),
            repo_url: None,
            revision: None,
        },
    ] {
        let r = broken_command(0, |c| {
            if let Some(pb::command::Payload::DispatchTask(p)) = c.payload.as_mut() {
                p.workspace = Some(ws.clone())
            }
        });
        assert_eq!(
            r,
            Err(ConvertError::Command(CommandError::Invalid("workspace"))),
            "{ws:?}"
        );
    }
}

#[test]
fn a22_command_to_proto_refuses_an_input_that_is_not_an_agent_execution_input() {
    let build = |input: Value| Command::new(cmd_envelope(0), dispatch(input, local_workspace()));
    let with = |k: &str, v: Value| {
        let mut i = input_json();
        i[k] = v;
        i
    };
    assert!(
        command_to_proto(&build(input_json()).unwrap()).is_ok(),
        "control"
    );

    for (name, input) in [
        ("unknown field", with("bogus", json!(1))),
        ("wrong type", with("prompt", json!(5))),
        ("context is not an object", with("context", json!("text"))),
        (
            "executionId of another execution",
            with("executionId", json!(u(OTHER).to_string())),
        ),
        ("fence copy differs", with("fence", json!("4"))),
        (
            "executionId not canonical",
            with("executionId", json!(SNAP_EXEC.to_uppercase())),
        ),
    ] {
        let c = build(input).unwrap_or_else(|e| panic!("{name}: Command::new refused: {e}"));
        assert!(command_to_proto(&c).is_err(), "{name}");
    }
    // (The integer ceiling of a free-form value is a separate test below.)
    // A non-object input never becomes a Command.
    for bad in [json!(null), json!("x"), json!([1]), json!(5)] {
        assert!(matches!(build(bad), Err(CommandError::Invalid("input"))));
    }
}

#[test]
fn a22_d44_command_input_integers_outside_2_pow_53_are_floated_not_refused() {
    // D44 (WB-001-tasks 10.5): `command_to_proto` applies the D21 rewrite to the stored DISPATCH_TASK
    // input, so a free-form integer outside +-(2^53-1) comes back as a float instead of an error.
    // Expected values are written by hand. 2^53+1 is not representable, so it rounds to 2^53.
    let mut input = input_json();
    input["context"] = json!({
        "atCeiling": 9_007_199_254_740_992_u64,
        "aboveCeiling": 9_007_199_254_740_993_u64,
        "negative": -9_007_199_254_740_992_i64,
        "largeU64": 18_446_744_073_709_551_615_u64,
        "nested": [{"n": 1_765_000_000_000_000_000_u64}],
        "edgeInside": 9_007_199_254_740_991_u64,
        "small": 7,
        "depth": 2.5,
    });
    let c = Command::new(cmd_envelope(0), dispatch(input, local_workspace())).unwrap();
    let out = command_to_proto(&c).expect("D44: an integer at or above 2^53 is not refused");

    assert_eq!(out.fence, Some(3), "envelope fence is untouched");
    let Some(pb::command::Payload::DispatchTask(d)) = out.payload else {
        panic!("not a dispatch");
    };
    let typed = d.input.expect("input");
    assert_eq!(typed.fence, 3, "the typed fence copy is not floated");
    let ctx = serde_json::to_value(typed.context.expect("context")).unwrap();
    assert_eq!(
        ctx,
        json!({
            "atCeiling": 9_007_199_254_740_992.0,
            "aboveCeiling": 9_007_199_254_740_992.0,
            "negative": -9_007_199_254_740_992.0,
            "largeU64": 18_446_744_073_709_551_616.0,
            "nested": [{"n": 1.765e18}],
            "edgeInside": 9_007_199_254_740_991.0,
            "small": 7.0,
            "depth": 2.5,
        })
    );
}

// =============================================================================================
// A-23: envelopes that break the stream table of 06 section 2.1, and the D2 rules
// =============================================================================================

fn sid(n: u128) -> Option<String> {
    Some(u(n).to_string())
}

#[test]
fn a23_one_broken_envelope_per_stream_kind() {
    use StreamKind::{Daemon, Node, Run, Worker};
    // node: a node event carrying workspaceId.
    let r = broken(Node, sample(EventType::NodeAvailable, Node), |e| {
        e.workspace_id = sid(WS)
    });
    assert_eq!(event_err(r), EventError::UnexpectedField("workspaceId"));
    // run: a run event carrying workerId.
    let r = broken(Run, sample(EventType::TaskDispatched, Run), |e| {
        e.worker_id = sid(WORKER)
    });
    assert_eq!(event_err(r), EventError::UnexpectedField("workerId"));
    // daemon: an event about an execution without nodeId.
    let r = broken(Daemon, sample(EventType::TaskAccepted, Daemon), |e| {
        e.node_id = None
    });
    assert_eq!(event_err(r), EventError::MissingField("nodeId"));
    // worker: an event without workerId.
    let r = broken(Worker, sample(EventType::ExecutionStarted, Worker), |e| {
        e.worker_id = None
    });
    assert_eq!(event_err(r), EventError::MissingField("workerId"));
}

#[test]
fn a23_presence_table_field_by_field() {
    use StreamKind::{Daemon, Node, Run, Worker};
    type Case = (
        &'static str,
        StreamKind,
        EventType,
        fn(&mut pb::PlatformEvent),
        EventError,
    );
    let cases: Vec<Case> = vec![
        // node: only organization and node; everything else forbidden.
        (
            "node+project",
            Node,
            EventType::NodeAvailable,
            |e| e.project_id = sid(PROJECT),
            EventError::UnexpectedField("projectId"),
        ),
        (
            "node+run",
            Node,
            EventType::NodeAvailable,
            |e| e.workflow_run_id = sid(RUN),
            EventError::UnexpectedField("workflowRunId"),
        ),
        (
            "node+task",
            Node,
            EventType::NodeAvailable,
            |e| e.task_id = sid(TASK),
            EventError::UnexpectedField("taskId"),
        ),
        (
            "node+execution",
            Node,
            EventType::NodeAvailable,
            |e| e.execution_id = sid(EXEC),
            EventError::UnexpectedField("executionId"),
        ),
        (
            "node+worker",
            Node,
            EventType::NodeAvailable,
            |e| e.worker_id = sid(WORKER),
            EventError::UnexpectedField("workerId"),
        ),
        (
            "node+fence",
            Node,
            EventType::NodeAvailable,
            |e| e.fence = Some(1),
            EventError::UnexpectedField("fence"),
        ),
        (
            "node-node",
            Node,
            EventType::NodeAvailable,
            |e| e.node_id = None,
            EventError::MissingField("nodeId"),
        ),
        // run: workspace, project, run required; worker forbidden; fence follows the type.
        (
            "run-workspace",
            Run,
            EventType::TaskDispatched,
            |e| e.workspace_id = None,
            EventError::MissingField("workspaceId"),
        ),
        (
            "run-project",
            Run,
            EventType::TaskDispatched,
            |e| e.project_id = None,
            EventError::MissingField("projectId"),
        ),
        (
            "run-run",
            Run,
            EventType::TaskDispatched,
            |e| e.workflow_run_id = None,
            EventError::MissingField("workflowRunId"),
        ),
        (
            "run-fence (TASK_DISPATCHED)",
            Run,
            EventType::TaskDispatched,
            |e| e.fence = None,
            EventError::MissingField("fence"),
        ),
        (
            "run+fence (WORKFLOW_RUN_STATE_CHANGED)",
            Run,
            EventType::WorkflowRunStateChanged,
            |e| e.fence = Some(1),
            EventError::UnexpectedField("fence"),
        ),
        (
            "run+fence (TASK_CREATED)",
            Run,
            EventType::TaskCreated,
            |e| e.fence = Some(1),
            EventError::UnexpectedField("fence"),
        ),
        // daemon: an event about an execution has the full tenancy and a fence.
        (
            "daemon-workspace",
            Daemon,
            EventType::WorkerStarted,
            |e| e.workspace_id = None,
            EventError::MissingField("workspaceId"),
        ),
        (
            "daemon-project",
            Daemon,
            EventType::WorkerStarted,
            |e| e.project_id = None,
            EventError::MissingField("projectId"),
        ),
        (
            "daemon-run",
            Daemon,
            EventType::WorkerStarted,
            |e| e.workflow_run_id = None,
            EventError::MissingField("workflowRunId"),
        ),
        (
            "daemon-task",
            Daemon,
            EventType::WorkerStarted,
            |e| e.task_id = None,
            EventError::MissingField("taskId"),
        ),
        (
            "daemon-execution",
            Daemon,
            EventType::WorkerStarted,
            |e| e.execution_id = None,
            EventError::MissingField("executionId"),
        ),
        (
            "daemon-fence",
            Daemon,
            EventType::WorkerStarted,
            |e| e.fence = None,
            EventError::MissingField("fence"),
        ),
        // worker: everything required.
        (
            "worker-workspace",
            Worker,
            EventType::ExecutionStarted,
            |e| e.workspace_id = None,
            EventError::MissingField("workspaceId"),
        ),
        (
            "worker-task",
            Worker,
            EventType::ExecutionStarted,
            |e| e.task_id = None,
            EventError::MissingField("taskId"),
        ),
        (
            "worker-execution",
            Worker,
            EventType::ExecutionStarted,
            |e| e.execution_id = None,
            EventError::MissingField("executionId"),
        ),
        (
            "worker-node",
            Worker,
            EventType::ExecutionStarted,
            |e| e.node_id = None,
            EventError::MissingField("nodeId"),
        ),
        (
            "worker-fence",
            Worker,
            EventType::ExecutionStarted,
            |e| e.fence = None,
            EventError::MissingField("fence"),
        ),
    ];
    for (name, kind, t, f, want) in cases {
        let r = broken(kind, sample(t, kind), f);
        assert_eq!(event_err(r), want, "{name}");
    }
    // Controls for the optional cells: daemon worker "có nếu có worker"; run task, execution, node
    // "khi liên quan". `broken` has already proved them valid (TASK_ACCEPTED has no worker,
    // TASK_CREATED no execution), so only the opposite direction is checked here.
    assert!(
        broken(Daemon, sample(EventType::TaskAccepted, Daemon), |e| e
            .worker_id =
            sid(WORKER))
        .is_ok()
    );
    assert!(
        broken(Run, sample(EventType::TaskCreated, Run), |e| e.node_id =
            sid(NODE))
        .is_ok()
    );
}

#[test]
fn a23_an_event_type_not_allowed_on_the_stream_is_refused() {
    use StreamKind::{Daemon, Node, Run, Worker};
    // 06 section 4, column Stream. Each pair: a valid sample converted as if it arrived on `on`.
    for (t, from, on) in [
        (EventType::TaskCreated, Run, Worker),
        (EventType::TaskDispatched, Run, Daemon),
        (EventType::ExecutionStarted, Worker, Daemon),
        (EventType::WorkerStarted, Daemon, Worker),
        (EventType::NodeAvailable, Node, Run),
        (EventType::TaskAccepted, Daemon, Worker),
        (EventType::ApprovalGranted, Run, Worker),
    ] {
        let w = wire_of(from, sample(t, from));
        assert_eq!(
            event_err(event_from_proto(w, on)),
            EventError::TypeNotAllowedOnStream {
                event_type: t,
                kind: on
            },
            "{t} on {on}"
        );
    }
}

#[test]
fn a23_sequence_and_schema_version_start_at_1() {
    use StreamKind::Node;
    let p = || sample(EventType::NodeAvailable, Node);
    assert_eq!(
        event_err(broken(Node, p(), |e| e.sequence = 0)),
        EventError::BelowOne("sequence")
    );
    assert_eq!(
        event_err(broken(Node, p(), |e| e.schema_version = 0)),
        EventError::BelowOne("schemaVersion")
    );
    assert!(broken(Node, p(), |e| e.sequence = 1).is_ok());
    assert!(broken(Node, p(), |e| e.schema_version = 1).is_ok());
    // D25: sequence is a Postgres bigint, so i64::MAX is the largest accepted value.
    assert!(broken(Node, p(), |e| e.sequence = i64::MAX as u64).is_ok());
    assert!(broken(Node, p(), |e| e.schema_version = u32::MAX).is_ok());
}

#[test]
fn a23_correlation_id_is_the_run_id_or_on_the_node_stream_the_node_id() {
    use StreamKind::{Daemon, Node, Run, Worker};
    let cases = [
        (Worker, EventType::ExecutionStarted),
        (Daemon, EventType::TaskAccepted),
        (Run, EventType::TaskDispatched),
        (Node, EventType::NodeAvailable),
    ];
    for (kind, t) in cases {
        let r = broken(kind, sample(t, kind), |e| {
            e.correlation_id = u(OTHER).to_string()
        });
        assert_eq!(
            event_err(r),
            EventError::CorrelationIdMismatch,
            "{kind}: other id"
        );
    }
    // The wrong one of the two: the node id off the node stream, the run id on it.
    let r = broken(Worker, sample(EventType::ExecutionStarted, Worker), |e| {
        e.correlation_id = u(NODE).to_string()
    });
    assert_eq!(event_err(r), EventError::CorrelationIdMismatch);
    let r = broken(Node, sample(EventType::NodeAvailable, Node), |e| {
        e.correlation_id = u(RUN).to_string()
    });
    assert_eq!(event_err(r), EventError::CorrelationIdMismatch);
}

#[test]
fn a23_source_type_must_belong_to_the_stream() {
    use StreamKind::{Daemon, Node, Run, Worker};
    let source = |ty: &str| pb::EventSource {
        r#type: ty.into(),
        id: "x".into(),
    };
    let cases: Vec<(StreamKind, EventType, &str, SourceType)> = vec![
        (
            Worker,
            EventType::ExecutionStarted,
            "platform",
            SourceType::Platform,
        ),
        (
            Worker,
            EventType::ExecutionStarted,
            "daemon",
            SourceType::Daemon,
        ),
        (
            Daemon,
            EventType::TaskAccepted,
            "worker",
            SourceType::Worker,
        ),
        (Daemon, EventType::TaskAccepted, "agent", SourceType::Agent),
        (
            Daemon,
            EventType::TaskAccepted,
            "platform",
            SourceType::Platform,
        ),
        (Run, EventType::TaskDispatched, "daemon", SourceType::Daemon),
        (Run, EventType::TaskDispatched, "worker", SourceType::Worker),
        (Run, EventType::TaskDispatched, "agent", SourceType::Agent),
        (Node, EventType::NodeAvailable, "daemon", SourceType::Daemon),
        (Node, EventType::NodeAvailable, "worker", SourceType::Worker),
    ];
    for (kind, t, ty, want) in cases {
        let r = broken(kind, sample(t, kind), |e| e.source = Some(source(ty)));
        assert_eq!(
            event_err(r),
            EventError::SourceNotAllowedOnStream {
                source: want,
                stream: kind
            },
            "{ty} on {kind}"
        );
    }
    // The worker stream accepts both of its words.
    for ty in ["worker", "agent"] {
        assert!(
            broken(Worker, sample(EventType::ExecutionStarted, Worker), |e| e
                .source =
                Some(source(ty)))
            .is_ok()
        );
    }
    // A word outside the four is an unknown word, not a stream error.
    for ty in ["robot", "", "Worker"] {
        let r = broken(Worker, sample(EventType::ExecutionStarted, Worker), |e| {
            e.source = Some(source(ty))
        });
        assert!(matches!(r, Err(ConvertError::Unknown(_))), "{ty:?}: {r:?}");
    }
}

#[test]
fn a23_a_fenced_run_event_needs_an_execution_id() {
    use StreamKind::Run;
    // Drop executionId only; the fence stays.
    for t in [
        EventType::TaskDispatched,
        EventType::ApprovalGranted,
        EventType::ApprovalRejected,
        EventType::ExecutionLeaseExpired,
    ] {
        let r = broken(Run, sample(t, Run), |e| e.execution_id = None);
        assert_eq!(
            event_err(r),
            EventError::FencedRunEventWithoutExecution,
            "{t}"
        );
    }
    let r = broken(Run, sample(EventType::ExecutionCancelled, Run), |e| {
        e.execution_id = None
    });
    assert_eq!(event_err(r), EventError::FencedRunEventWithoutExecution);
    // WORKFLOW_TASK_STATE_CHANGED: the fence follows the execution (06 section 4, "khi có execution").
    let with_exec = all_samples()
        .into_iter()
        .find_map(|(k, p)| match &p {
            EventPayload::WorkflowTaskStateChanged(x) if k == Run && x.execution_id.is_some() => {
                Some(p)
            }
            _ => None,
        })
        .unwrap();
    assert!(broken(Run, with_exec.clone(), |_| {}).is_ok());
    let r = broken(Run, with_exec, |e| e.fence = None);
    assert_eq!(event_err(r), EventError::MissingField("fence"));
    let no_exec = sample(EventType::WorkflowTaskStateChanged, Run);
    let r = broken(Run, no_exec, |e| e.fence = Some(3));
    assert_eq!(event_err(r), EventError::UnexpectedField("fence"));
}

#[test]
fn a23_evidence_path_prefix_marks_the_daemon_stream() {
    use StreamKind::{Daemon, Worker};
    let worker_ev = || sample(EventType::EvidenceCreated, Worker);
    let daemon_ev = || sample(EventType::EvidenceCreated, Daemon);
    // A worker-stream event under _daemon/.
    let r = broken(
        Worker,
        worker_ev(),
        |e| setp!(e, EvidenceCreated, m => m.logical_path = "_daemon/x.log".into()),
    );
    assert_eq!(
        event_err(r),
        EventError::EvidencePathPrefixMismatch { stream: Worker }
    );
    // A daemon-stream event outside it.
    let r = broken(
        Daemon,
        daemon_ev(),
        |e| setp!(e, EvidenceCreated, m => m.logical_path = "reports/x.json".into()),
    );
    assert_eq!(
        event_err(r),
        EventError::EvidencePathPrefixMismatch { stream: Daemon }
    );
    // Boundaries of the prefix (D20: the first segment is compared with `_daemon`, so `_daemonic`
    // and a `_daemon` below another directory are plain paths). The bare path "_daemon" is refused
    // on the worker stream (first-segment rule, tested above); on the daemon stream 06 section 4
    // ("prefix `_daemon/`") and D20 (first segment) differ, so that side is not asserted.
    for p in ["_daemonic/x", "x/_daemon/y"] {
        let r = broken(
            Daemon,
            daemon_ev(),
            |e| setp!(e, EvidenceCreated, m => m.logical_path = p.into()),
        );
        assert_eq!(
            event_err(r),
            EventError::EvidencePathPrefixMismatch { stream: Daemon },
            "{p:?}"
        );
        let r = broken(
            Worker,
            worker_ev(),
            |e| setp!(e, EvidenceCreated, m => m.logical_path = p.into()),
        );
        assert!(
            r.is_ok(),
            "{p:?} is a plain path on the worker stream: {r:?}"
        );
    }
    // An empty path is not a path (D20: 1 to 1024 bytes) on either stream.
    for kind in [Daemon, Worker] {
        let r = broken(
            kind,
            sample(EventType::EvidenceCreated, kind),
            |e| setp!(e, EvidenceCreated, m => m.logical_path = String::new()),
        );
        assert!(matches!(r, Err(ConvertError::Event(_))), "{kind}: {r:?}");
    }
    // A daemon artifact carries the workerId of the worker it belongs to.
    let r = broken(Daemon, daemon_ev(), |e| e.worker_id = None);
    assert_eq!(event_err(r), EventError::MissingField("workerId"));
}

#[test]
fn a23_daemon_only_payload_fields_are_refused_on_other_streams() {
    use StreamKind::{Run, Worker};
    let failed = || sample(EventType::ExecutionFailed, Worker);
    type Set = fn(&mut pb::ExecutionFailedPayload);
    let cases: Vec<(&str, Set)> = vec![
        ("workerSpawned", |m| m.worker_spawned = Some(false)),
        ("finalWorkerSeq", |m| m.final_worker_seq = Some(0)),
        ("exitCode", |m| m.exit_code = Some(0)),
        ("signal", |m| m.signal = Some("SIGKILL".into())),
        ("reason", |m| m.reason = Some("rejected".into())),
    ];
    for (field, set) in cases {
        let r = broken(Worker, failed(), |e| setp!(e, ExecutionFailed, m => set(m)));
        assert_eq!(
            event_err(r),
            EventError::DaemonOnlyField {
                field,
                stream: Worker
            },
            "EXECUTION_FAILED.{field}"
        );
    }
    // Another reason word is fine on the worker stream.
    for reason in ["exit", "stall", "x", "a1_b2"] {
        let r = broken(
            Worker,
            failed(),
            |e| setp!(e, ExecutionFailed, m => m.reason = Some(reason.into())),
        );
        assert!(r.is_ok(), "{reason}: {r:?}");
    }
    // EXECUTION_CANCELLED.finalWorkerSeq: daemon only.
    let r = broken(
        Worker,
        sample(EventType::ExecutionCancelled, Worker),
        |e| setp!(e, ExecutionCancelled, m => m.final_worker_seq = Some(1)),
    );
    assert_eq!(
        event_err(r),
        EventError::DaemonOnlyField {
            field: "finalWorkerSeq",
            stream: Worker
        }
    );
    let r = broken(
        Run,
        sample(EventType::ExecutionCancelled, Run),
        |e| setp!(e, ExecutionCancelled, m => m.final_worker_seq = Some(0)),
    );
    assert_eq!(
        event_err(r),
        EventError::DaemonOnlyField {
            field: "finalWorkerSeq",
            stream: Run
        }
    );
}

#[test]
fn a23_error_code_and_failure_reason_formats() {
    use StreamKind::Worker;
    let failed = || sample(EventType::ExecutionFailed, Worker);
    for code in ["", "Bad", "limit.", ".x", "a..b", "a b", "1a", "a-b", "a.B"] {
        let r = broken(
            Worker,
            failed(),
            |e| setp!(e, ExecutionFailed, m => m.error.as_mut().unwrap().code = code.into()),
        );
        assert_eq!(event_err(r), EventError::InvalidErrorCode, "code {code:?}");
    }
    for code in ["a", "limit.output", "a_b.c_d", "x1.2y", "a.0"] {
        let r = broken(
            Worker,
            failed(),
            |e| setp!(e, ExecutionFailed, m => m.error.as_mut().unwrap().code = code.into()),
        );
        assert!(r.is_ok(), "code {code:?}: {r:?}");
    }
    for reason in ["", "Exit", "1abc", "a-b", "has.dot", "a b"] {
        let r = broken(
            Worker,
            failed(),
            |e| setp!(e, ExecutionFailed, m => m.reason = Some(reason.into())),
        );
        assert_eq!(
            event_err(r),
            EventError::InvalidFailureReason,
            "reason {reason:?}"
        );
    }
    // A missing `error` message is not a failure with an empty code.
    let r = broken(
        Worker,
        failed(),
        |e| setp!(e, ExecutionFailed, m => m.error = None),
    );
    assert!(r.is_err());
}

#[test]
fn a23_payload_must_match_the_event_type() {
    use StreamKind::Node;
    let r = broken(Node, sample(EventType::NodeAvailable, Node), |e| {
        e.event_type = wire_number(EventType::NodeUnavailable)
    });
    assert_eq!(
        event_err(r),
        EventError::PayloadTypeMismatch {
            envelope: EventType::NodeUnavailable,
            payload: EventType::NodeAvailable
        }
    );
    let r = broken(Node, sample(EventType::NodeAvailable, Node), |e| {
        e.payload = None
    });
    assert!(matches!(r, Err(ConvertError::Missing(_))), "{r:?}");
}

#[test]
fn a23_malformed_envelope_fields_are_refused_not_panicked_on() {
    use StreamKind::Run;
    let p = || sample(EventType::TaskDispatched, Run);
    // Missing messages.
    for (name, f) in [
        (
            "source",
            (|e: &mut pb::PlatformEvent| e.source = None) as fn(&mut pb::PlatformEvent),
        ),
        ("occurredAt", |e| e.occurred_at = None),
    ] {
        let r = broken(Run, p(), f);
        assert!(matches!(r, Err(ConvertError::Missing(_))), "{name}: {r:?}");
    }
    // Timestamps: nanos out of range, seconds out of the supported range.
    let bad_times = [
        (0, -1),
        (0, 1_000_000_000),
        (0, i32::MIN),
        (0, i32::MAX),
        (i64::MAX, 0),
        (i64::MIN, 0),
        (253_402_300_800_i64 * 1_000, 0),
    ];
    for (seconds, nanos) in bad_times {
        let r = broken(Run, p(), |e| {
            e.occurred_at = Some(pbjson_types::Timestamp { seconds, nanos })
        });
        assert!(
            matches!(r, Err(ConvertError::Invalid(_))),
            "{seconds}/{nanos}: {r:?}"
        );
        // D26: recordedAt is never read, so even a malformed value is not an error.
        let r = broken(Run, p(), |e| {
            e.recorded_at = Some(pbjson_types::Timestamp { seconds, nanos })
        });
        let e = r.unwrap_or_else(|e| panic!("recorded {seconds}/{nanos}: {e}"));
        assert_eq!(e.envelope().recorded_at, None, "recorded {seconds}/{nanos}");
    }
    // Ids: one spelling only (lowercase, hyphenated).
    type Case = (&'static str, fn(&mut pb::PlatformEvent));
    let cases: Vec<Case> = vec![
        ("eventId upper", |e| {
            e.event_id = u(100).to_string().to_uppercase()
        }),
        ("eventId empty", |e| e.event_id = String::new()),
        ("eventId text", |e| e.event_id = "not-a-uuid".into()),
        ("eventId simple", |e| {
            e.event_id = u(100).simple().to_string()
        }),
        ("eventId braced", |e| e.event_id = format!("{{{}}}", u(100))),
        ("organizationId", |e| e.organization_id = "x".into()),
        ("streamId", |e| e.stream_id = String::new()),
        ("correlationId upper", |e| {
            e.correlation_id = u(RUN).to_string().to_uppercase()
        }),
        ("causationId", |e| e.causation_id = Some("x".into())),
        ("executionId upper", |e| {
            e.execution_id = Some(u(EXEC).to_string().to_uppercase())
        }),
        ("workspaceId", |e| e.workspace_id = Some(String::new())),
    ];
    for (name, f) in cases {
        let r = broken(Run, p(), f);
        assert!(matches!(r, Err(ConvertError::Invalid(_))), "{name}: {r:?}");
    }
}

#[test]
fn a23_nan_and_infinity_in_a_free_form_value_are_refused() {
    for n in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let r = broken(
            StreamKind::Worker,
            sample(EventType::ExecutionCompleted, StreamKind::Worker),
            |e| {
                setp!(e, ExecutionCompleted, m => m.output = Some(pbjson_types::Value {
                    kind: Some(pbjson_types::value::Kind::NumberValue(n)),
                }))
            },
        );
        assert!(matches!(r, Err(ConvertError::Invalid(_))), "{n}: {r:?}");
    }
}

// =============================================================================================
// Hostile input: never panic (WB-001-tasks section 7, "validation of node input")
// =============================================================================================

#[test]
fn hostile_wire_events_never_panic_and_an_accepted_one_is_stable() {
    let streams = [
        StreamKind::Worker,
        StreamKind::Daemon,
        StreamKind::Run,
        StreamKind::Node,
    ];
    for (i, (kind, payload)) in all_samples().into_iter().enumerate() {
        let bytes = event_to_proto(&event(kind, payload, i as u64 + 1)).encode_to_vec();
        for pos in 0..bytes.len() {
            for v in [0x00, 0xff, bytes[pos] ^ 0x01, bytes[pos].wrapping_add(0x40)] {
                let mut b = bytes.clone();
                b[pos] = v;
                let Ok(w) = pb::PlatformEvent::decode(b.as_slice()) else {
                    continue;
                };
                for k in streams {
                    if let Ok(ev) = event_from_proto(w.clone(), k) {
                        // Whatever was accepted converts back to an equal event.
                        assert_eq!(
                            event_from_proto(event_to_proto(&ev), k).as_ref(),
                            Ok(&ev),
                            "unstable after byte {pos} = {v:#x}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn hostile_wire_commands_never_panic_and_an_accepted_one_is_stable() {
    for (i, name) in NAMES.iter().enumerate() {
        let bytes = command_to_proto(&command(i)).unwrap().encode_to_vec();
        for pos in 0..bytes.len() {
            for v in [0x00, 0xff, bytes[pos] ^ 0x01] {
                let mut b = bytes.clone();
                b[pos] = v;
                let Ok(w) = pb::Command::decode(b.as_slice()) else {
                    continue;
                };
                if let Ok(c) = command_from_proto(w) {
                    let again = command_to_proto(&c)
                        .and_then(command_from_proto)
                        .unwrap_or_else(|e| panic!("{}: accepted but not stable: {e}", name));
                    assert_eq!(again, c, "{} byte {pos} = {v:#x}", name);
                }
            }
        }
    }
}

#[test]
fn hostile_stored_json_never_panics() {
    let values = [
        json!(null),
        json!(true),
        json!(1),
        json!(-1),
        json!("x"),
        json!([]),
        json!([[]]),
        json!({}),
        json!({"": ""}),
        json!({"commandId": null}),
        json!({"kind": 1e308}),
        json!({"kind": {"a": [1, 2, {"b": null}]}}),
        json!({"output": "1e999"}),
        json!({"port": 1.5}),
        json!({"attempt": "18446744073709551616"}),
        json!({"attempt": "-1"}),
        json!({"attempt": "1e3"}),
        json!({"attempt": 1.5}),
        json!({"leaseExpiresAt": 5}),
        json!({"leaseExpiresAt": "9999-99-99T99:99:99Z"}),
        json!({"leaseExpiresAt": "+275760-09-13T00:00:00Z"}),
    ];
    for t in EventType::ALL {
        for v in &values {
            let _ = payload_from_json(*t, v.clone());
        }
    }
    // Deep nesting in a free-form field.
    let mut deep = json!(1.0);
    for _ in 0..200 {
        deep = json!([deep]);
    }
    let _ = payload_from_json(EventType::ExecutionCompleted, json!({"output": deep}));
}

#[test]
fn refusals_never_echo_the_input() {
    // A canary in an unknown word, an unknown field and a bad id: it must not appear in any
    // refusal message (the input is untrusted; B-03 and B-07 never echo it).
    const CANARY: &str = "CANARY-5f1c9e";
    let mut messages: Vec<String> = Vec::new();
    let mut push = |r: Result<PlatformEvent, ConvertError>| match r {
        Err(e) => messages.push(format!("{e} | {e:?}")),
        Ok(_) => panic!("the canary input was accepted"),
    };
    push(broken(
        StreamKind::Daemon,
        sample(EventType::TaskRejected, StreamKind::Daemon),
        |e| setp!(e, TaskRejected, m => m.reason = CANARY.into()),
    ));
    push(broken(
        StreamKind::Worker,
        sample(EventType::ExecutionStarted, StreamKind::Worker),
        |e| {
            e.source = Some(pb::EventSource {
                r#type: CANARY.into(),
                id: "x".into(),
            })
        },
    ));
    push(broken(
        StreamKind::Worker,
        sample(EventType::ExecutionStarted, StreamKind::Worker),
        |e| e.event_id = CANARY.into(),
    ));
    push(broken(
        StreamKind::Worker,
        sample(EventType::ExecutionFailed, StreamKind::Worker),
        |e| setp!(e, ExecutionFailed, m => m.error.as_mut().unwrap().code = CANARY.into()),
    ));
    push(broken(
        StreamKind::Worker,
        sample(EventType::ExecutionFailed, StreamKind::Worker),
        |e| setp!(e, ExecutionFailed, m => m.reason = Some(CANARY.into())),
    ));
    if let Err(e) = payload_from_json(
        EventType::TaskAccepted,
        json!({"commandId": u(50).to_string(), CANARY: 1}),
    ) {
        messages.push(format!("{e} | {e:?}"));
    }
    if let Err(e) = payload_from_json(EventType::TaskAccepted, json!({"commandId": CANARY})) {
        messages.push(format!("{e} | {e:?}"));
    }
    let r = broken_command(1, |c| {
        if let Some(pb::command::Payload::CancelExecution(p)) = c.payload.as_mut() {
            p.reason = CANARY.into()
        }
    });
    messages.push(format!("{:?}", r.unwrap_err()));
    let r = broken_command(0, |c| {
        if let Some(pb::command::Payload::DispatchTask(p)) = c.payload.as_mut() {
            p.policy_snapshot = format!("{{\"{CANARY}\": 1}}").into_bytes()
        }
    });
    {
        let e = r.unwrap_err();
        messages.push(format!("{e} | {e:?}"));
    }
    let r = broken_command(1, |c| c.idempotency_key = format!("{CANARY} x"));
    {
        let e = r.unwrap_err();
        messages.push(format!("{e} | {e:?}"));
    }
    let mut input = input_json();
    input[CANARY] = json!(1);
    let c = Command::new(cmd_envelope(0), dispatch(input, local_workspace())).unwrap();
    let e = command_to_proto(&c).unwrap_err();
    messages.push(format!("{e} | {e:?}"));

    assert!(messages.len() >= 10);
    for m in &messages {
        assert!(!m.contains(CANARY), "a refusal echoes the input: {m}");
    }
}

// =============================================================================================
// Q-09 (wave W5c): the amended decisions D20, D21, D25, D26, D29, D30, D35 (WB-001-tasks section 10)
//
// Every literal below is written by hand from the decision text and docs/p0/06 section 2.1, 4, 7.2
// and 9. None is computed by the converter under test.
// =============================================================================================

/// A `WORKFLOW_TASK_STATE_CHANGED` that carries an execution (so it carries a fence, 06 section 4).
fn task_changed_with_execution() -> EventPayload {
    variant_samples()
        .into_iter()
        .find_map(|(k, p)| match &p {
            EventPayload::WorkflowTaskStateChanged(x)
                if k == StreamKind::Run && x.execution_id.is_some() =>
            {
                Some(p)
            }
            _ => None,
        })
        .expect("a sample with an execution")
}

fn evidence(
    kind: StreamKind,
    f: impl FnOnce(&mut pb::EvidenceCreatedPayload),
) -> Result<PlatformEvent, ConvertError> {
    broken(
        kind,
        sample(EventType::EvidenceCreated, kind),
        |e| setp!(e, EvidenceCreated, m => f(m)),
    )
}

fn is_event_err<T: std::fmt::Debug>(r: &Result<T, ConvertError>) -> bool {
    matches!(r, Err(ConvertError::Event(_)))
}

/// A path of `segments` segments of the given byte lengths, joined by `/`.
fn path_of(lens: &[usize]) -> String {
    lens.iter()
        .map(|n| "a".repeat(*n))
        .collect::<Vec<_>>()
        .join("/")
}

// ---- D20 (index 1): the logicalPath, sha256 and mediaType rules of EVIDENCE_CREATED ----------

#[test]
fn d20_the_bypass_paths_are_refused_on_the_worker_stream() {
    // The strings of the review finding (and of the F-02 task): each one slipped through the raw
    // `starts_with("_daemon/")` test or was never looked at.
    let refused: Vec<(&str, String)> = vec![
        ("dot then _daemon", "./_daemon/execution-log.jsonl".into()),
        (
            "dot-dot then _daemon",
            "x/../_daemon/execution-log.jsonl".into(),
        ),
        ("parent escape", "../../etc/passwd".into()),
        ("absolute", "/abs/path".into()),
        ("nul", "a\0b".into()),
        ("newline", "reports/a\nb".into()),
        ("plain _daemon prefix", "_daemon/execution-log.jsonl".into()),
        // D20: the first segment is compared with `_daemon`, so the bare name is in the namespace.
        ("bare _daemon (first segment)", "_daemon".into()),
        ("backslash", "a\\b".into()),
        ("empty segment", "a//b".into()),
        ("trailing slash", "a/".into()),
        ("single dot", ".".into()),
        ("single dot-dot", "..".into()),
        ("dot segment in the middle", "a/./b".into()),
        ("dot-dot segment in the middle", "a/../b".into()),
        ("empty", String::new()),
    ];
    for (name, path) in refused {
        let r = evidence(StreamKind::Worker, |m| m.logical_path = path.clone());
        assert!(is_event_err(&r), "{name} {path:?}: {r:?}");
    }
}

#[test]
fn d20_the_control_characters_are_exactly_the_c0_delete_and_c1_ranges() {
    // U+0000 to U+001F, U+007F, U+0080 to U+009F are refused; U+0020 and U+00A0 are not controls.
    for c in [
        '\u{0}', '\u{1}', '\t', '\r', '\u{1f}', '\u{7f}', '\u{80}', '\u{85}', '\u{9f}',
    ] {
        let path = format!("a{c}b");
        let r = evidence(StreamKind::Worker, |m| m.logical_path = path.clone());
        assert!(is_event_err(&r), "U+{:04X}: {r:?}", c as u32);
        // The same rule applies to the daemon stream.
        let path = format!("_daemon/a{c}b");
        let r = evidence(StreamKind::Daemon, |m| m.logical_path = path.clone());
        assert!(is_event_err(&r), "daemon U+{:04X}: {r:?}", c as u32);
    }
    for path in ["a b/c d.txt", "a\u{a0}b", "\u{e9}/\u{fc}.txt", "x\u{a0}"] {
        let r = evidence(StreamKind::Worker, |m| m.logical_path = path.into());
        assert!(r.is_ok(), "{path:?}: {r:?}");
    }
}

#[test]
fn d20_path_and_segment_length_boundaries_are_in_bytes() {
    // Whole path: 1024 bytes accepted, 1025 refused (segments of 255, 255, 255, 254, 1 and slashes).
    let p1024 = path_of(&[255, 255, 255, 254, 1]);
    let p1025 = path_of(&[255, 255, 255, 255, 1]);
    assert_eq!((p1024.len(), p1025.len()), (1024, 1025));
    assert!(evidence(StreamKind::Worker, |m| m.logical_path = p1024.clone()).is_ok());
    assert!(is_event_err(&evidence(StreamKind::Worker, |m| {
        m.logical_path = p1025.clone()
    })));
    // One segment: 255 bytes accepted, 256 refused.
    assert!(evidence(StreamKind::Worker, |m| m.logical_path = path_of(&[255])).is_ok());
    assert!(is_event_err(&evidence(StreamKind::Worker, |m| {
        m.logical_path = path_of(&[256])
    })));
    // Bytes, not characters: 127 two-byte characters and one ASCII is 255 bytes, 128 is 256.
    let two = |n: usize| "\u{e9}".repeat(n);
    assert!(
        evidence(StreamKind::Worker, |m| m.logical_path =
            format!("{}a", two(127)))
        .is_ok()
    );
    assert!(is_event_err(&evidence(StreamKind::Worker, |m| {
        m.logical_path = two(128)
    })));
    // Three-byte characters, one per segment: 255 segments are 1019 bytes (accepted), 300 are 1199.
    let seg3 = "\u{20ac}";
    let many = |n: usize| vec![seg3; n].join("/");
    assert_eq!(many(255).len(), 255 * 3 + 254);
    assert!(evidence(StreamKind::Worker, |m| m.logical_path = many(255)).is_ok());
    assert!(is_event_err(&evidence(StreamKind::Worker, |m| {
        m.logical_path = many(300)
    })));
    // Segments that are dots but not `.` or `..` are plain names.
    for ok in [
        "...",
        "a.b/c..d",
        ".hidden/.x",
        "_daemonic/x",
        "x/_daemon/y",
    ] {
        let r = evidence(StreamKind::Worker, |m| m.logical_path = ok.into());
        assert!(r.is_ok(), "{ok:?}: {r:?}");
    }
}

#[test]
fn d20_the_path_rules_apply_on_the_daemon_stream_too() {
    for bad in [
        "_daemon/../etc/passwd",
        "_daemon//x",
        "_daemon/a\\b",
        "_daemon/./x",
        "/_daemon/x",
    ] {
        let r = evidence(StreamKind::Daemon, |m| m.logical_path = bad.into());
        assert!(is_event_err(&r), "{bad:?}: {r:?}");
    }
    let too_long = format!("_daemon/{}", path_of(&[255, 255, 255, 250]));
    assert!(too_long.len() > 1024);
    assert!(is_event_err(&evidence(StreamKind::Daemon, |m| {
        m.logical_path = too_long.clone()
    })));
    // And a good daemon path (the control inside `broken`, here with another name).
    let r = evidence(StreamKind::Daemon, |m| {
        m.logical_path = "_daemon/execution-log.jsonl".into()
    });
    assert!(r.is_ok(), "{r:?}");
}

/// 64 lowercase hex characters that differ from `SHA`.
const SHA_B: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn bad_sha_values() -> Vec<(&'static str, String)> {
    vec![
        ("zz", "zz".into()),
        ("empty", String::new()),
        ("63 characters", SHA_B[..63].into()),
        ("65 characters", format!("{SHA_B}0")),
        ("uppercase", SHA.to_uppercase()),
        ("one uppercase letter", format!("A{}", &SHA[1..])),
        ("g in the last place", format!("{}g", &SHA[..63])),
        ("leading space", format!(" {}", &SHA[..63])),
        ("trailing newline", format!("{}\n", &SHA[..63])),
        ("sha256: prefix", format!("sha256:{SHA}")),
    ]
}

#[test]
fn d20_sha256_is_64_lowercase_hex() {
    for ok in [SHA, SHA_B, &"0".repeat(64), &"f".repeat(64)] {
        let r = evidence(StreamKind::Worker, |m| m.sha256 = ok.into());
        assert!(r.is_ok(), "{ok}: {r:?}");
    }
    for (name, bad) in bad_sha_values() {
        let r = evidence(StreamKind::Worker, |m| m.sha256 = bad.clone());
        assert!(is_event_err(&r), "EVIDENCE_CREATED.sha256 {name}: {r:?}");
        let r = evidence(StreamKind::Daemon, |m| m.sha256 = bad.clone());
        assert!(is_event_err(&r), "daemon sha256 {name}: {r:?}");
    }
}

#[test]
fn d20_approval_required_command_sha256_gets_the_same_rule() {
    let approval = |f: &dyn Fn(&mut pb::ApprovalRequiredPayload)| {
        broken(
            StreamKind::Worker,
            sample(EventType::ApprovalRequired, StreamKind::Worker),
            |e| setp!(e, ApprovalRequired, m => f(m)),
        )
    };
    for ok in [SHA, SHA_B] {
        assert!(approval(&|m| m.command_sha256 = ok.into()).is_ok(), "{ok}");
    }
    for (name, bad) in bad_sha_values() {
        let r = approval(&|m| m.command_sha256 = bad.clone());
        assert!(
            is_event_err(&r),
            "APPROVAL_REQUIRED.commandSha256 {name}: {r:?}"
        );
    }
}

#[test]
fn d20_media_type_is_1_to_255_bytes_without_a_control_character() {
    for ok in [
        "a".to_string(),
        "application/json".into(),
        "text/plain; charset=utf-8".into(),
        "a".repeat(255),
        format!("{}a", "\u{e9}".repeat(127)),
    ] {
        let r = evidence(StreamKind::Worker, |m| m.media_type = ok.clone());
        assert!(r.is_ok(), "{} bytes: {r:?}", ok.len());
    }
    for (name, bad) in [
        ("empty", String::new()),
        ("256 bytes", "a".repeat(256)),
        ("256 bytes of 2-byte characters", "\u{e9}".repeat(128)),
        ("CRLF", "application/json\r\nX-Injected: 1".into()),
        ("tab", "a\tb".into()),
        ("nul", "a\0b".into()),
        ("delete", "a\u{7f}b".into()),
        ("C1 control", "a\u{85}b".into()),
    ] {
        let r = evidence(StreamKind::Worker, |m| m.media_type = bad.clone());
        assert!(is_event_err(&r), "mediaType {name}: {r:?}");
    }
}

// ---- D25 (indices 8 and 16): counters that land in a Postgres column ---------------------------

#[test]
fn d25_every_node_supplied_counter_is_bounded_by_its_column() {
    use StreamKind::{Daemon, Run, Worker};
    type Set = fn(&mut pb::PlatformEvent, u64);
    let find = |k: StreamKind, t: EventType| sample(t, k);
    let i64_max = i64::MAX as u64;
    // (name, stream, payload, setter, largest accepted value)
    let cases: Vec<(&str, StreamKind, EventPayload, Set, u64)> = vec![
        (
            "sequence",
            Worker,
            find(Worker, EventType::ExecutionStarted),
            |e, v| e.sequence = v,
            i64_max,
        ),
        (
            "fence (worker)",
            Worker,
            find(Worker, EventType::ExecutionStarted),
            |e, v| e.fence = Some(v),
            i64_max,
        ),
        (
            "fence (daemon)",
            Daemon,
            find(Daemon, EventType::TaskAccepted),
            |e, v| e.fence = Some(v),
            i64_max,
        ),
        (
            "fence (run)",
            Run,
            find(Run, EventType::ExecutionCancelled),
            |e, v| e.fence = Some(v),
            i64_max,
        ),
        (
            "EXECUTION_FAILED.finalWorkerSeq",
            Daemon,
            find(Daemon, EventType::ExecutionFailed),
            |e, v| setp!(e, ExecutionFailed, m => m.final_worker_seq = Some(v)),
            i64_max,
        ),
        (
            "EXECUTION_CANCELLED.finalWorkerSeq",
            Daemon,
            find(Daemon, EventType::ExecutionCancelled),
            |e, v| setp!(e, ExecutionCancelled, m => m.final_worker_seq = Some(v)),
            i64_max,
        ),
        (
            "WORKER_EXITED.finalWorkerSeq",
            Daemon,
            find(Daemon, EventType::WorkerExited),
            |e, v| setp!(e, WorkerExited, m => m.final_worker_seq = v),
            i64_max,
        ),
        (
            "EVENTS_DISCARDED.toSeq",
            Daemon,
            find(Daemon, EventType::EventsDiscarded),
            |e, v| setp!(e, EventsDiscarded, m => m.to_seq = v),
            i64_max,
        ),
        (
            "EVENTS_DISCARDED.fromSeq (toSeq at its limit)",
            Daemon,
            find(Daemon, EventType::EventsDiscarded),
            |e, v| setp!(e, EventsDiscarded, m => { m.from_seq = v; m.to_seq = i64::MAX as u64 }),
            i64_max,
        ),
        (
            "EVIDENCE_CREATED.sizeBytes",
            Worker,
            find(Worker, EventType::EvidenceCreated),
            |e, v| setp!(e, EvidenceCreated, m => m.size_bytes = v),
            i64_max,
        ),
        (
            "TASK_DISPATCHED.attempt",
            Run,
            find(Run, EventType::TaskDispatched),
            |e, v| setp!(e, TaskDispatched, m => m.attempt = v),
            i32::MAX as u64,
        ),
        (
            "WORKFLOW_TASK_STATE_CHANGED.attempt",
            Run,
            task_changed_with_execution(),
            |e, v| setp!(e, WorkflowTaskStateChanged, m => m.attempt = Some(v)),
            i32::MAX as u64,
        ),
    ];
    for (name, kind, payload, set, max) in cases {
        let r = broken(kind, payload.clone(), |e| set(e, max));
        assert!(r.is_ok(), "{name} = {max} must be accepted: {r:?}");
        for over in [max + 1, u64::MAX] {
            let r = broken(kind, payload.clone(), |e| set(e, over));
            assert!(
                is_event_err(&r),
                "{name} = {over} must be refused by an EventError: {r:?}"
            );
        }
    }
}

#[test]
fn d25_fence_is_at_least_1_on_the_worker_and_daemon_streams_but_0_is_legal_on_the_run_stream() {
    use StreamKind::{Daemon, Run, Worker};
    // Worker and daemon: fence 0 is refused, 1 is accepted.
    for (kind, t) in [
        (Worker, EventType::ExecutionStarted),
        (Worker, EventType::AgentToolCall),
        (Daemon, EventType::TaskAccepted),
        (Daemon, EventType::WorkerStarted),
        (Daemon, EventType::WorkerExited),
    ] {
        let r = broken(kind, sample(t, kind), |e| e.fence = Some(0));
        assert!(is_event_err(&r), "{t} on {kind} fence 0: {r:?}");
        let r = broken(kind, sample(t, kind), |e| e.fence = Some(1));
        assert!(r.is_ok(), "{t} on {kind} fence 1: {r:?}");
    }
    // Run: E2 sets the fence to 0, so a task change with an execution, an unconfirmed cancel and the
    // like carry 0 legitimately (06 section 2.1, run row: "khi có execution").
    let r = broken(Run, task_changed_with_execution(), |e| e.fence = Some(0));
    assert_eq!(r.as_ref().map(|e| e.envelope().fence), Ok(Some(0)), "{r:?}");
    let r = broken(Run, sample(EventType::ExecutionCancelled, Run), |e| {
        e.fence = Some(0)
    });
    assert_eq!(r.as_ref().map(|e| e.envelope().fence), Ok(Some(0)), "{r:?}");
}

#[test]
fn d25_the_bounds_hold_on_the_domain_constructor_too() {
    let p = sample(EventType::ExecutionStarted, StreamKind::Worker);
    let mut env = envelope(StreamKind::Worker, &p, 1);
    env.sequence = u64::MAX;
    assert!(PlatformEvent::new(env, p.clone(), StreamKind::Worker).is_err());
    let mut env = envelope(StreamKind::Worker, &p, 1);
    env.fence = Some(u64::MAX);
    assert!(PlatformEvent::new(env, p.clone(), StreamKind::Worker).is_err());
    let mut env = envelope(StreamKind::Worker, &p, 1);
    env.fence = Some(0);
    assert!(PlatformEvent::new(env, p.clone(), StreamKind::Worker).is_err());
    let mut env = envelope(StreamKind::Worker, &p, 1);
    env.sequence = i64::MAX as u64;
    env.fence = Some(i64::MAX as u64);
    assert!(PlatformEvent::new(env, p, StreamKind::Worker).is_ok());
}

#[test]
fn d20_d25_every_rule_has_its_own_refusal() {
    // "One EventError variant per rule": the refusals of different rules are told apart.
    use StreamKind::{Daemon, Run, Worker};
    let over = i64::MAX as u64 + 1;
    let refusals: Vec<(&str, Result<PlatformEvent, ConvertError>)> = vec![
        (
            "logicalPath",
            evidence(Worker, |m| m.logical_path = "/x".into()),
        ),
        ("sha256", evidence(Worker, |m| m.sha256 = "zz".into())),
        (
            "mediaType",
            evidence(Worker, |m| m.media_type = String::new()),
        ),
        ("sizeBytes", evidence(Worker, |m| m.size_bytes = over)),
        (
            "commandSha256",
            broken(
                Worker,
                sample(EventType::ApprovalRequired, Worker),
                |e| setp!(e, ApprovalRequired, m => m.command_sha256 = "zz".into()),
            ),
        ),
        (
            "sequence",
            broken(Worker, sample(EventType::ExecutionStarted, Worker), |e| {
                e.sequence = over
            }),
        ),
        (
            "fence above i64::MAX",
            broken(Worker, sample(EventType::ExecutionStarted, Worker), |e| {
                e.fence = Some(over)
            }),
        ),
        (
            "fence 0",
            broken(Worker, sample(EventType::ExecutionStarted, Worker), |e| {
                e.fence = Some(0)
            }),
        ),
        (
            "finalWorkerSeq",
            broken(
                Daemon,
                sample(EventType::WorkerExited, Daemon),
                |e| setp!(e, WorkerExited, m => m.final_worker_seq = over),
            ),
        ),
        (
            "toSeq",
            broken(
                Daemon,
                sample(EventType::EventsDiscarded, Daemon),
                |e| setp!(e, EventsDiscarded, m => m.to_seq = over),
            ),
        ),
        (
            "attempt",
            broken(
                Run,
                sample(EventType::TaskDispatched, Run),
                |e| setp!(e, TaskDispatched, m => m.attempt = i32::MAX as u64 + 1),
            ),
        ),
    ];
    let mut seen = BTreeSet::new();
    for (name, r) in refusals {
        let e = event_err(r);
        assert!(
            seen.insert(format!("{e:?}")),
            "{name}: {e:?} is shared with another rule"
        );
    }
    assert_eq!(seen.len(), 11);
}

// ---- D26 (index 9): recordedAt is the control plane's ------------------------------------------

#[test]
fn d26_a_recorded_at_from_the_wire_is_dropped_for_every_event_type() {
    // Back-dated, far past, and future values, each as the producer would send them.
    for (secs, nanos) in [
        (1_000_000_000_i64, 0),
        (1_700_000_000, 7),
        (4_000_000_000, 999),
    ] {
        for (i, (kind, payload)) in all_samples().into_iter().enumerate() {
            let t = payload.event_type();
            let original = event(kind, payload, i as u64 + 1);
            let mut w = event_to_proto(&original);
            w.recorded_at = Some(pbjson_types::Timestamp {
                seconds: secs,
                nanos,
            });
            let back = event_from_proto(w, kind)
                .unwrap_or_else(|e| panic!("{t} on {kind} recordedAt {secs}: {e}"));
            assert_eq!(back.envelope().recorded_at, None, "{t} on {kind} {secs}");
            assert_eq!(back, without_recorded_at(&original), "{t} on {kind}");
        }
    }
}

// ---- D21 (index 2): a stored payload as Postgres jsonb prints it -------------------------------

#[test]
fn d21_a_payload_as_jsonb_prints_it_reads_back() {
    // Hand-written text, as `jsonb` returns it: a number written in exponent form (`1.765e+18`,
    // `1e+16`) comes back as an integer literal. This is the exact value of the review finding.
    let stored: Value =
        serde_json::from_str(r#"{"output":{"ts":1765000000000000000,"n":10000000000000000}}"#)
            .unwrap();
    assert!(stored["output"]["ts"].is_u64(), "premise: a bare integer");
    let read = payload_from_json(EventType::ExecutionCompleted, stored)
        .unwrap_or_else(|e| panic!("a stored payload must be readable: {e}"));
    let EventPayload::ExecutionCompleted(c) = &read else {
        panic!("wrong payload")
    };
    assert!(c.usage.is_none());
    assert!(c.output["ts"].is_f64() && c.output["n"].is_f64());
    assert_eq!(c.output, json!({"ts": 1.765e18, "n": 1e16}));

    // The same inside the other free-form positions: a list element and a nested object.
    let stored: Value = serde_json::from_str(
        r#"{"output":{"list":[1,10000000000000000,{"deep":-1765000000000000000}],"s":"x"}}"#,
    )
    .unwrap();
    let read = payload_from_json(EventType::ExecutionCompleted, stored).unwrap();
    let EventPayload::ExecutionCompleted(c) = &read else {
        panic!("wrong payload")
    };
    assert_eq!(
        c.output,
        json!({"list": [1.0, 1e16, {"deep": -1.765e18}], "s": "x"})
    );
}

#[test]
fn d21_the_rewrite_leaves_strings_and_proto_integer_strings_alone() {
    // A string that looks like a big integer stays a string in a free-form field.
    let r = payload_from_json(
        EventType::ExecutionCompleted,
        json!({"output": {"id": "1765000000000000000"}}),
    )
    .unwrap();
    let EventPayload::ExecutionCompleted(c) = &r else {
        panic!("wrong payload")
    };
    assert_eq!(c.output["id"], json!("1765000000000000000"));
    // A 64-bit proto integer is stored as a string (D8) and is read as the integer it names.
    let r = payload_from_json(
        EventType::EventsDiscarded,
        json!({"streamId": u(21).to_string(), "fromSeq": "1765000000000000000",
               "toSeq": "1765000000000000001", "reason": "fenced"}),
    )
    .unwrap();
    let EventPayload::EventsDiscarded(d) = &r else {
        panic!("wrong payload")
    };
    assert_eq!(
        (d.from_seq, d.to_seq),
        (1_765_000_000_000_000_000, 1_765_000_000_000_000_001)
    );
}

// ---- D29 (index 12): repoUrl ------------------------------------------------------------------

fn dispatch_with_repo_url(url: &str) -> Result<Command, ConvertError> {
    broken_command(0, |c| {
        if let Some(pb::command::Payload::DispatchTask(p)) = c.payload.as_mut() {
            p.workspace = Some(pb::WorkspaceDescriptor {
                repo_path: None,
                repo_url: Some(url.into()),
                revision: None,
            })
        }
    })
}

#[test]
fn d29_a_repo_url_with_a_secret_or_a_control_is_refused() {
    let refused = [
        (
            "userinfo with password",
            "https://user:TOKEN@git.example.com/r.git",
        ),
        (
            "userinfo without password",
            "https://user@git.example.com/r.git",
        ),
        ("empty userinfo", "https://@git.example.com/r.git"),
        (
            "host smuggled after @",
            "https://git.example.com@evil.example/r.git",
        ),
        ("space in the path", "https://git.example.com/r .git"),
        ("trailing space", "https://git.example.com/r.git "),
        ("space in the query", "https://git.example.com/r.git?x=a b"),
        ("CR", "https://git.example.com/r.git\r"),
        ("LF", "https://git.example.com/r.git\n"),
        (
            "CRLF header injection",
            "https://git.example.com/r.git\r\nX: 1",
        ),
        ("tab", "https://git.example.com/\tr"),
        ("NUL", "https://git.example.com/r\0"),
        ("DEL", "https://git.example.com/\u{7f}"),
        ("no host", "https://"),
        ("empty host before a path", "https:///r.git"),
    ];
    for (name, url) in refused {
        assert_eq!(
            dispatch_with_repo_url(url),
            Err(ConvertError::Command(CommandError::Invalid("workspace"))),
            "{name}: {url:?}"
        );
        // The domain constructor refuses the same value.
        let ws = WorkspaceDescriptor {
            repo_path: None,
            repo_url: Some(url.into()),
            revision: None,
        };
        assert_eq!(
            Command::new(cmd_envelope(0), dispatch(input_json(), ws)).err(),
            Some(CommandError::Invalid("workspace")),
            "{name}: Command::new"
        );
    }
}

#[test]
fn d29_a_clean_repo_url_is_accepted_and_the_length_limit_is_2048_bytes() {
    // '@' outside the authority is not userinfo.
    for url in [
        "https://git.example.com/r.git",
        "https://git.example.com:8443/org/r.git",
        "https://git.example.com/user@x/r.git",
        "https://git.example.com/r.git?ref=a@b",
    ] {
        let r = dispatch_with_repo_url(url);
        assert!(r.is_ok(), "{url}: {r:?}");
    }
    let head = "https://git.example.com/";
    let at = |n: usize| format!("{head}{}", "a".repeat(n - head.len()));
    assert_eq!(at(2048).len(), 2048);
    assert!(dispatch_with_repo_url(&at(2048)).is_ok());
    assert_eq!(
        dispatch_with_repo_url(&at(2049)),
        Err(ConvertError::Command(CommandError::Invalid("workspace")))
    );
}

#[test]
fn d29_a_refusal_never_echoes_the_url() {
    // The URL may carry a token: no refusal prints it (08 section 11, ADR-0010).
    const CANARY: &str = "CANARY-tok-7d2e";
    for url in [
        format!("https://user:{CANARY}@git.example.com/r.git"),
        format!("https://git.example.com/r {CANARY}.git"),
    ] {
        let e = dispatch_with_repo_url(&url).unwrap_err();
        let text = format!("{e} | {e:?}");
        assert!(!text.contains(CANARY), "{text}");
        let ws = WorkspaceDescriptor {
            repo_path: None,
            repo_url: Some(url.clone()),
            revision: None,
        };
        let e = Command::new(cmd_envelope(0), dispatch(input_json(), ws)).unwrap_err();
        let text = format!("{e} | {e:?}");
        assert!(!text.contains(CANARY), "{text}");
    }
}

// ---- D30 (index 13): copies of the snapshot's identity and mode --------------------------------

fn wire_input(c: &mut pb::Command) -> &mut pb::AgentExecutionInput {
    match c.payload.as_mut() {
        Some(pb::command::Payload::DispatchTask(p)) => p.input.as_mut().unwrap(),
        _ => panic!("not a DISPATCH_TASK"),
    }
}

fn is_copy_refusal(r: &Result<Command, ConvertError>) -> bool {
    matches!(
        r,
        Err(ConvertError::Mismatch(_)) | Err(ConvertError::Command(_))
    )
}

#[test]
fn d30_input_policy_snapshot_id_must_name_the_snapshot_of_the_command() {
    // The control: `input.policySnapshotId` equals `policySnapshot.id` (inside `broken_command`).
    // Another canonical UUID, so the refusal is a mismatch and not a malformed id.
    let other = u(OTHER).to_string();
    let r = broken_command(0, |c| wire_input(c).policy_snapshot_id = other.clone());
    assert!(is_copy_refusal(&r), "{r:?}");
    // The id left out reads as the default, which is not the snapshot's id either.
    let r = broken_command(0, |c| wire_input(c).policy_snapshot_id = String::new());
    assert!(r.is_err(), "{r:?}");
}

#[test]
fn d30_input_credential_mode_must_equal_the_snapshot_credential_mode() {
    // The snapshot's mode is api-key. `cli-login` is a valid word, so only the equality can refuse.
    let r = broken_command(0, |c| wire_input(c).credential_mode = "cli-login".into());
    assert!(is_copy_refusal(&r), "{r:?}");
    let r = broken_command(0, |c| wire_input(c).credential_mode = String::new());
    assert!(r.is_err(), "{r:?}");
}

#[test]
fn d30_authorization_policy_snapshot_id_must_equal_the_snapshot_when_set() {
    // Wire direction.
    let r = broken_command(0, |c| {
        c.authorization.as_mut().unwrap().policy_snapshot_id = Some(u(OTHER).to_string())
    });
    assert!(is_copy_refusal(&r), "{r:?}");
    // Domain direction: `Command::new` refuses it before any conversion.
    let mut env = cmd_envelope(0);
    env.authorization.policy_snapshot_id = Some(ExecutionPolicySnapshotId::from_uuid(u(OTHER)));
    assert!(Command::new(env, payloads().remove(0)).is_err());
    // When not set it is not checked, and the command round trips.
    let mut env = cmd_envelope(0);
    env.authorization.policy_snapshot_id = None;
    let c = Command::new(env, payloads().remove(0)).expect("an unset id is accepted");
    assert_eq!(
        command_from_proto(command_to_proto(&c).unwrap()).unwrap(),
        c
    );
    // When set and equal it is accepted (the control of the three cases above).
    let mut env = cmd_envelope(0);
    env.authorization.policy_snapshot_id = Some(ExecutionPolicySnapshotId::from_uuid(
        SNAP_ID.parse().unwrap(),
    ));
    assert!(Command::new(env, payloads().remove(0)).is_ok());
}

#[test]
fn d30_the_domain_to_wire_direction_refuses_a_diverging_input_too() {
    let build = |input: Value| {
        Command::new(cmd_envelope(0), dispatch(input, local_workspace()))
            .map_err(ConvertError::Command)
            .and_then(|c| command_to_proto(&c))
    };
    assert!(build(input_json()).is_ok(), "control");
    let with = |k: &str, v: Value| {
        let mut i = input_json();
        i[k] = v;
        i
    };
    for (name, input) in [
        (
            "policySnapshotId",
            with("policySnapshotId", json!(u(OTHER).to_string())),
        ),
        ("credentialMode", with("credentialMode", json!("cli-login"))),
    ] {
        let r = build(input);
        assert!(r.is_err(), "{name}: {r:?}");
    }
}

// ---- D35 (index 20): RESOLVE_APPROVAL carries commandSha256 ------------------------------------

fn wire_resolve(c: &mut pb::Command) -> &mut pb::ResolveApprovalPayload {
    match c.payload.as_mut() {
        Some(pb::command::Payload::ResolveApproval(p)) => p,
        _ => panic!("not a RESOLVE_APPROVAL"),
    }
}

#[test]
fn d35_resolve_approval_round_trips_command_sha256() {
    // Domain to wire: the field holds the hash and nothing else (the ids differ from it).
    let c = command(3);
    let mut w = command_to_proto(&c).unwrap();
    {
        let p = wire_resolve(&mut w);
        assert_eq!(p.command_sha256, SHA);
        assert_eq!(p.approval_id, u(62).to_string());
        assert_eq!(p.approval_request_id, u(60).to_string());
    }
    // Through the binary encoding.
    let decoded = pb::Command::decode(w.encode_to_vec().as_slice()).unwrap();
    assert_eq!(decoded, w);
    assert_eq!(command_from_proto(decoded).unwrap(), c);

    // Wire to domain, with a hash that is not the sample's, so a copy of another field is seen.
    wire_resolve(&mut w).command_sha256 = SHA_B.into();
    let back = command_from_proto(w).unwrap();
    let CommandPayload::ResolveApproval(r) = back.payload() else {
        panic!("not a RESOLVE_APPROVAL")
    };
    assert_eq!(r.command_sha256, SHA_B);
    assert_eq!(r.approval_request_id, u(60));
    assert_eq!(r.approval_id, ApprovalId::from_uuid(u(62)));
}

#[test]
fn d35_a_malformed_command_sha256_is_refused_on_the_wire_and_in_the_domain() {
    // Includes "", which is what a sender that does not know the field produces.
    for (name, bad) in bad_sha_values() {
        let r = broken_command(3, |c| wire_resolve(c).command_sha256 = bad.clone());
        assert!(
            matches!(
                r,
                Err(ConvertError::Command(_)) | Err(ConvertError::Invalid(_))
            ),
            "wire {name}: {r:?}"
        );
        let CommandPayload::ResolveApproval(mut p) = payloads().remove(3) else {
            panic!("not a RESOLVE_APPROVAL")
        };
        p.command_sha256 = bad.clone();
        let r = Command::new(cmd_envelope(3), CommandPayload::ResolveApproval(p));
        assert!(r.is_err(), "domain {name}: {r:?}");
    }
    // A good hash other than the sample's is accepted (control for the loop above).
    let r = broken_command(3, |c| wire_resolve(c).command_sha256 = SHA_B.into());
    assert!(r.is_ok(), "{r:?}");
}

// ---- the refusals of the new rules never echo the input (08 section 11) ------------------------

#[test]
fn the_new_refusals_never_echo_the_input() {
    const CANARY: &str = "CANARY-9c4b";
    let mut messages: Vec<String> = Vec::new();
    let mut note = |e: &dyn std::fmt::Debug, d: &dyn std::fmt::Display| {
        messages.push(format!("{d} | {e:?}"));
    };
    let mut ev = |r: Result<PlatformEvent, ConvertError>| match r {
        Err(e) => note(&e, &e),
        Ok(_) => panic!("the canary input was accepted"),
    };
    ev(evidence(StreamKind::Worker, |m| {
        m.logical_path = format!("{CANARY}/../x")
    }));
    ev(evidence(StreamKind::Worker, |m| {
        m.logical_path = format!("{CANARY}\n")
    }));
    ev(evidence(StreamKind::Worker, |m| {
        m.sha256 = format!("{CANARY}-not-hex")
    }));
    ev(evidence(StreamKind::Worker, |m| {
        m.media_type = format!("{CANARY}\r\n")
    }));
    ev(broken(
        StreamKind::Worker,
        sample(EventType::ApprovalRequired, StreamKind::Worker),
        |e| setp!(e, ApprovalRequired, m => m.command_sha256 = CANARY.into()),
    ));
    let c = broken_command(3, |c| wire_resolve(c).command_sha256 = CANARY.into());
    let e = c.unwrap_err();
    messages.push(format!("{e} | {e:?}"));
    let c = broken_command(0, |c| wire_input(c).credential_mode = CANARY.into());
    let e = c.unwrap_err();
    messages.push(format!("{e} | {e:?}"));
    let c = broken_command(0, |c| wire_input(c).policy_snapshot_id = CANARY.into());
    let e = c.unwrap_err();
    messages.push(format!("{e} | {e:?}"));

    assert_eq!(messages.len(), 8);
    for m in &messages {
        assert!(!m.contains(CANARY), "a refusal echoes the input: {m}");
    }
}

// =============================================================================================
// WB-012 task T0 (entry 9 of the change procedure): `ignoredEntries` and the reason `damaged`
// =============================================================================================

#[test]
fn a19_ignored_entries_is_on_the_wire_only_when_reported_and_zero_is_a_report() {
    for n in [None, Some(0), Some(3)] {
        let p = EventPayload::WorkerStarted(WorkerStartedPayload {
            worker_id: worker(),
            isolation: IsolationProfile::Process,
            pid: 1,
            ignored_entries: n,
        });
        let original = event(StreamKind::Daemon, p, 7);
        let bytes = event_to_proto(&original).encode_to_vec();
        let wire = pb::PlatformEvent::decode(bytes.as_slice()).expect("decodes");
        let Some(PbPayload::WorkerStarted(started)) = &wire.payload else {
            panic!("another payload: {:?}", wire.payload);
        };
        assert_eq!(started.ignored_entries, n, "on the wire");
        let back = event_from_proto(wire, StreamKind::Daemon);
        assert_eq!(back, Ok(without_recorded_at(&original)), "{n:?}");
    }
}

#[test]
fn a21_events_discarded_takes_its_three_reasons_and_no_other_word() {
    let p = sample(EventType::EventsDiscarded, StreamKind::Daemon);
    for (word, want) in [
        ("fenced", DiscardReason::Fenced),
        ("rejected", DiscardReason::Rejected),
        ("damaged", DiscardReason::Damaged),
    ] {
        let got = broken(
            StreamKind::Daemon,
            p.clone(),
            |e| setp!(e, EventsDiscarded, m => m.reason = word.into()),
        );
        let got = got.unwrap_or_else(|e| panic!("{word}: {e:?}"));
        let EventPayload::EventsDiscarded(d) = got.payload() else {
            panic!("{word}: another payload");
        };
        assert_eq!(d.reason, want, "{word}");
    }
    for word in ["Damaged", "DAMAGED", "damaged ", "damage", "corrupted"] {
        let got = broken(
            StreamKind::Daemon,
            p.clone(),
            |e| setp!(e, EventsDiscarded, m => m.reason = word.into()),
        );
        assert!(
            matches!(got, Err(ConvertError::Unknown(_))),
            "{word:?}: {got:?}"
        );
    }
}

/// 12A-07: the fields of entry 9 have their numbers, and no earlier field moved. The two messages
/// that grew have their earlier fields written out, because the baseline is re-blessed with them.
#[test]
fn t12a07_the_new_fields_have_the_agreed_numbers() {
    use prost_types::FileDescriptorSet;
    use prost_types::field_descriptor_proto::Type;

    // (message, field) -> (number, type, proto3 optional)
    fn fields(bytes: &[u8]) -> BTreeMap<(String, String), (i32, Type, bool)> {
        FileDescriptorSet::decode(bytes)
            .expect("descriptor decodes")
            .file
            .iter()
            .filter(|f| f.package() == "workbench.node.v1")
            .flat_map(|f| &f.message_type)
            .flat_map(|m| {
                m.field.iter().map(|f| {
                    let key = (m.name().to_owned(), f.name().to_owned());
                    (key, (f.number(), f.r#type(), f.proto3_optional()))
                })
            })
            .collect()
    }

    let live = fields(wb_proto::FILE_DESCRIPTOR_SET);
    let get = |m: &str, f: &str| live.get(&(m.to_owned(), f.to_owned())).copied();
    for (message, field, number, ty, optional) in [
        ("EnrollResponse", "node_id", 1, Type::String, false),
        (
            "EnrollResponse",
            "client_certificate_pem",
            2,
            Type::String,
            false,
        ),
        (
            "EnrollResponse",
            "ca_certificate_pem",
            3,
            Type::String,
            false,
        ),
        ("EnrollResponse", "cert_serial", 4, Type::String, false),
        ("EnrollResponse", "not_after", 5, Type::Message, false),
        ("EnrollResponse", "node_kind", 6, Type::String, false),
        ("EnrollResponse", "owner_user_id", 7, Type::String, true),
        ("WorkerStartedPayload", "worker_id", 1, Type::String, false),
        ("WorkerStartedPayload", "isolation", 2, Type::String, false),
        ("WorkerStartedPayload", "pid", 3, Type::Uint32, false),
        (
            "WorkerStartedPayload",
            "ignored_entries",
            4,
            Type::Uint64,
            true,
        ),
    ] {
        let want = Some((number, ty, optional));
        assert_eq!(get(message, field), want, "{message}.{field}");
    }

    let baseline = fields(include_bytes!("baseline/workbench.node.v1.binpb"));
    assert!(!baseline.is_empty(), "the baseline has no field");
    for (key, was) in &baseline {
        assert_eq!(live.get(key), Some(was), "{key:?}");
    }
}
