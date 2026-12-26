//! Conversions between the wire types of `workbench.node.v1` and the domain types of `wb-domain`
//! (WB-001 contract 2.10, decisions D2, D7, D8). Node input is untrusted: every proto-to-domain path
//! ends in a domain constructor (`PlatformEvent::new`, `Command::new`) and fails with a
//! `ConvertError`. Nothing here panics, and no error message echoes input text.
//!
//! Rules of the layer:
//! - An id must be a lowercase hyphenated UUID. `Uuid::parse_str` also accepts upper case, braces and
//!   the simple form, so each id is parsed and compared with its canonical text: one id, one spelling.
//! - A closed vocabulary is a proto `string` and a `str_enum` in the domain; an unknown word is an error.
//!   An enum number outside the generated enum, or `*_UNSPECIFIED`, is an error.
//! - A missing required message field is an error. `occurred_at` must be a valid `Timestamp`
//!   (`nanos` in `0..1_000_000_000`).
//! - Free-form fields (`Struct`, `Value`) follow `pbjson` 0.9 (D8): every JSON number becomes an `f64`
//!   (`1` comes back as `1.0`), and `pbjson` refuses an integer of 2^53 or more when it reads JSON.
//!   The domain-to-proto direction cannot fail: a number is cast to `f64` (a known ceiling above
//!   2^53, as in C4). On the read side only, `payload_from_json` first rewrites every integer JSON
//!   number outside +-(2^53 - 1) as an `f64` (D21): Postgres `jsonb` stores `1.765e+18` as an
//!   integer literal, and `pbjson` writes every 64-bit proto integer as a JSON string, so such a bare
//!   integer can only sit in a free-form field.
//! - `recordedAt` from the wire is ignored (D26): the control plane sets it at insert.
//! - `payload_to_json` is `serde_json::to_value` of the `pbjson` payload message. The envelope JSON
//!   of `pbjson` is never stored and never produced here.
use std::fmt;
use std::str::FromStr;

use pbjson_types::value::Kind;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

use wb_domain::command::{
    self, ApprovalDecision, Authorization, CancelExecutionPayload, CancelReason, Command,
    CommandEnvelope, CommandError, CommandPayload, CommandType, CredentialInjection,
    DispatchTaskPayload, ResolveApprovalPayload, StopWorkerPayload, StopWorkerReason,
    WorkspaceDescriptor,
};
use wb_domain::event::{
    Actor, AgentCompletedPayload, AgentDelegatedPayload, AgentStartedPayload, AgentToolCallPayload,
    ApprovalGrantedPayload, ApprovalRejectedPayload, ApprovalRequiredPayload, Capacity,
    EventEnvelope, EventError, EventPayload, EventSource, EventType, EventsDiscardedPayload,
    EvidenceCreatedPayload, ExecutionCancelledPayload, ExecutionCompletedPayload, ExecutionError,
    ExecutionFailedPayload, ExecutionLeaseExpiredPayload, ExecutionProgressPayload,
    ExecutionStartedPayload, ExecutionWaitingPayload, Heartbeat, ModelUsage, NodeAvailablePayload,
    NodeRegisteredPayload, NodeUnavailablePayload, PlatformEvent, ResourceUsage, RunningExecution,
    StreamKind, TaskAcceptedPayload, TaskCreatedPayload, TaskDispatchedPayload,
    TaskRejectedPayload, WorkerExitedPayload, WorkerStartedPayload, WorkflowRunStateChangedPayload,
    WorkflowTaskStateChangedPayload,
};
use wb_domain::ids::{
    AgentExecutionId, ApprovalId, CommandId, EventId, NodeId, OrganizationId, ProjectId,
    SecretRefId, StreamId, UserId, WorkerId, WorkflowRunId, WorkflowTaskId, WorkspaceId,
};
use wb_domain::policy::{PolicyError, PolicySnapshot, Timestamp};

use crate::pb;
use pb::platform_event::Payload as PbPayload;

/// Why a wire message or stored payload is not a domain value. Names a field or a rule, never the
/// offending text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvertError {
    /// A required field is absent.
    Missing(&'static str),
    /// An enum field holds `*_UNSPECIFIED` (0).
    Unspecified(&'static str),
    /// An enum number or a closed-vocabulary word that this version does not know.
    Unknown(&'static str),
    /// A malformed UUID, timestamp, number, or an out-of-range value.
    Invalid(&'static str),
    /// Two copies of one fact differ, or the payload does not belong to the declared type.
    Mismatch(&'static str),
    /// A stored payload JSON that is not the protobuf JSON mapping of its message.
    Json,
    /// `PlatformEvent::new` refused the event.
    Event(EventError),
    /// `Command::new` refused the command (or the snapshot it carries).
    Command(CommandError),
}

impl fmt::Display for ConvertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(n) => write!(f, "missing field {n}"),
            Self::Unspecified(n) => write!(f, "field {n} is unspecified"),
            Self::Unknown(n) => write!(f, "unknown value of field {n}"),
            Self::Invalid(n) => write!(f, "invalid field {n}"),
            Self::Mismatch(n) => write!(f, "{n} does not match"),
            Self::Json => f.write_str("payload JSON does not match its message"),
            Self::Event(e) => e.fmt(f),
            Self::Command(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ConvertError {}

impl From<EventError> for ConvertError {
    fn from(e: EventError) -> Self {
        Self::Event(e)
    }
}

impl From<CommandError> for ConvertError {
    fn from(e: CommandError) -> Self {
        Self::Command(e)
    }
}

type Res<T> = Result<T, ConvertError>;

// ---- scalar helpers ----

/// Lowercase hyphenated UUID only.
fn parse_uuid(s: &str, field: &'static str) -> Res<Uuid> {
    let u = Uuid::parse_str(s).map_err(|_| ConvertError::Invalid(field))?;
    if u.to_string() == s {
        Ok(u)
    } else {
        Err(ConvertError::Invalid(field))
    }
}

/// Same rule for the typed ids of the domain: parse, then require the canonical spelling.
fn id<T: FromStr + fmt::Display>(s: &str, field: &'static str) -> Res<T> {
    let t: T = s.parse().map_err(|_| ConvertError::Invalid(field))?;
    if t.to_string() == s {
        Ok(t)
    } else {
        Err(ConvertError::Invalid(field))
    }
}

/// A required id of a proto3 `string`, which has no presence: an empty one is a missing one.
fn required_id<T: FromStr + fmt::Display>(s: &str, field: &'static str) -> Res<T> {
    if s.is_empty() {
        Err(ConvertError::Missing(field))
    } else {
        id(s, field)
    }
}

fn opt_id<T: FromStr + fmt::Display>(s: Option<String>, field: &'static str) -> Res<Option<T>> {
    s.map(|s| id(&s, field)).transpose()
}

/// A word of a closed vocabulary.
fn word<T: FromStr>(s: &str, field: &'static str) -> Res<T> {
    s.parse().map_err(|_| ConvertError::Unknown(field))
}

fn opt_word<T: FromStr>(s: Option<String>, field: &'static str) -> Res<Option<T>> {
    s.map(|s| word(&s, field)).transpose()
}

fn timestamp(t: Option<pbjson_types::Timestamp>, field: &'static str) -> Res<OffsetDateTime> {
    let t = t.ok_or(ConvertError::Missing(field))?;
    if !(0..1_000_000_000).contains(&t.nanos) {
        return Err(ConvertError::Invalid(field));
    }
    let nanos = i128::from(t.seconds) * 1_000_000_000 + i128::from(t.nanos);
    OffsetDateTime::from_unix_timestamp_nanos(nanos).map_err(|_| ConvertError::Invalid(field))
}

fn timestamp_to_proto(t: OffsetDateTime) -> pbjson_types::Timestamp {
    pbjson_types::Timestamp {
        seconds: t.unix_timestamp(),
        // 0..1_000_000_000: fits in i32.
        nanos: t.nanosecond() as i32,
    }
}

/// Command times are microsecond UTC `Timestamp`s of the domain.
fn command_timestamp(t: Option<pbjson_types::Timestamp>, field: &'static str) -> Res<Timestamp> {
    Timestamp::new(timestamp(t, field)?).map_err(|_| ConvertError::Invalid(field))
}

/// Domain JSON to `google.protobuf.Value`. Infallible: a number becomes an `f64` (D8).
fn json_to_pb(v: &Value) -> pbjson_types::Value {
    let kind = match v {
        Value::Null => Kind::NullValue(0),
        Value::Bool(b) => Kind::BoolValue(*b),
        // `as_f64` is always `Some` while serde_json's `arbitrary_precision` is off.
        Value::Number(n) => Kind::NumberValue(n.as_f64().unwrap_or_default()),
        Value::String(s) => Kind::StringValue(s.clone()),
        Value::Array(a) => Kind::ListValue(pbjson_types::ListValue {
            values: a.iter().map(json_to_pb).collect(),
        }),
        Value::Object(o) => Kind::StructValue(pbjson_types::Struct {
            fields: o.iter().map(|(k, v)| (k.clone(), json_to_pb(v))).collect(),
        }),
    };
    pbjson_types::Value { kind: Some(kind) }
}

/// `google.protobuf.Value` to domain JSON, as `pbjson` writes it. Fails on NaN and infinity, which
/// a binary message can carry and JSON cannot.
fn pb_to_json(v: &pbjson_types::Value) -> Res<Value> {
    serde_json::to_value(v).map_err(|_| ConvertError::Invalid("value"))
}

fn ser<M: Serialize>(m: &M) -> Value {
    // ponytail: a pbjson message of domain data serialises always (the only failure is NaN, which
    // `serde_json::Value` cannot hold); `Null` instead of a panic if that ever changes.
    serde_json::to_value(m).unwrap_or(Value::Null)
}

fn de<M: DeserializeOwned>(v: Value) -> Res<M> {
    serde_json::from_value(v).map_err(|_| ConvertError::Json)
}

/// Largest integer an `f64` holds exactly, 2^53 - 1 (the bound of `pbjson`).
const MAX_SAFE_INT: i64 = (1 << 53) - 1;

/// D21: rewrites every integer JSON number outside +-(2^53 - 1) as an `f64` number. Postgres `jsonb`
/// turns `1.765e+18` into the integer literal `1765000000000000000`, which `pbjson` refuses. A bare
/// integer that large can only belong to a free-form field, because `pbjson` writes a 64-bit proto
/// integer as a string.
fn floatify_big_integers(v: &mut Value) {
    match v {
        Value::Number(n) => {
            let big = match (n.as_i64(), n.as_u64()) {
                (Some(i), _) => !(-MAX_SAFE_INT..=MAX_SAFE_INT).contains(&i),
                (None, Some(u)) => u > MAX_SAFE_INT as u64,
                (None, None) => false,
            };
            if big && let Some(f) = n.as_f64().and_then(serde_json::Number::from_f64) {
                *v = Value::Number(f);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(floatify_big_integers),
        Value::Object(o) => o.values_mut().for_each(floatify_big_integers),
        _ => {}
    }
}

// ---- event type ----

fn event_type_from_pb(n: i32) -> Res<EventType> {
    let t = pb::EventType::try_from(n).map_err(|_| ConvertError::Unknown("eventType"))?;
    if t == pb::EventType::Unspecified {
        return Err(ConvertError::Unspecified("eventType"));
    }
    t.as_str_name()
        .strip_prefix("EVENT_TYPE_")
        .and_then(|s| s.parse().ok())
        .ok_or(ConvertError::Unknown("eventType"))
}

fn event_type_to_pb(t: EventType) -> pb::EventType {
    pb::EventType::from_str_name(&format!("EVENT_TYPE_{}", t.as_str()))
        .unwrap_or(pb::EventType::Unspecified)
}

fn command_type_from_pb(n: i32) -> Res<CommandType> {
    let t = pb::CommandType::try_from(n).map_err(|_| ConvertError::Unknown("commandType"))?;
    if t == pb::CommandType::Unspecified {
        return Err(ConvertError::Unspecified("commandType"));
    }
    let t: CommandType = t
        .as_str_name()
        .strip_prefix("COMMAND_TYPE_")
        .and_then(|s| s.parse().ok())
        .ok_or(ConvertError::Unknown("commandType"))?;
    t.ensure_constructible()?;
    Ok(t)
}

fn command_type_to_pb(t: CommandType) -> pb::CommandType {
    pb::CommandType::from_str_name(&format!("COMMAND_TYPE_{}", t.as_str()))
        .unwrap_or(pb::CommandType::Unspecified)
}

// ---- shared payload parts ----

fn actor_from_pb(a: Option<pb::Actor>) -> Res<Actor> {
    let a = a.ok_or(ConvertError::Missing("actor"))?;
    Ok(Actor {
        kind: word(&a.r#type, "actor.type")?,
        id: a.id,
    })
}

fn actor_to_pb(a: &Actor) -> pb::Actor {
    pb::Actor {
        r#type: a.kind.as_str().into(),
        id: a.id.clone(),
    }
}

fn usage_from_pb(u: Option<pb::ResourceUsage>) -> Res<Option<ResourceUsage>> {
    u.map(|u| {
        Ok(ResourceUsage {
            wall_clock_ms: u.wall_clock_ms,
            cpu_ms: u.cpu_ms,
            max_rss_bytes: u.max_rss_bytes,
            models: u
                .models
                .into_iter()
                .map(|m| ModelUsage {
                    model: m.model,
                    input_tokens: m.input_tokens,
                    output_tokens: m.output_tokens,
                })
                .collect(),
            cost_micro_usd: u.cost_micro_usd,
            turns: u.turns,
            tool_calls: u.tool_calls,
            tool_calls_denied: u.tool_calls_denied,
            subagents: u.subagents,
            attribution: word(&u.attribution, "usage.attribution")?,
        })
    })
    .transpose()
}

fn usage_to_pb(u: &ResourceUsage) -> pb::ResourceUsage {
    pb::ResourceUsage {
        wall_clock_ms: u.wall_clock_ms,
        cpu_ms: u.cpu_ms,
        max_rss_bytes: u.max_rss_bytes,
        models: u
            .models
            .iter()
            .map(|m| pb::ModelUsage {
                model: m.model.clone(),
                input_tokens: m.input_tokens,
                output_tokens: m.output_tokens,
            })
            .collect(),
        cost_micro_usd: u.cost_micro_usd,
        turns: u.turns,
        tool_calls: u.tool_calls,
        tool_calls_denied: u.tool_calls_denied,
        subagents: u.subagents,
        attribution: u.attribution.as_str().into(),
    }
}

// ---- event payloads ----

fn payload_from_proto(p: PbPayload) -> Res<EventPayload> {
    Ok(match p {
        PbPayload::NodeRegistered(p) => EventPayload::NodeRegistered(NodeRegisteredPayload {
            kind: word(&p.kind, "kind")?,
            owner_user_id: opt_id(p.owner_user_id, "ownerUserId")?,
            cert_serial: p.cert_serial,
        }),
        PbPayload::NodeUnavailable(p) => EventPayload::NodeUnavailable(NodeUnavailablePayload {
            reason: word(&p.reason, "reason")?,
        }),
        PbPayload::TaskCreated(p) => EventPayload::TaskCreated(TaskCreatedPayload {
            task_key: p.task_key,
            depends_on: p.depends_on,
        }),
        PbPayload::TaskDispatched(p) => EventPayload::TaskDispatched(TaskDispatchedPayload {
            node_id: id(&p.node_id, "nodeId")?,
            attempt: p.attempt,
            command_id: id(&p.command_id, "commandId")?,
            lease_expires_at: timestamp(p.lease_expires_at, "leaseExpiresAt")?,
        }),
        PbPayload::TaskAccepted(p) => EventPayload::TaskAccepted(TaskAcceptedPayload {
            command_id: id(&p.command_id, "commandId")?,
        }),
        PbPayload::TaskRejected(p) => EventPayload::TaskRejected(TaskRejectedPayload {
            command_id: id(&p.command_id, "commandId")?,
            reason: word(&p.reason, "reason")?,
        }),
        PbPayload::ExecutionStarted(p) => EventPayload::ExecutionStarted(ExecutionStartedPayload {
            framework_id: word(&p.framework_id, "frameworkId")?,
            adapter_version: p.adapter_version,
            credential_mode: word(&p.credential_mode, "credentialMode")?,
        }),
        PbPayload::ExecutionProgress(p) => {
            EventPayload::ExecutionProgress(ExecutionProgressPayload {
                kind: word(&p.kind, "kind")?,
                turns: p.turns,
                input_tokens: p.input_tokens,
                output_tokens: p.output_tokens,
                tool_calls: p.tool_calls,
                host: p.host,
                port: p
                    .port
                    .map(|n| u16::try_from(n).map_err(|_| ConvertError::Invalid("port")))
                    .transpose()?,
                denials: p.denials,
            })
        }
        PbPayload::ExecutionWaiting(p) => EventPayload::ExecutionWaiting(ExecutionWaitingPayload {
            reason: word(&p.reason, "reason")?,
            approval_request_id: parse_uuid(&p.approval_request_id, "approvalRequestId")?,
        }),
        PbPayload::ExecutionCompleted(p) => {
            EventPayload::ExecutionCompleted(ExecutionCompletedPayload {
                // An absent `output` and a JSON `null` read the same in stored JSON: both are `null`.
                output: p.output.as_ref().map_or(Ok(Value::Null), pb_to_json)?,
                usage: usage_from_pb(p.usage)?,
            })
        }
        PbPayload::ExecutionFailed(p) => {
            let e = p.error.ok_or(ConvertError::Missing("error"))?;
            EventPayload::ExecutionFailed(ExecutionFailedPayload {
                error: ExecutionError {
                    code: e.code,
                    message: e.message,
                },
                worker_spawned: p.worker_spawned,
                final_worker_seq: p.final_worker_seq,
                exit_code: p.exit_code,
                signal: p.signal,
                reason: p.reason,
            })
        }
        PbPayload::ExecutionCancelled(p) => {
            EventPayload::ExecutionCancelled(ExecutionCancelledPayload {
                confirmed: p.confirmed,
                final_worker_seq: p.final_worker_seq,
            })
        }
        PbPayload::AgentStarted(p) => EventPayload::AgentStarted(AgentStartedPayload {
            cli_version: p.cli_version,
            model: p.model,
            capabilities: p.capabilities,
        }),
        PbPayload::AgentToolCall(p) => EventPayload::AgentToolCall(AgentToolCallPayload {
            tool_name: p.tool_name,
            arguments_excerpt: p.arguments_excerpt,
            result_excerpt: p.result_excerpt,
            truncated: p.truncated,
            original_bytes: p.original_bytes,
            policy_decision: word(&p.policy_decision, "policyDecision")?,
            outcome: word(&p.outcome, "outcome")?,
            duration_ms: p.duration_ms,
        }),
        PbPayload::AgentDelegated(p) => EventPayload::AgentDelegated(AgentDelegatedPayload {
            child_execution_id: id(&p.child_execution_id, "childExecutionId")?,
            parent_execution_id: id(&p.parent_execution_id, "parentExecutionId")?,
            purpose: p.purpose,
            subagent_name: p.subagent_name,
            delegation_ref: p.delegation_ref,
        }),
        PbPayload::AgentCompleted(p) => EventPayload::AgentCompleted(AgentCompletedPayload {
            execution_id: id(&p.execution_id, "executionId")?,
            status: word(&p.status, "status")?,
            usage: usage_from_pb(p.usage)?,
        }),
        PbPayload::EvidenceCreated(p) => EventPayload::EvidenceCreated(EvidenceCreatedPayload {
            logical_path: p.logical_path,
            sha256: p.sha256,
            size_bytes: p.size_bytes,
            media_type: p.media_type,
        }),
        PbPayload::ApprovalRequired(p) => EventPayload::ApprovalRequired(ApprovalRequiredPayload {
            approval_request_id: parse_uuid(&p.approval_request_id, "approvalRequestId")?,
            kind: word(&p.kind, "kind")?,
            command_preview: p.command_preview,
            cwd: p.cwd,
            command_sha256: p.command_sha256,
        }),
        PbPayload::ApprovalGranted(p) => EventPayload::ApprovalGranted(ApprovalGrantedPayload {
            approval_id: id(&p.approval_id, "approvalId")?,
            approver_user_id: id(&p.approver_user_id, "approverUserId")?,
        }),
        PbPayload::ApprovalRejected(p) => EventPayload::ApprovalRejected(ApprovalRejectedPayload {
            approval_id: id(&p.approval_id, "approvalId")?,
            reason: word(&p.reason, "reason")?,
            approver_user_id: opt_id(p.approver_user_id, "approverUserId")?,
        }),
        PbPayload::WorkflowRunStateChanged(p) => {
            EventPayload::WorkflowRunStateChanged(WorkflowRunStateChangedPayload {
                from: opt_word(p.from, "from")?,
                to: word(&p.to, "to")?,
                sub_state: opt_word(p.sub_state, "subState")?,
                reason: p.reason,
                actor: actor_from_pb(p.actor)?,
                cancel_requested: p.cancel_requested,
            })
        }
        PbPayload::WorkflowTaskStateChanged(p) => {
            EventPayload::WorkflowTaskStateChanged(WorkflowTaskStateChangedPayload {
                task_id: id(&p.task_id, "taskId")?,
                from: opt_word(p.from, "from")?,
                to: word(&p.to, "to")?,
                execution_id: opt_id(p.execution_id, "executionId")?,
                attempt: p.attempt,
                reason: p.reason,
                actor: actor_from_pb(p.actor)?,
            })
        }
        PbPayload::ExecutionLeaseExpired(p) => {
            EventPayload::ExecutionLeaseExpired(ExecutionLeaseExpiredPayload {
                node_id: id(&p.node_id, "nodeId")?,
                decision: word(&p.decision, "decision")?,
            })
        }
        PbPayload::WorkerStarted(p) => EventPayload::WorkerStarted(WorkerStartedPayload {
            worker_id: id(&p.worker_id, "workerId")?,
            isolation: word(&p.isolation, "isolation")?,
            pid: p.pid,
            ignored_entries: p.ignored_entries,
        }),
        PbPayload::WorkerExited(p) => EventPayload::WorkerExited(WorkerExitedPayload {
            worker_id: id(&p.worker_id, "workerId")?,
            exit_code: p.exit_code,
            signal: p.signal,
            duration_ms: p.duration_ms,
            resource_usage: usage_from_pb(p.resource_usage)?,
            final_worker_seq: p.final_worker_seq,
        }),
        PbPayload::NodeAvailable(_) => EventPayload::NodeAvailable(NodeAvailablePayload {}),
        PbPayload::EventsDiscarded(p) => EventPayload::EventsDiscarded(EventsDiscardedPayload {
            stream_id: id(&p.stream_id, "streamId")?,
            from_seq: p.from_seq,
            to_seq: p.to_seq,
            reason: word(&p.reason, "reason")?,
        }),
    })
}

/// `None` only for `NODE_HEARTBEAT`, which has no oneof arm: it is a transport message.
fn payload_to_proto(p: &EventPayload) -> Option<PbPayload> {
    Some(match p {
        EventPayload::NodeHeartbeat(_) => return None,
        EventPayload::NodeRegistered(p) => PbPayload::NodeRegistered(pb::NodeRegisteredPayload {
            kind: p.kind.as_str().into(),
            owner_user_id: p.owner_user_id.map(|i| i.to_string()),
            cert_serial: p.cert_serial.clone(),
        }),
        EventPayload::NodeUnavailable(p) => {
            PbPayload::NodeUnavailable(pb::NodeUnavailablePayload {
                reason: p.reason.as_str().into(),
            })
        }
        EventPayload::TaskCreated(p) => PbPayload::TaskCreated(pb::TaskCreatedPayload {
            task_key: p.task_key.clone(),
            depends_on: p.depends_on.clone(),
        }),
        EventPayload::TaskDispatched(p) => PbPayload::TaskDispatched(pb::TaskDispatchedPayload {
            node_id: p.node_id.to_string(),
            attempt: p.attempt,
            command_id: p.command_id.to_string(),
            lease_expires_at: Some(timestamp_to_proto(p.lease_expires_at)),
        }),
        EventPayload::TaskAccepted(p) => PbPayload::TaskAccepted(pb::TaskAcceptedPayload {
            command_id: p.command_id.to_string(),
        }),
        EventPayload::TaskRejected(p) => PbPayload::TaskRejected(pb::TaskRejectedPayload {
            command_id: p.command_id.to_string(),
            reason: p.reason.as_str().into(),
        }),
        EventPayload::ExecutionStarted(p) => {
            PbPayload::ExecutionStarted(pb::ExecutionStartedPayload {
                framework_id: p.framework_id.to_string(),
                adapter_version: p.adapter_version.clone(),
                credential_mode: p.credential_mode.as_str().into(),
            })
        }
        EventPayload::ExecutionProgress(p) => {
            PbPayload::ExecutionProgress(pb::ExecutionProgressPayload {
                kind: p.kind.as_str().into(),
                turns: p.turns,
                input_tokens: p.input_tokens,
                output_tokens: p.output_tokens,
                tool_calls: p.tool_calls,
                host: p.host.clone(),
                port: p.port.map(u32::from),
                denials: p.denials,
            })
        }
        EventPayload::ExecutionWaiting(p) => {
            PbPayload::ExecutionWaiting(pb::ExecutionWaitingPayload {
                reason: p.reason.as_str().into(),
                approval_request_id: p.approval_request_id.to_string(),
            })
        }
        EventPayload::ExecutionCompleted(p) => {
            PbPayload::ExecutionCompleted(pb::ExecutionCompletedPayload {
                output: Some(json_to_pb(&p.output)),
                usage: p.usage.as_ref().map(usage_to_pb),
            })
        }
        EventPayload::ExecutionFailed(p) => {
            PbPayload::ExecutionFailed(pb::ExecutionFailedPayload {
                error: Some(pb::ErrorInfo {
                    code: p.error.code.clone(),
                    message: p.error.message.clone(),
                }),
                worker_spawned: p.worker_spawned,
                final_worker_seq: p.final_worker_seq,
                exit_code: p.exit_code,
                signal: p.signal.clone(),
                reason: p.reason.clone(),
            })
        }
        EventPayload::ExecutionCancelled(p) => {
            PbPayload::ExecutionCancelled(pb::ExecutionCancelledPayload {
                confirmed: p.confirmed,
                final_worker_seq: p.final_worker_seq,
            })
        }
        EventPayload::AgentStarted(p) => PbPayload::AgentStarted(pb::AgentStartedPayload {
            cli_version: p.cli_version.clone(),
            model: p.model.clone(),
            capabilities: p.capabilities.clone(),
        }),
        EventPayload::AgentToolCall(p) => PbPayload::AgentToolCall(pb::AgentToolCallPayload {
            tool_name: p.tool_name.clone(),
            arguments_excerpt: p.arguments_excerpt.clone(),
            result_excerpt: p.result_excerpt.clone(),
            truncated: p.truncated,
            original_bytes: p.original_bytes,
            policy_decision: p.policy_decision.as_str().into(),
            outcome: p.outcome.as_str().into(),
            duration_ms: p.duration_ms,
        }),
        EventPayload::AgentDelegated(p) => PbPayload::AgentDelegated(pb::AgentDelegatedPayload {
            child_execution_id: p.child_execution_id.to_string(),
            parent_execution_id: p.parent_execution_id.to_string(),
            purpose: p.purpose.clone(),
            subagent_name: p.subagent_name.clone(),
            delegation_ref: p.delegation_ref.clone(),
        }),
        EventPayload::AgentCompleted(p) => PbPayload::AgentCompleted(pb::AgentCompletedPayload {
            execution_id: p.execution_id.to_string(),
            status: p.status.as_str().into(),
            usage: p.usage.as_ref().map(usage_to_pb),
        }),
        EventPayload::EvidenceCreated(p) => {
            PbPayload::EvidenceCreated(pb::EvidenceCreatedPayload {
                logical_path: p.logical_path.clone(),
                sha256: p.sha256.clone(),
                size_bytes: p.size_bytes,
                media_type: p.media_type.clone(),
            })
        }
        EventPayload::ApprovalRequired(p) => {
            PbPayload::ApprovalRequired(pb::ApprovalRequiredPayload {
                approval_request_id: p.approval_request_id.to_string(),
                kind: p.kind.as_str().into(),
                command_preview: p.command_preview.clone(),
                cwd: p.cwd.clone(),
                command_sha256: p.command_sha256.clone(),
            })
        }
        EventPayload::ApprovalGranted(p) => {
            PbPayload::ApprovalGranted(pb::ApprovalGrantedPayload {
                approval_id: p.approval_id.to_string(),
                approver_user_id: p.approver_user_id.to_string(),
            })
        }
        EventPayload::ApprovalRejected(p) => {
            PbPayload::ApprovalRejected(pb::ApprovalRejectedPayload {
                approval_id: p.approval_id.to_string(),
                reason: p.reason.as_str().into(),
                approver_user_id: p.approver_user_id.map(|i| i.to_string()),
            })
        }
        EventPayload::WorkflowRunStateChanged(p) => {
            PbPayload::WorkflowRunStateChanged(pb::WorkflowRunStateChangedPayload {
                from: p.from.map(|s| s.as_str().into()),
                to: p.to.as_str().into(),
                sub_state: p.sub_state.map(|s| s.as_str().into()),
                reason: p.reason.clone(),
                actor: Some(actor_to_pb(&p.actor)),
                cancel_requested: p.cancel_requested,
            })
        }
        EventPayload::WorkflowTaskStateChanged(p) => {
            PbPayload::WorkflowTaskStateChanged(pb::WorkflowTaskStateChangedPayload {
                task_id: p.task_id.to_string(),
                from: p.from.map(|s| s.as_str().into()),
                to: p.to.as_str().into(),
                execution_id: p.execution_id.map(|i| i.to_string()),
                attempt: p.attempt,
                reason: p.reason.clone(),
                actor: Some(actor_to_pb(&p.actor)),
            })
        }
        EventPayload::ExecutionLeaseExpired(p) => {
            PbPayload::ExecutionLeaseExpired(pb::ExecutionLeaseExpiredPayload {
                node_id: p.node_id.to_string(),
                decision: p.decision.as_str().into(),
            })
        }
        EventPayload::WorkerStarted(p) => PbPayload::WorkerStarted(pb::WorkerStartedPayload {
            worker_id: p.worker_id.to_string(),
            isolation: p.isolation.as_str().into(),
            pid: p.pid,
            ignored_entries: p.ignored_entries,
        }),
        EventPayload::WorkerExited(p) => PbPayload::WorkerExited(pb::WorkerExitedPayload {
            worker_id: p.worker_id.to_string(),
            exit_code: p.exit_code,
            signal: p.signal.clone(),
            duration_ms: p.duration_ms,
            resource_usage: p.resource_usage.as_ref().map(usage_to_pb),
            final_worker_seq: p.final_worker_seq,
        }),
        EventPayload::NodeAvailable(_) => PbPayload::NodeAvailable(pb::NodeAvailablePayload {}),
        EventPayload::EventsDiscarded(p) => {
            PbPayload::EventsDiscarded(pb::EventsDiscardedPayload {
                stream_id: p.stream_id.to_string(),
                from_seq: p.from_seq,
                to_seq: p.to_seq,
                reason: p.reason.as_str().into(),
            })
        }
    })
}

/// The JSON that `platform_event.payload` stores: the protobuf JSON mapping (`pbjson` 0.9) of the
/// payload message, lowerCamelCase, `uint64` as a string, default values omitted (D8).
pub fn payload_to_json(p: &EventPayload) -> Value {
    let Some(p) = payload_to_proto(p) else {
        // NODE_HEARTBEAT: not stored, but the transport message has a JSON form too.
        return match p {
            EventPayload::NodeHeartbeat(h) => ser(&heartbeat_to_proto(h)),
            _ => Value::Null,
        };
    };
    match &p {
        PbPayload::NodeRegistered(m) => ser(m),
        PbPayload::NodeUnavailable(m) => ser(m),
        PbPayload::TaskCreated(m) => ser(m),
        PbPayload::TaskDispatched(m) => ser(m),
        PbPayload::TaskAccepted(m) => ser(m),
        PbPayload::TaskRejected(m) => ser(m),
        PbPayload::ExecutionStarted(m) => ser(m),
        PbPayload::ExecutionProgress(m) => ser(m),
        PbPayload::ExecutionWaiting(m) => ser(m),
        PbPayload::ExecutionCompleted(m) => ser(m),
        PbPayload::ExecutionFailed(m) => ser(m),
        PbPayload::ExecutionCancelled(m) => ser(m),
        PbPayload::AgentStarted(m) => ser(m),
        PbPayload::AgentToolCall(m) => ser(m),
        PbPayload::AgentDelegated(m) => ser(m),
        PbPayload::AgentCompleted(m) => ser(m),
        PbPayload::EvidenceCreated(m) => ser(m),
        PbPayload::ApprovalRequired(m) => ser(m),
        PbPayload::ApprovalGranted(m) => ser(m),
        PbPayload::ApprovalRejected(m) => ser(m),
        PbPayload::WorkflowRunStateChanged(m) => ser(m),
        PbPayload::WorkflowTaskStateChanged(m) => ser(m),
        PbPayload::ExecutionLeaseExpired(m) => ser(m),
        PbPayload::WorkerStarted(m) => ser(m),
        PbPayload::WorkerExited(m) => ser(m),
        PbPayload::NodeAvailable(m) => ser(m),
        PbPayload::EventsDiscarded(m) => ser(m),
    }
}

/// Reads a stored payload. `t` selects the message; `NODE_HEARTBEAT` is never stored and is refused.
/// Strict: an unknown field, a wrong type, an unknown word, and a malformed id are all errors. The one exception (D21): an integer outside
/// +-(2^53 - 1) is read as a float, because `jsonb` rewrites an exponent number as an integer.
pub fn payload_from_json(t: EventType, mut v: Value) -> Result<EventPayload, ConvertError> {
    floatify_big_integers(&mut v);
    let p = match t {
        EventType::NodeHeartbeat => return Err(EventError::HeartbeatNotStored.into()),
        EventType::NodeRegistered => PbPayload::NodeRegistered(de(v)?),
        EventType::NodeUnavailable => PbPayload::NodeUnavailable(de(v)?),
        EventType::TaskCreated => PbPayload::TaskCreated(de(v)?),
        EventType::TaskDispatched => PbPayload::TaskDispatched(de(v)?),
        EventType::TaskAccepted => PbPayload::TaskAccepted(de(v)?),
        EventType::TaskRejected => PbPayload::TaskRejected(de(v)?),
        EventType::ExecutionStarted => PbPayload::ExecutionStarted(de(v)?),
        EventType::ExecutionProgress => PbPayload::ExecutionProgress(de(v)?),
        EventType::ExecutionWaiting => PbPayload::ExecutionWaiting(de(v)?),
        EventType::ExecutionCompleted => PbPayload::ExecutionCompleted(de(v)?),
        EventType::ExecutionFailed => PbPayload::ExecutionFailed(de(v)?),
        EventType::ExecutionCancelled => PbPayload::ExecutionCancelled(de(v)?),
        EventType::AgentStarted => PbPayload::AgentStarted(de(v)?),
        EventType::AgentToolCall => PbPayload::AgentToolCall(de(v)?),
        EventType::AgentDelegated => PbPayload::AgentDelegated(de(v)?),
        EventType::AgentCompleted => PbPayload::AgentCompleted(de(v)?),
        EventType::EvidenceCreated => PbPayload::EvidenceCreated(de(v)?),
        EventType::ApprovalRequired => PbPayload::ApprovalRequired(de(v)?),
        EventType::ApprovalGranted => PbPayload::ApprovalGranted(de(v)?),
        EventType::ApprovalRejected => PbPayload::ApprovalRejected(de(v)?),
        EventType::WorkflowRunStateChanged => PbPayload::WorkflowRunStateChanged(de(v)?),
        EventType::WorkflowTaskStateChanged => PbPayload::WorkflowTaskStateChanged(de(v)?),
        EventType::ExecutionLeaseExpired => PbPayload::ExecutionLeaseExpired(de(v)?),
        EventType::WorkerStarted => PbPayload::WorkerStarted(de(v)?),
        EventType::WorkerExited => PbPayload::WorkerExited(de(v)?),
        EventType::NodeAvailable => PbPayload::NodeAvailable(de(v)?),
        EventType::EventsDiscarded => PbPayload::EventsDiscarded(de(v)?),
    };
    payload_from_proto(p)
}

// ---- events ----

/// Wire event to domain event. `kind` is the kind of the stream the event arrived on; the caller
/// knows it. `recordedAt` is ignored (D26). Everything that needs no database is checked by `PlatformEvent::new` (D2).
pub fn event_from_proto(
    e: pb::PlatformEvent,
    kind: StreamKind,
) -> Result<PlatformEvent, ConvertError> {
    let event_type = event_type_from_pb(e.event_type)?;
    let source = e.source.ok_or(ConvertError::Missing("source"))?;
    let payload = payload_from_proto(e.payload.ok_or(ConvertError::Missing("payload"))?)?;
    let envelope = EventEnvelope {
        event_id: id::<EventId>(&e.event_id, "eventId")?,
        event_type,
        schema_version: e.schema_version,
        organization_id: id::<OrganizationId>(&e.organization_id, "organizationId")?,
        workspace_id: opt_id::<WorkspaceId>(e.workspace_id, "workspaceId")?,
        project_id: opt_id::<ProjectId>(e.project_id, "projectId")?,
        workflow_run_id: opt_id::<WorkflowRunId>(e.workflow_run_id, "workflowRunId")?,
        task_id: opt_id::<WorkflowTaskId>(e.task_id, "taskId")?,
        execution_id: opt_id::<AgentExecutionId>(e.execution_id, "executionId")?,
        node_id: opt_id::<NodeId>(e.node_id, "nodeId")?,
        worker_id: opt_id::<WorkerId>(e.worker_id, "workerId")?,
        stream_id: id::<StreamId>(&e.stream_id, "streamId")?,
        sequence: e.sequence,
        fence: e.fence,
        occurred_at: timestamp(e.occurred_at, "occurredAt")?,
        // D26: the control plane sets `recordedAt` at insert; the producer's value is ignored.
        recorded_at: None,
        source: EventSource {
            kind: word(&source.r#type, "source.type")?,
            id: source.id,
        },
        correlation_id: parse_uuid(&e.correlation_id, "correlationId")?,
        causation_id: e
            .causation_id
            .map(|s| parse_uuid(&s, "causationId"))
            .transpose()?,
    };
    Ok(PlatformEvent::new(envelope, payload, kind)?)
}

/// Domain event to wire event. Cannot fail: a `PlatformEvent` is already valid.
pub fn event_to_proto(e: &PlatformEvent) -> pb::PlatformEvent {
    let v = e.envelope();
    pb::PlatformEvent {
        event_id: v.event_id.to_string(),
        event_type: event_type_to_pb(v.event_type) as i32,
        schema_version: v.schema_version,
        organization_id: v.organization_id.to_string(),
        workspace_id: v.workspace_id.map(|i| i.to_string()),
        project_id: v.project_id.map(|i| i.to_string()),
        workflow_run_id: v.workflow_run_id.map(|i| i.to_string()),
        task_id: v.task_id.map(|i| i.to_string()),
        execution_id: v.execution_id.map(|i| i.to_string()),
        node_id: v.node_id.map(|i| i.to_string()),
        worker_id: v.worker_id.map(|i| i.to_string()),
        stream_id: v.stream_id.to_string(),
        sequence: v.sequence,
        fence: v.fence,
        occurred_at: Some(timestamp_to_proto(v.occurred_at)),
        recorded_at: v.recorded_at.map(timestamp_to_proto),
        source: Some(pb::EventSource {
            r#type: v.source.kind.as_str().into(),
            id: v.source.id.clone(),
        }),
        correlation_id: v.correlation_id.to_string(),
        causation_id: v.causation_id.map(|u| u.to_string()),
        payload: payload_to_proto(e.payload()),
    }
}

// ---- heartbeat ----

pub fn heartbeat_from_proto(h: pb::Heartbeat) -> Result<Heartbeat, ConvertError> {
    let c = h.capacity.ok_or(ConvertError::Missing("capacity"))?;
    Ok(Heartbeat {
        capacity: Capacity {
            max_workers: c.max_workers,
            running_workers: c.running_workers,
            waiting_approval: c.waiting_approval,
            spool_used_percent: c.spool_used_percent,
            disk_free_bytes: c.disk_free_bytes,
            health: word(&c.health, "capacity.health")?,
            health_reasons: c
                .health_reasons
                .iter()
                .map(|r| word(r, "capacity.healthReasons"))
                .collect::<Res<_>>()?,
        },
        running: h
            .running
            .into_iter()
            .map(|r| {
                Ok(RunningExecution {
                    execution_id: id(&r.execution_id, "running.executionId")?,
                    fence: r.fence,
                    worker_id: opt_id(r.worker_id, "running.workerId")?,
                })
            })
            .collect::<Res<_>>()?,
    })
}

pub fn heartbeat_to_proto(h: &Heartbeat) -> pb::Heartbeat {
    pb::Heartbeat {
        capacity: Some(pb::Capacity {
            max_workers: h.capacity.max_workers,
            running_workers: h.capacity.running_workers,
            waiting_approval: h.capacity.waiting_approval,
            spool_used_percent: h.capacity.spool_used_percent,
            disk_free_bytes: h.capacity.disk_free_bytes,
            health: h.capacity.health.as_str().into(),
            health_reasons: h
                .capacity
                .health_reasons
                .iter()
                .map(|r| r.as_str().into())
                .collect(),
        }),
        running: h
            .running
            .iter()
            .map(|r| pb::RunningExecution {
                execution_id: r.execution_id.to_string(),
                fence: r.fence,
                worker_id: r.worker_id.map(|i| i.to_string()),
            })
            .collect(),
    }
}

// ---- commands ----

/// The payload copies of `executionId` and `fence` must equal the envelope (D7). `execution_field`
/// and `fence_field` name the copy in the error.
fn same_target(
    envelope_execution: AgentExecutionId,
    envelope_fence: u64,
    (execution_id, fence): (&str, u64),
    (execution_field, fence_field): (&'static str, &'static str),
) -> Res<()> {
    if id::<AgentExecutionId>(execution_id, execution_field)? != envelope_execution {
        Err(ConvertError::Mismatch(execution_field))
    } else if fence != envelope_fence {
        Err(ConvertError::Mismatch(fence_field))
    } else {
        Ok(())
    }
}

/// D30: the input copies of facts that the hashed snapshot owns must equal the snapshot. Tools and
/// permissions are a projection with no check here: only the snapshot is enforced (WB-001 D30).
fn input_matches_snapshot(input: &pb::AgentExecutionInput, snapshot: &PolicySnapshot) -> Res<()> {
    if id::<wb_domain::ids::ExecutionPolicySnapshotId>(
        &input.policy_snapshot_id,
        "input.policySnapshotId",
    )? != snapshot.id
    {
        Err(ConvertError::Mismatch("input.policySnapshotId"))
    } else if input.credential_mode != snapshot.credential.mode.as_str() {
        Err(ConvertError::Mismatch("input.credentialMode"))
    } else {
        Ok(())
    }
}

/// `PolicySnapshot::from_json` quotes serde's message, which can quote input text: keep the class
/// of the error and drop the text.
fn snapshot_from_bytes(bytes: &[u8]) -> Res<PolicySnapshot> {
    PolicySnapshot::from_json(bytes).map_err(|e| match e {
        PolicyError::Json(_) => CommandError::Policy(PolicyError::Json("malformed".into())).into(),
        e => CommandError::Policy(e).into(),
    })
}

/// Wire command to domain command. The type must be one of the four with a payload, the payload
/// must be the one the type names, and every copy of `executionId` and `fence` must equal the
/// envelope (D7), including the copy inside `AgentExecutionInput` of `DISPATCH_TASK`. For
/// `DISPATCH_TASK`, `input.policySnapshotId` and `input.credentialMode` must equal the carried
/// snapshot (D30).
pub fn command_from_proto(c: pb::Command) -> Result<Command, ConvertError> {
    let command_type = command_type_from_pb(c.command_type)?;
    let payload = c.payload.ok_or(ConvertError::Missing("payload"))?;
    let payload_type = match &payload {
        pb::command::Payload::DispatchTask(_) => CommandType::DispatchTask,
        pb::command::Payload::CancelExecution(_) => CommandType::CancelExecution,
        pb::command::Payload::StopWorker(_) => CommandType::StopWorker,
        pb::command::Payload::ResolveApproval(_) => CommandType::ResolveApproval,
    };
    if payload_type != command_type {
        return Err(ConvertError::Mismatch("payload"));
    }

    let execution_id: AgentExecutionId = id(
        &c.execution_id.ok_or(ConvertError::Missing("executionId"))?,
        "executionId",
    )?;
    let fence = c.fence.ok_or(ConvertError::Missing("fence"))?;
    let auth = c
        .authorization
        .ok_or(ConvertError::Missing("authorization"))?;
    let actor = auth
        .actor
        .ok_or(ConvertError::Missing("authorization.actor"))?;
    let actor = match actor.r#type.as_str() {
        "user" => command::Actor::User(id(&actor.id, "authorization.actor.id")?),
        "system" => command::Actor::System(actor.id),
        _ => return Err(ConvertError::Unknown("authorization.actor.type")),
    };
    let envelope = CommandEnvelope {
        command_id: id::<CommandId>(&c.command_id, "commandId")?,
        idempotency_key: c.idempotency_key,
        node_id: id::<NodeId>(&c.node_id, "nodeId")?,
        execution_id,
        fence,
        issued_at: command_timestamp(c.issued_at, "issuedAt")?,
        deadline: command_timestamp(c.deadline, "deadline")?,
        authorization: Authorization {
            actor,
            on_behalf_of: opt_id::<UserId>(auth.on_behalf_of, "authorization.onBehalfOf")?,
            policy_snapshot_id: opt_id(auth.policy_snapshot_id, "authorization.policySnapshotId")?,
            reason: auth.reason,
        },
        correlation_id: parse_uuid(&c.correlation_id, "correlationId")?,
        causation_id: c
            .causation_id
            .map(|s| parse_uuid(&s, "causationId"))
            .transpose()?,
    };

    let payload = match payload {
        pb::command::Payload::DispatchTask(p) => {
            let input = p.input.ok_or(ConvertError::Missing("input"))?;
            same_target(
                execution_id,
                fence,
                (&input.execution_id, input.fence),
                ("input.executionId", "input.fence"),
            )?;
            let policy_snapshot = snapshot_from_bytes(&p.policy_snapshot)?;
            input_matches_snapshot(&input, &policy_snapshot)?;
            CommandPayload::DispatchTask(Box::new(DispatchTaskPayload {
                organization_id: required_id(&p.organization_id, "organizationId")?,
                workspace_id: required_id(&p.workspace_id, "workspaceId")?,
                project_id: required_id(&p.project_id, "projectId")?,
                // D8: the stored form of the input is what `pbjson` writes for the message.
                input: serde_json::to_value(&input).map_err(|_| ConvertError::Invalid("input"))?,
                policy_snapshot,
                policy_hash: p.policy_snapshot_hash,
                secret_refs: p
                    .secret_ref_ids
                    .iter()
                    .map(|s| id::<SecretRefId>(s, "secretRefIds"))
                    .collect::<Res<_>>()?,
                workspace: p
                    .workspace
                    .map(|w| WorkspaceDescriptor {
                        repo_path: w.repo_path,
                        repo_url: w.repo_url,
                        revision: w.revision,
                    })
                    .ok_or(ConvertError::Missing("workspace"))?,
                lease_ms: p.lease_ms,
                grace_ms: p.grace_ms,
                kill_grace_ms: p.kill_grace_ms,
                credential_injection: word::<CredentialInjection>(
                    &p.credential_injection,
                    "credentialInjection",
                )?,
            }))
        }
        pb::command::Payload::CancelExecution(p) => {
            same_target(
                execution_id,
                fence,
                (&p.execution_id, p.fence),
                ("executionId", "fence"),
            )?;
            CommandPayload::CancelExecution(CancelExecutionPayload {
                grace_ms: p.grace_ms,
                kill_grace_ms: p.kill_grace_ms,
                reason: word::<CancelReason>(&p.reason, "reason")?,
            })
        }
        pb::command::Payload::StopWorker(p) => {
            same_target(
                execution_id,
                fence,
                (&p.execution_id, p.fence),
                ("executionId", "fence"),
            )?;
            CommandPayload::StopWorker(StopWorkerPayload {
                worker_id: id::<WorkerId>(&p.worker_id, "workerId")?,
                reason: word::<StopWorkerReason>(&p.reason, "reason")?,
            })
        }
        pb::command::Payload::ResolveApproval(p) => {
            same_target(
                execution_id,
                fence,
                (&p.execution_id, p.fence),
                ("executionId", "fence"),
            )?;
            CommandPayload::ResolveApproval(ResolveApprovalPayload {
                approval_id: id::<ApprovalId>(&p.approval_id, "approvalId")?,
                approval_request_id: parse_uuid(&p.approval_request_id, "approvalRequestId")?,
                decision: word::<ApprovalDecision>(&p.decision, "decision")?,
                reason: p.reason,
                command_sha256: p.command_sha256,
            })
        }
    };
    Ok(Command::new(envelope, payload)?)
}

/// Domain command to wire command. Fallible (D8): the `input` of `DISPATCH_TASK` is domain JSON and
/// must parse as `AgentExecutionInput` (strict: unknown field or wrong type is an error; D21: an
/// integer outside +-(2^53 - 1) in a free-form field is read as a float, as `jsonb` re-renders one), its `executionId` and `fence` must equal the
/// envelope, and its `policySnapshotId` and `credentialMode` must equal the carried snapshot (D30),
/// so that `command_from_proto` accepts the result.
pub fn command_to_proto(c: &Command) -> Result<pb::Command, ConvertError> {
    let e = c.envelope();
    let payload = match c.payload() {
        CommandPayload::DispatchTask(p) => {
            // D21: the stored input went through `jsonb`, which re-renders a large float as an integer.
            let mut stored = p.input.clone();
            floatify_big_integers(&mut stored);
            let input: pb::AgentExecutionInput =
                serde_json::from_value(stored).map_err(|_| ConvertError::Invalid("input"))?;
            same_target(
                e.execution_id,
                e.fence,
                (&input.execution_id, input.fence),
                ("input.executionId", "input.fence"),
            )?;
            input_matches_snapshot(&input, &p.policy_snapshot)?;
            pb::command::Payload::DispatchTask(pb::DispatchTaskPayload {
                organization_id: p.organization_id.to_string(),
                workspace_id: p.workspace_id.to_string(),
                project_id: p.project_id.to_string(),
                input: Some(input),
                policy_snapshot: p.policy_snapshot.to_json(),
                policy_snapshot_hash: p.policy_hash.clone(),
                secret_ref_ids: p.secret_refs.iter().map(|s| s.to_string()).collect(),
                workspace: Some(pb::WorkspaceDescriptor {
                    repo_path: p.workspace.repo_path.clone(),
                    repo_url: p.workspace.repo_url.clone(),
                    revision: p.workspace.revision.clone(),
                }),
                lease_ms: p.lease_ms,
                grace_ms: p.grace_ms,
                kill_grace_ms: p.kill_grace_ms,
                credential_injection: p.credential_injection.as_str().into(),
            })
        }
        CommandPayload::CancelExecution(p) => {
            pb::command::Payload::CancelExecution(pb::CancelExecutionPayload {
                execution_id: e.execution_id.to_string(),
                fence: e.fence,
                grace_ms: p.grace_ms,
                kill_grace_ms: p.kill_grace_ms,
                reason: p.reason.as_str().into(),
            })
        }
        CommandPayload::StopWorker(p) => pb::command::Payload::StopWorker(pb::StopWorkerPayload {
            worker_id: p.worker_id.to_string(),
            execution_id: e.execution_id.to_string(),
            fence: e.fence,
            reason: p.reason.as_str().into(),
        }),
        CommandPayload::ResolveApproval(p) => {
            pb::command::Payload::ResolveApproval(pb::ResolveApprovalPayload {
                approval_id: p.approval_id.to_string(),
                approval_request_id: p.approval_request_id.to_string(),
                execution_id: e.execution_id.to_string(),
                fence: e.fence,
                decision: p.decision.as_str().into(),
                reason: p.reason.clone(),
                command_sha256: p.command_sha256.clone(),
            })
        }
    };
    let actor = match &e.authorization.actor {
        command::Actor::User(u) => pb::Actor {
            r#type: "user".into(),
            id: u.to_string(),
        },
        command::Actor::System(s) => pb::Actor {
            r#type: "system".into(),
            id: s.clone(),
        },
    };
    Ok(pb::Command {
        command_id: e.command_id.to_string(),
        command_type: command_type_to_pb(c.command_type()) as i32,
        idempotency_key: e.idempotency_key.clone(),
        node_id: e.node_id.to_string(),
        execution_id: Some(e.execution_id.to_string()),
        fence: Some(e.fence),
        issued_at: Some(timestamp_to_proto(e.issued_at.as_offset_date_time())),
        deadline: Some(timestamp_to_proto(e.deadline.as_offset_date_time())),
        authorization: Some(pb::CommandAuthorization {
            actor: Some(actor),
            on_behalf_of: e.authorization.on_behalf_of.map(|u| u.to_string()),
            policy_snapshot_id: e.authorization.policy_snapshot_id.map(|i| i.to_string()),
            reason: e.authorization.reason.clone(),
        }),
        correlation_id: e.correlation_id.to_string(),
        causation_id: e.causation_id.map(|u| u.to_string()),
        payload: Some(payload),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use event::{
        ApprovalKind, ApprovalRejectReason, DegradedReason, DiscardReason, LeaseDecision,
        NodeHealth, OutputStatus, PolicyDecision, ProgressKind, TaskRejectedReason, ToolOutcome,
        UsageAttribution, WaitingReason,
    };
    use serde_json::json;
    use wb_domain::event;
    use wb_domain::state::{RunSubState, WorkflowRunState, WorkflowTaskState};
    use wb_domain::values::{AgentFrameworkId, CredentialMode, IsolationProfile, NodeKind};

    fn u(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    // ---- WB-010: the scope of a dispatch, and the adapter types on the wire ----

    #[test]
    fn the_adapter_types_read_the_input_as_the_wire_carries_it() {
        let object = |v: Value| -> pbjson_types::Struct { serde_json::from_value(v).unwrap() };
        let wire = pb::AgentExecutionInput {
            execution_id: u(1).to_string(),
            task_id: u(2).to_string(),
            agent_definition_id: u(3).to_string(),
            tools: vec![object(
                json!({"name": "fs.read", "kind": "framework_builtin",
                                      "approval": "never", "timeoutMs": 5000}),
            )],
            permissions: vec![object(json!({"resource": "tool", "target": "fs.read",
                                            "access": "use", "effect": "allow"}))],
            timeout_ms: 60_000,
            attempt: 1,
            fence: 3,
            policy_snapshot_id: u(4).to_string(),
            credential_mode: "api-key".into(),
            agent_definition: Some(pb::AgentDefinitionSpec {
                version: 1,
                framework_id: "claude-code".into(),
                max_turns: Some(2),
                subagents: vec![pb::SubagentSpec {
                    name: "r".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        let stored = serde_json::to_value(&wire).unwrap();
        let input: wb_domain::adapter::AgentExecutionInput =
            serde_json::from_value(stored).unwrap();
        assert_eq!(
            (input.timeout_ms, input.attempt, input.fence),
            (60_000, 1, 3)
        );
        assert_eq!(input.tools[0].timeout_ms, Some(5000));
        assert_eq!(input.permissions.len(), 1);
        assert_eq!(input.agent_definition.subagents[0].name, "r");
    }

    // ---- D8 proof: integers inside free-form fields ----

    /// The real behaviour of `pbjson` 0.9 for numbers in `Struct` and `Value` (D8 note):
    /// every number is read as `f64`, written back as a float (`1` -> `1.0`), and an integer of
    /// 2^53 or more is refused when `pbjson` reads JSON.
    #[test]
    fn integers_in_free_form_fields_come_back_as_floats() {
        let out = json!({"count": 1, "ratio": 1.5, "list": [2, -3], "nested": {"n": 0}});
        let payload = EventPayload::ExecutionCompleted(ExecutionCompletedPayload {
            output: out.clone(),
            usage: None,
        });
        let stored = payload_to_json(&payload);
        // Stored form: floats, written as `1.0`.
        assert_eq!(
            stored,
            json!({"output": {"count": 1.0, "ratio": 1.5, "list": [2.0, -3.0], "nested": {"n": 0.0}}})
        );
        assert!(stored["output"]["count"].is_f64());
        assert!(!stored["output"]["count"].is_i64());
        assert_eq!(
            stored.to_string(),
            r#"{"output":{"count":1.0,"list":[2.0,-3.0],"nested":{"n":0.0},"ratio":1.5}}"#
        );
        // Read back: the domain value is the float form, not the original (1 != 1.0 in serde_json).
        let back = payload_from_json(EventType::ExecutionCompleted, stored).unwrap();
        let EventPayload::ExecutionCompleted(back) = back else {
            panic!("wrong variant")
        };
        assert_ne!(back.output, out);
        assert_eq!(
            back.output,
            json!({"count": 1.0, "ratio": 1.5, "list": [2.0, -3.0], "nested": {"n": 0.0}})
        );
        // Once in float form it is a fixed point.
        let again = payload_to_json(&EventPayload::ExecutionCompleted(back.clone()));
        assert_eq!(
            payload_from_json(EventType::ExecutionCompleted, again).unwrap(),
            EventPayload::ExecutionCompleted(back)
        );
    }

    #[test]
    fn integers_of_2_pow_53_or_more_are_read_as_floats_and_cast_on_write() {
        // Read (D21): an integer outside +-(2^53 - 1) is rewritten as a float before `pbjson` reads it.
        for (big, want) in [
            (
                json!({"output": 9_007_199_254_740_992_u64}),
                json!(9_007_199_254_740_992.0_f64),
            ),
            (
                json!({"output": 18_446_744_073_709_551_615_u64}),
                json!(18_446_744_073_709_551_615_u64 as f64),
            ),
            (
                json!({"output": {"deep": [-9_007_199_254_740_992_i64]}}),
                json!({"deep": [-9_007_199_254_740_992.0_f64]}),
            ),
        ] {
            let Ok(EventPayload::ExecutionCompleted(got)) =
                payload_from_json(EventType::ExecutionCompleted, big)
            else {
                panic!("a big integer in a free-form field must be read as a float")
            };
            assert_eq!(got.output, want);
        }
        // 2^53 - 1 is accepted.
        assert!(
            payload_from_json(
                EventType::ExecutionCompleted,
                json!({"output": 9_007_199_254_740_991_u64})
            )
            .is_ok()
        );
        // Write: the cast to f64 cannot fail, so `event_to_proto` stays infallible.
        let p = EventPayload::ExecutionCompleted(ExecutionCompletedPayload {
            output: json!(9_007_199_254_740_993_u64),
            usage: None,
        });
        assert_eq!(
            payload_to_json(&p),
            json!({"output": 9_007_199_254_740_992.0_f64})
        );
    }

    /// D21 / review index 2: Postgres `jsonb` re-renders `1.765e+18` as the integer literal
    /// `1765000000000000000`. Re-render a stored payload that way and read it back.
    #[test]
    fn a_payload_re_rendered_by_jsonb_reads_back() {
        let p = EventPayload::ExecutionCompleted(ExecutionCompletedPayload {
            output: json!({"ts": 1.765e18, "n": 1e16, "small": 1.5, "neg": -1e17}),
            usage: None,
        });
        let stored = payload_to_json(&p);
        // serde_json writes the exponent form; jsonb turns it into integer literals (no exponent).
        let text = stored.to_string();
        assert!(text.contains("e+"), "{text}");
        let jsonb = text
            .replace("1.765e+18", "1765000000000000000")
            .replace("1e+16", "10000000000000000")
            .replace("-1e+17", "-100000000000000000");
        assert!(!jsonb.contains("e+"), "{jsonb}");
        let rendered: Value = serde_json::from_str(&jsonb).unwrap();
        assert!(rendered["output"]["ts"].is_u64());
        assert_eq!(
            payload_from_json(EventType::ExecutionCompleted, rendered).unwrap(),
            p
        );
        // Every number of a nested array and object is rewritten as well.
        let nested = json!({"output": {"a": [{"b": 1765000000000000000_u64}]}});
        assert!(payload_from_json(EventType::ExecutionCompleted, nested).is_ok());
    }

    #[test]
    fn nan_in_a_binary_struct_is_an_error_not_a_panic() {
        let p = PbPayload::ExecutionCompleted(pb::ExecutionCompletedPayload {
            output: Some(pbjson_types::Value::from(f64::NAN)),
            usage: None,
        });
        assert_eq!(payload_from_proto(p), Err(ConvertError::Invalid("value")));
    }

    #[test]
    fn null_and_absent_output_both_read_as_null() {
        let p = EventPayload::ExecutionCompleted(ExecutionCompletedPayload {
            output: Value::Null,
            usage: None,
        });
        let stored = payload_to_json(&p);
        assert_eq!(
            payload_from_json(EventType::ExecutionCompleted, stored).unwrap(),
            p
        );
        assert_eq!(
            payload_from_json(EventType::ExecutionCompleted, json!({})).unwrap(),
            p
        );
    }

    // ---- 27 payloads ----

    fn usage() -> ResourceUsage {
        ResourceUsage {
            wall_clock_ms: 1500,
            cpu_ms: Some(0),
            max_rss_bytes: Some(1 << 20),
            models: vec![ModelUsage {
                model: "m".into(),
                input_tokens: 10,
                output_tokens: 20,
            }],
            cost_micro_usd: Some(7),
            turns: Some(3),
            tool_calls: 4,
            tool_calls_denied: 1,
            subagents: 2,
            attribution: UsageAttribution::Exact,
        }
    }

    fn actor() -> Actor {
        Actor {
            kind: event::ActorKind::User,
            id: "someone".into(),
        }
    }

    fn payload_samples() -> Vec<EventPayload> {
        vec![
            EventPayload::NodeRegistered(NodeRegisteredPayload {
                kind: NodeKind::Personal,
                owner_user_id: Some(UserId::from_uuid(u(11))),
                cert_serial: "ab12".into(),
            }),
            EventPayload::NodeUnavailable(NodeUnavailablePayload {
                reason: event::NodeUnavailableReason::MissedHeartbeats,
            }),
            EventPayload::TaskCreated(TaskCreatedPayload {
                task_key: "build".into(),
                depends_on: vec!["a".into(), "b".into()],
            }),
            EventPayload::TaskDispatched(TaskDispatchedPayload {
                node_id: NodeId::from_uuid(u(12)),
                attempt: 3,
                command_id: CommandId::from_uuid(u(13)),
                lease_expires_at: OffsetDateTime::from_unix_timestamp(1_765_000_000).unwrap(),
            }),
            EventPayload::TaskAccepted(TaskAcceptedPayload {
                command_id: CommandId::from_uuid(u(13)),
            }),
            EventPayload::TaskRejected(TaskRejectedPayload {
                command_id: CommandId::from_uuid(u(13)),
                reason: TaskRejectedReason::Capacity,
            }),
            EventPayload::ExecutionStarted(ExecutionStartedPayload {
                framework_id: AgentFrameworkId::parse("claude-code").unwrap(),
                adapter_version: "1.2".into(),
                credential_mode: CredentialMode::CliLogin,
            }),
            EventPayload::ExecutionProgress(ExecutionProgressPayload {
                kind: ProgressKind::PolicyDenied,
                turns: Some(1),
                input_tokens: Some(2),
                output_tokens: Some(3),
                tool_calls: Some(4),
                host: Some("example.com".into()),
                port: Some(443),
                denials: Some(5),
            }),
            EventPayload::ExecutionWaiting(ExecutionWaitingPayload {
                reason: WaitingReason::Approval,
                approval_request_id: u(14),
            }),
            EventPayload::ExecutionCompleted(ExecutionCompletedPayload {
                output: json!({"summary": "ok", "score": 1.5, "tags": ["a", null, true]}),
                usage: Some(usage()),
            }),
            EventPayload::ExecutionFailed(ExecutionFailedPayload {
                error: ExecutionError {
                    code: "worker.orphaned".into(),
                    message: "gone".into(),
                },
                worker_spawned: Some(true),
                final_worker_seq: Some(9),
                exit_code: Some(-1),
                signal: Some("SIGKILL".into()),
                reason: Some("daemon_restart".into()),
            }),
            EventPayload::ExecutionCancelled(ExecutionCancelledPayload {
                confirmed: true,
                final_worker_seq: Some(0),
            }),
            EventPayload::AgentStarted(AgentStartedPayload {
                cli_version: "2.0".into(),
                model: "m".into(),
                capabilities: vec!["x".into()],
            }),
            EventPayload::AgentToolCall(AgentToolCallPayload {
                tool_name: "shell.exec".into(),
                arguments_excerpt: "ls".into(),
                result_excerpt: "".into(),
                truncated: true,
                original_bytes: Some(99),
                policy_decision: PolicyDecision::Denied,
                outcome: ToolOutcome::Interrupted,
                duration_ms: 12,
            }),
            EventPayload::AgentDelegated(AgentDelegatedPayload {
                child_execution_id: AgentExecutionId::from_uuid(u(15)),
                parent_execution_id: AgentExecutionId::from_uuid(u(16)),
                purpose: "review".into(),
                subagent_name: None,
                delegation_ref: None,
            }),
            EventPayload::AgentCompleted(AgentCompletedPayload {
                execution_id: AgentExecutionId::from_uuid(u(15)),
                status: OutputStatus::Failed,
                usage: Some(usage()),
            }),
            EventPayload::EvidenceCreated(EvidenceCreatedPayload {
                logical_path: "out/report.txt".into(),
                sha256: "0".repeat(64),
                size_bytes: 5,
                media_type: "text/plain".into(),
            }),
            EventPayload::ApprovalRequired(ApprovalRequiredPayload {
                approval_request_id: u(17),
                kind: ApprovalKind::ShellCommand,
                command_preview: "rm -rf x".into(),
                cwd: "/w".into(),
                command_sha256: "1".repeat(64),
            }),
            EventPayload::ApprovalGranted(ApprovalGrantedPayload {
                approval_id: ApprovalId::from_uuid(u(18)),
                approver_user_id: UserId::from_uuid(u(19)),
            }),
            EventPayload::ApprovalRejected(ApprovalRejectedPayload {
                approval_id: ApprovalId::from_uuid(u(18)),
                reason: ApprovalRejectReason::Expired,
                approver_user_id: None,
            }),
            EventPayload::WorkflowRunStateChanged(WorkflowRunStateChangedPayload {
                from: Some(WorkflowRunState::Created),
                to: WorkflowRunState::Validating,
                sub_state: Some(RunSubState::WaitingForApproval),
                reason: "r".into(),
                actor: actor(),
                cancel_requested: true,
            }),
            EventPayload::WorkflowTaskStateChanged(WorkflowTaskStateChangedPayload {
                task_id: WorkflowTaskId::from_uuid(u(20)),
                from: None,
                to: WorkflowTaskState::Pending,
                execution_id: Some(AgentExecutionId::from_uuid(u(15))),
                attempt: Some(2),
                reason: "r".into(),
                actor: Actor {
                    kind: event::ActorKind::System,
                    id: "orchestrator".into(),
                },
            }),
            EventPayload::ExecutionLeaseExpired(ExecutionLeaseExpiredPayload {
                node_id: NodeId::from_uuid(u(12)),
                decision: LeaseDecision::Fail,
            }),
            EventPayload::WorkerStarted(WorkerStartedPayload {
                worker_id: WorkerId::from_uuid(u(21)),
                isolation: IsolationProfile::Container,
                pid: 4242,
                ignored_entries: Some(7),
            }),
            EventPayload::WorkerExited(WorkerExitedPayload {
                worker_id: WorkerId::from_uuid(u(21)),
                exit_code: Some(0),
                signal: None,
                duration_ms: 1000,
                resource_usage: Some(usage()),
                final_worker_seq: 8,
            }),
            EventPayload::NodeAvailable(NodeAvailablePayload {}),
            EventPayload::EventsDiscarded(EventsDiscardedPayload {
                stream_id: StreamId::from_uuid(u(22)),
                from_seq: 4,
                to_seq: 9,
                reason: DiscardReason::Fenced,
            }),
        ]
    }

    #[test]
    fn the_27_payloads_round_trip_through_proto_and_json() {
        let samples = payload_samples();
        assert_eq!(samples.len(), 27);
        let mut types: Vec<EventType> = samples.iter().map(EventPayload::event_type).collect();
        types.sort_by_key(|t| t.as_str());
        types.dedup();
        assert_eq!(types.len(), 27, "one sample per stored type");
        for p in samples {
            let t = p.event_type();
            let via_proto = payload_from_proto(payload_to_proto(&p).unwrap()).unwrap();
            assert_eq!(via_proto, p, "proto {t}");
            let json = payload_to_json(&p);
            assert!(json.is_object(), "{t}");
            assert_eq!(payload_from_json(t, json).unwrap(), p, "json {t}");
        }
    }

    #[test]
    fn ignored_entries_absent_is_not_reported_and_never_zero() {
        let started = |n: Option<u64>| {
            EventPayload::WorkerStarted(WorkerStartedPayload {
                worker_id: WorkerId::from_uuid(u(21)),
                isolation: IsolationProfile::Process,
                pid: 1,
                ignored_entries: n,
            })
        };
        for n in [None, Some(0), Some(5)] {
            let p = started(n);
            assert_eq!(
                payload_from_proto(payload_to_proto(&p).unwrap()).unwrap(),
                p
            );
            let json = payload_to_json(&p);
            assert_eq!(
                payload_from_json(EventType::WorkerStarted, json).unwrap(),
                p
            );
        }
        // the stored JSON of a payload without the field has no key; an older row reads as `None`
        let none = payload_to_json(&started(None));
        assert!(none.get("ignoredEntries").is_none(), "{none}");
        assert_eq!(
            payload_from_json(EventType::WorkerStarted, none).unwrap(),
            started(None)
        );
        // 0 is a reported value and stays 0
        assert_eq!(
            payload_to_json(&started(Some(0)))["ignoredEntries"],
            json!("0")
        );
    }

    #[test]
    fn events_discarded_reason_takes_damaged_and_refuses_an_unknown_word() {
        let discarded = |reason: &str| {
            PbPayload::EventsDiscarded(pb::EventsDiscardedPayload {
                stream_id: u(22).to_string(),
                from_seq: 1,
                to_seq: 2,
                reason: reason.into(),
            })
        };
        for (word, want) in [
            ("fenced", DiscardReason::Fenced),
            ("rejected", DiscardReason::Rejected),
            ("damaged", DiscardReason::Damaged),
        ] {
            match payload_from_proto(discarded(word)).unwrap() {
                EventPayload::EventsDiscarded(p) => assert_eq!(p.reason, want),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(
            payload_from_proto(discarded("corrupt")),
            Err(ConvertError::Unknown("reason"))
        );
        assert_eq!(
            payload_from_proto(discarded("")),
            Err(ConvertError::Unknown("reason"))
        );
    }

    #[test]
    fn stored_json_is_protobuf_json_with_lower_camel_case_and_string_u64() {
        let p = &payload_samples()[3]; // TaskDispatched
        assert_eq!(
            payload_to_json(p),
            json!({
                "nodeId": u(12).to_string(),
                "attempt": "3",
                "commandId": u(13).to_string(),
                "leaseExpiresAt": "2025-12-06T05:46:40+00:00",
            })
        );
        // Closed vocabularies are the words of 06, not enum names.
        assert_eq!(
            payload_to_json(&payload_samples()[5]),
            json!({"commandId": u(13).to_string(), "reason": "capacity"})
        );
    }

    #[test]
    fn event_type_numbers_map_to_the_domain_names_for_all_28() {
        assert_eq!(EventType::ALL.len(), 28);
        for t in EventType::ALL {
            let p = event_type_to_pb(*t);
            assert_ne!(p, pb::EventType::Unspecified, "{t}");
            assert_eq!(event_type_from_pb(p as i32), Ok(*t));
        }
    }

    #[test]
    fn command_type_numbers_map_to_the_domain_names() {
        for t in [
            CommandType::DispatchTask,
            CommandType::CancelExecution,
            CommandType::StopWorker,
            CommandType::ResolveApproval,
        ] {
            assert_eq!(command_type_from_pb(command_type_to_pb(t) as i32), Ok(t));
        }
        assert_eq!(
            command_type_to_pb(CommandType::UploadArtifact),
            pb::CommandType::UploadArtifact
        );
    }

    // ---- payload rejections ----

    fn rejects(p: PbPayload) -> ConvertError {
        payload_from_proto(p).unwrap_err()
    }

    #[test]
    fn payload_rejects_unknown_words_bad_ids_and_missing_parts() {
        // Closed vocabulary.
        assert_eq!(
            rejects(PbPayload::TaskRejected(pb::TaskRejectedPayload {
                command_id: u(1).to_string(),
                reason: "bogus".into(),
            })),
            ConvertError::Unknown("reason")
        );
        // The empty string is not a word.
        assert_eq!(
            rejects(PbPayload::NodeUnavailable(pb::NodeUnavailablePayload {
                reason: String::new(),
            })),
            ConvertError::Unknown("reason")
        );
        // Malformed id, and a valid UUID in a non-canonical spelling.
        for bad in [
            "".to_string(),
            "not-a-uuid".to_string(),
            u(0xabcdef).to_string().to_uppercase(),
            u(0xabcdef).simple().to_string(),
            format!("{{{}}}", u(0xabcdef)),
        ] {
            assert_eq!(
                rejects(PbPayload::TaskAccepted(pb::TaskAcceptedPayload {
                    command_id: bad
                })),
                ConvertError::Invalid("commandId")
            );
        }
        // Required nested message.
        assert_eq!(
            rejects(PbPayload::ExecutionFailed(
                pb::ExecutionFailedPayload::default()
            )),
            ConvertError::Missing("error")
        );
        assert_eq!(
            rejects(PbPayload::WorkflowRunStateChanged(
                pb::WorkflowRunStateChangedPayload {
                    to: "created".into(),
                    ..Default::default()
                }
            )),
            ConvertError::Missing("actor")
        );
        // A port outside u16.
        assert_eq!(
            rejects(PbPayload::ExecutionProgress(pb::ExecutionProgressPayload {
                kind: "policy.denied".into(),
                port: Some(70_000),
                ..Default::default()
            })),
            ConvertError::Invalid("port")
        );
        // Unknown state word in `from`, and in usage attribution.
        assert_eq!(
            rejects(PbPayload::WorkflowTaskStateChanged(
                pb::WorkflowTaskStateChangedPayload {
                    task_id: u(1).to_string(),
                    from: Some("bogus".into()),
                    to: "pending".into(),
                    actor: Some(pb::Actor {
                        r#type: "user".into(),
                        id: "x".into()
                    }),
                    ..Default::default()
                }
            )),
            ConvertError::Unknown("from")
        );
        assert_eq!(
            rejects(PbPayload::WorkerExited(pb::WorkerExitedPayload {
                worker_id: u(1).to_string(),
                resource_usage: Some(pb::ResourceUsage {
                    attribution: "bogus".into(),
                    ..Default::default()
                }),
                ..Default::default()
            })),
            ConvertError::Unknown("usage.attribution")
        );
        // Actor type, framework id format, timestamp in a payload.
        assert_eq!(
            rejects(PbPayload::WorkflowRunStateChanged(
                pb::WorkflowRunStateChangedPayload {
                    to: "created".into(),
                    actor: Some(pb::Actor {
                        r#type: "robot".into(),
                        id: "x".into()
                    }),
                    ..Default::default()
                }
            )),
            ConvertError::Unknown("actor.type")
        );
        assert_eq!(
            rejects(PbPayload::ExecutionStarted(pb::ExecutionStartedPayload {
                framework_id: "Bad Id".into(),
                credential_mode: "cli-login".into(),
                ..Default::default()
            })),
            ConvertError::Unknown("frameworkId")
        );
        assert_eq!(
            rejects(PbPayload::TaskDispatched(pb::TaskDispatchedPayload {
                node_id: u(1).to_string(),
                command_id: u(2).to_string(),
                lease_expires_at: None,
                ..Default::default()
            })),
            ConvertError::Missing("leaseExpiresAt")
        );
    }

    #[test]
    fn payload_from_json_is_strict() {
        // Unknown field, wrong type, wrong shape.
        for (t, v) in [
            (
                EventType::TaskAccepted,
                json!({"commandId": u(1).to_string(), "extra": 1}),
            ),
            (EventType::TaskAccepted, json!({"commandId": 5})),
            (EventType::TaskAccepted, json!([1, 2])),
            (EventType::TaskAccepted, Value::Null),
            (
                EventType::EventsDiscarded,
                json!({"fromSeq": "not a number"}),
            ),
        ] {
            assert_eq!(payload_from_json(t, v), Err(ConvertError::Json), "{t}");
        }
        // JSON that is a message of another type does not parse as this one.
        assert_eq!(
            payload_from_json(
                EventType::NodeUnavailable,
                json!({"commandId": u(1).to_string()})
            ),
            Err(ConvertError::Json)
        );
        // Parses as the message but a domain rule refuses it.
        assert_eq!(
            payload_from_json(
                EventType::TaskRejected,
                json!({"commandId": u(1).to_string(), "reason": "bogus"})
            ),
            Err(ConvertError::Unknown("reason"))
        );
        assert_eq!(
            payload_from_json(EventType::TaskAccepted, json!({"commandId": "x"})),
            Err(ConvertError::Invalid("commandId"))
        );
        // Heartbeat is never stored.
        assert_eq!(
            payload_from_json(EventType::NodeHeartbeat, json!({})),
            Err(ConvertError::Event(EventError::HeartbeatNotStored))
        );
    }

    // ---- envelope and event ----

    const RUN: u128 = 0x100;
    const EXEC: u128 = 0x101;
    const NODE: u128 = 0x102;
    const WORKER: u128 = 0x103;

    fn pb_ts(seconds: i64) -> Option<pbjson_types::Timestamp> {
        Some(pbjson_types::Timestamp { seconds, nanos: 5 })
    }

    /// A valid worker-stream `EXECUTION_COMPLETED`.
    fn worker_event() -> pb::PlatformEvent {
        pb::PlatformEvent {
            event_id: u(1).to_string(),
            event_type: pb::EventType::ExecutionCompleted as i32,
            schema_version: 1,
            organization_id: u(2).to_string(),
            workspace_id: Some(u(3).to_string()),
            project_id: Some(u(4).to_string()),
            workflow_run_id: Some(u(RUN).to_string()),
            task_id: Some(u(5).to_string()),
            execution_id: Some(u(EXEC).to_string()),
            node_id: Some(u(NODE).to_string()),
            worker_id: Some(u(WORKER).to_string()),
            stream_id: u(6).to_string(),
            sequence: 7,
            fence: Some(2),
            occurred_at: pb_ts(1_765_000_000),
            recorded_at: None,
            source: Some(pb::EventSource {
                r#type: "worker".into(),
                id: "w".into(),
            }),
            correlation_id: u(RUN).to_string(),
            causation_id: Some(u(8).to_string()),
            payload: Some(PbPayload::ExecutionCompleted(
                pb::ExecutionCompletedPayload {
                    output: Some(pbjson_types::Value::from(1.5)),
                    usage: None,
                },
            )),
        }
    }

    fn event_with(f: impl FnOnce(&mut pb::PlatformEvent)) -> Result<PlatformEvent, ConvertError> {
        let mut e = worker_event();
        f(&mut e);
        event_from_proto(e, StreamKind::Worker)
    }

    #[test]
    fn worker_event_round_trips_and_keeps_every_field() {
        let e = event_from_proto(worker_event(), StreamKind::Worker).unwrap();
        assert_eq!(e.envelope().fence, Some(2));
        assert_eq!(e.envelope().occurred_at.nanosecond(), 5);
        assert_eq!(e.stream_kind(), StreamKind::Worker);
        assert_eq!(event_to_proto(&e), worker_event());
    }

    #[test]
    fn events_of_the_other_three_streams_round_trip() {
        // Daemon: TASK_REJECTED, worker id absent.
        let mut d = worker_event();
        d.event_type = pb::EventType::TaskRejected as i32;
        d.worker_id = None;
        d.source = Some(pb::EventSource {
            r#type: "daemon".into(),
            id: "d".into(),
        });
        d.payload = Some(PbPayload::TaskRejected(pb::TaskRejectedPayload {
            command_id: u(9).to_string(),
            reason: "capacity".into(),
        }));
        let e = event_from_proto(d.clone(), StreamKind::Daemon).unwrap();
        assert_eq!(event_to_proto(&e), d);

        // Run: WORKFLOW_RUN_STATE_CHANGED, no fence.
        let mut r = worker_event();
        r.event_type = pb::EventType::WorkflowRunStateChanged as i32;
        r.task_id = None;
        r.execution_id = None;
        r.node_id = None;
        r.worker_id = None;
        r.fence = None;
        r.source = Some(pb::EventSource {
            r#type: "platform".into(),
            id: "orchestrator".into(),
        });
        r.payload = Some(PbPayload::WorkflowRunStateChanged(
            pb::WorkflowRunStateChangedPayload {
                from: None,
                to: "created".into(),
                sub_state: None,
                reason: "submitted".into(),
                actor: Some(pb::Actor {
                    r#type: "user".into(),
                    id: "u".into(),
                }),
                cancel_requested: false,
            },
        ));
        let e = event_from_proto(r.clone(), StreamKind::Run).unwrap();
        assert_eq!(event_to_proto(&e), r);

        // Node: NODE_REGISTERED; the correlation id is the node id.
        let n = pb::PlatformEvent {
            event_type: pb::EventType::NodeRegistered as i32,
            workspace_id: None,
            project_id: None,
            workflow_run_id: None,
            task_id: None,
            execution_id: None,
            node_id: Some(u(NODE).to_string()),
            worker_id: None,
            fence: None,
            correlation_id: u(NODE).to_string(),
            source: Some(pb::EventSource {
                r#type: "platform".into(),
                id: "gateway".into(),
            }),
            payload: Some(PbPayload::NodeRegistered(pb::NodeRegisteredPayload {
                kind: "shared".into(),
                owner_user_id: None,
                cert_serial: "ff".into(),
            })),
            ..worker_event()
        };
        let e = event_from_proto(n.clone(), StreamKind::Node).unwrap();
        assert_eq!(event_to_proto(&e), n);
    }

    #[test]
    fn event_rejects_a_bad_event_type() {
        assert_eq!(
            event_with(|e| e.event_type = 0).unwrap_err(),
            ConvertError::Unspecified("eventType")
        );
        for n in [29, 99, -1, i32::MAX] {
            assert_eq!(
                event_with(|e| e.event_type = n).unwrap_err(),
                ConvertError::Unknown("eventType")
            );
        }
    }

    #[test]
    fn event_rejects_missing_source_payload_and_time() {
        assert_eq!(
            event_with(|e| e.source = None).unwrap_err(),
            ConvertError::Missing("source")
        );
        assert_eq!(
            event_with(|e| e.payload = None).unwrap_err(),
            ConvertError::Missing("payload")
        );
        assert_eq!(
            event_with(|e| e.occurred_at = None).unwrap_err(),
            ConvertError::Missing("occurredAt")
        );
    }

    #[test]
    fn event_rejects_malformed_timestamps() {
        for (s, n) in [
            (1, -1),
            (1, 1_000_000_000),
            (1, i32::MAX),
            (i64::MAX, 0),
            (i64::MIN, 0),
        ] {
            assert_eq!(
                event_with(|e| {
                    e.occurred_at = Some(pbjson_types::Timestamp {
                        seconds: s,
                        nanos: n,
                    })
                })
                .unwrap_err(),
                ConvertError::Invalid("occurredAt"),
                "{s} {n}"
            );
        }
        // D26: `recordedAt` from the wire is ignored, even a malformed one.
        for t in [
            pb_ts(1_765_000_001),
            Some(pbjson_types::Timestamp {
                seconds: 0,
                nanos: -5,
            }),
        ] {
            let e = event_with(|e| e.recorded_at = t).unwrap();
            assert_eq!(e.envelope().recorded_at, None);
        }
    }

    #[test]
    fn event_rejects_malformed_ids_and_unknown_source_type() {
        assert_eq!(
            event_with(|e| e.event_id = "x".into()).unwrap_err(),
            ConvertError::Invalid("eventId")
        );
        assert_eq!(
            event_with(|e| e.organization_id = String::new()).unwrap_err(),
            ConvertError::Invalid("organizationId")
        );
        assert_eq!(
            event_with(|e| e.stream_id = u(0xabcdef).to_string().to_uppercase()).unwrap_err(),
            ConvertError::Invalid("streamId")
        );
        // An optional id that is present must parse: an empty string is not "absent".
        assert_eq!(
            event_with(|e| e.workspace_id = Some(String::new())).unwrap_err(),
            ConvertError::Invalid("workspaceId")
        );
        assert_eq!(
            event_with(|e| e.correlation_id = "zz".into()).unwrap_err(),
            ConvertError::Invalid("correlationId")
        );
        assert_eq!(
            event_with(|e| e.causation_id = Some("zz".into())).unwrap_err(),
            ConvertError::Invalid("causationId")
        );
        assert_eq!(
            event_with(|e| e.source = Some(pb::EventSource {
                r#type: "alien".into(),
                id: "x".into()
            }))
            .unwrap_err(),
            ConvertError::Unknown("source.type")
        );
    }

    #[test]
    fn event_passes_domain_refusals_through() {
        // PlatformEvent::new decides: sequence 0, wrong stream, missing fence, payload of another type.
        assert_eq!(
            event_with(|e| e.sequence = 0).unwrap_err(),
            ConvertError::Event(EventError::BelowOne("sequence"))
        );
        assert_eq!(
            event_with(|e| e.fence = None).unwrap_err(),
            ConvertError::Event(EventError::MissingField("fence"))
        );
        assert_eq!(
            event_with(|e| e.worker_id = None).unwrap_err(),
            ConvertError::Event(EventError::MissingField("workerId"))
        );
        assert_eq!(
            event_with(|e| e.correlation_id = u(999).to_string()).unwrap_err(),
            ConvertError::Event(EventError::CorrelationIdMismatch)
        );
        assert_eq!(
            event_from_proto(worker_event(), StreamKind::Run).unwrap_err(),
            ConvertError::Event(EventError::TypeNotAllowedOnStream {
                event_type: EventType::ExecutionCompleted,
                kind: StreamKind::Run
            })
        );
        assert_eq!(
            event_with(|e| e.event_type = pb::EventType::TaskAccepted as i32).unwrap_err(),
            ConvertError::Event(EventError::PayloadTypeMismatch {
                envelope: EventType::TaskAccepted,
                payload: EventType::ExecutionCompleted
            })
        );
        // A heartbeat is not an event.
        assert_eq!(
            event_with(|e| e.event_type = pb::EventType::NodeHeartbeat as i32).unwrap_err(),
            ConvertError::Event(EventError::PayloadTypeMismatch {
                envelope: EventType::NodeHeartbeat,
                payload: EventType::ExecutionCompleted
            })
        );
        // A payload refusal (D2 rule 6) reaches the caller too.
        assert_eq!(
            event_with(|e| {
                e.event_type = pb::EventType::ExecutionFailed as i32;
                e.payload = Some(PbPayload::ExecutionFailed(pb::ExecutionFailedPayload {
                    error: Some(pb::ErrorInfo {
                        code: "x.y".into(),
                        message: String::new(),
                    }),
                    exit_code: Some(1),
                    ..Default::default()
                }));
            })
            .unwrap_err(),
            ConvertError::Event(EventError::DaemonOnlyField {
                field: "exitCode",
                stream: StreamKind::Worker
            })
        );
    }

    #[test]
    fn error_text_never_echoes_input() {
        let secret = "s3cr3t-value";
        let e = event_with(|e| e.event_id = secret.into()).unwrap_err();
        assert!(!e.to_string().contains(secret));
        assert!(!format!("{e:?}").contains(secret));
        let e = rejects(PbPayload::TaskRejected(pb::TaskRejectedPayload {
            command_id: u(1).to_string(),
            reason: secret.into(),
        }));
        assert!(!e.to_string().contains(secret) && !format!("{e:?}").contains(secret));
    }

    // ---- heartbeat ----

    fn heartbeat() -> Heartbeat {
        Heartbeat {
            capacity: Capacity {
                max_workers: 4,
                running_workers: 1,
                waiting_approval: 0,
                spool_used_percent: 12,
                disk_free_bytes: 1 << 33,
                health: NodeHealth::Degraded,
                health_reasons: vec![DegradedReason::DiskLow, DegradedReason::SpoolHigh],
            },
            running: vec![
                RunningExecution {
                    execution_id: AgentExecutionId::from_uuid(u(EXEC)),
                    fence: 2,
                    worker_id: Some(WorkerId::from_uuid(u(WORKER))),
                },
                RunningExecution {
                    execution_id: AgentExecutionId::from_uuid(u(0x104)),
                    fence: 0,
                    worker_id: None,
                },
            ],
        }
    }

    #[test]
    fn heartbeat_round_trips() {
        let h = heartbeat();
        assert_eq!(heartbeat_from_proto(heartbeat_to_proto(&h)).unwrap(), h);
        // The JSON form of a heartbeat payload is the transport message's.
        let json = payload_to_json(&EventPayload::NodeHeartbeat(h.clone()));
        assert_eq!(json["capacity"]["health"], "degraded");
    }

    #[test]
    fn heartbeat_rejects_missing_capacity_unknown_words_and_bad_ids() {
        let ok = heartbeat_to_proto(&heartbeat());
        let mut h = ok.clone();
        h.capacity = None;
        assert_eq!(
            heartbeat_from_proto(h).unwrap_err(),
            ConvertError::Missing("capacity")
        );
        let mut h = ok.clone();
        h.capacity.as_mut().unwrap().health = "great".into();
        assert_eq!(
            heartbeat_from_proto(h).unwrap_err(),
            ConvertError::Unknown("capacity.health")
        );
        let mut h = ok.clone();
        h.capacity.as_mut().unwrap().health_reasons = vec!["spool_high".into(), "bogus".into()];
        assert_eq!(
            heartbeat_from_proto(h).unwrap_err(),
            ConvertError::Unknown("capacity.healthReasons")
        );
        let mut h = ok.clone();
        h.running[0].execution_id = "x".into();
        assert_eq!(
            heartbeat_from_proto(h).unwrap_err(),
            ConvertError::Invalid("running.executionId")
        );
        let mut h = ok;
        h.running[0].worker_id = Some(String::new());
        assert_eq!(
            heartbeat_from_proto(h).unwrap_err(),
            ConvertError::Invalid("running.workerId")
        );
    }

    // ---- commands ----

    const SNAPSHOT_EXEC: &str = "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a02";
    const SNAPSHOT_ID: &str = "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a01";
    const SNAPSHOT_JSON: &str = r#"{
  "schemaVersion": 1,
  "id": "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a01",
  "agentExecutionId": "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a02",
  "createdAt": "2026-12-15T08:30:00.123456Z",
  "hash": "sha256:934abfce66eff7e32ef49c60ae4c108d0ce38c090b2c34f45d3ae551b66a0759",
  "sources": [
    {"scope": "org", "id": "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a03", "version": 3},
    {"scope": "project", "id": "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a04", "version": 1}
  ],
  "submitterUserId": "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a05",
  "isolation": "process",
  "credential": {"mode": "api-key", "provider": "anthropic", "secretRef": "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a06"},
  "filesystem": {"workspace": "rw", "readOnly": ["/usr/share/dict"], "deny": ["/home/u/.ssh", "/tmp/üq"], "repoAgentConfig": "allow"},
  "network": {
    "allow": [{"host": "api.anthropic.com", "ports": [443]}, {"host": "*.example.com", "ports": [443, 8443]}],
    "allowIpLiterals": false, "allowPrivateRanges": false, "allowPlainHttp": false
  },
  "shell": {"mode": "allowlist", "allow": [["git", "status"], ["ls", "-la"]], "approvalTimeoutSeconds": 900},
  "tools": {"allow": ["fs.read", "shell.exec"], "deny": ["agent.delegate"], "mcpServers": ["platform-docs"]},
  "secrets": [],
  "subagents": {"allowed": true, "maxDepth": 1},
  "limits": {
    "wallClockSeconds": 3600, "toolCallTimeoutSeconds": 300, "memoryMb": 4096, "maxProcesses": 256,
    "cpuCores": 2, "maxFileBytes": 1073741824, "maxEventBytes": 52428800, "maxEvents": 100000,
    "maxArtifactBytes": 1073741824, "maxPolicyDenials": 20
  }
}"#;

    fn exec() -> AgentExecutionId {
        SNAPSHOT_EXEC.parse().unwrap()
    }

    fn cts(s: &str) -> Timestamp {
        Timestamp::parse(s).unwrap()
    }

    fn envelope() -> CommandEnvelope {
        CommandEnvelope {
            command_id: CommandId::from_uuid(u(1)),
            idempotency_key: format!("dispatch:{SNAPSHOT_EXEC}:3"),
            node_id: NodeId::from_uuid(u(NODE)),
            execution_id: exec(),
            fence: 3,
            issued_at: cts("2026-12-15T08:30:00.000000Z"),
            deadline: cts("2026-12-15T08:31:00.000000Z"),
            authorization: Authorization {
                actor: command::Actor::System("orchestrator".into()),
                on_behalf_of: Some(UserId::from_uuid(u(3))),
                policy_snapshot_id: Some("0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a01".parse().unwrap()),
                reason: Some("submitted".into()),
            },
            correlation_id: u(RUN),
            causation_id: Some(u(5)),
        }
    }

    fn input_json() -> Value {
        json!({
            "executionId": SNAPSHOT_EXEC,
            "taskId": u(30).to_string(),
            "prompt": "run tests",
            "context": {"files": ["a.rs"], "depth": 2.5},
            "timeoutMs": "60000",
            "attempt": "1",
            "fence": "3",
            "policySnapshotId": SNAPSHOT_ID,
            "credentialMode": "api-key",
            "agentDefinition": {"version": 1, "frameworkId": "claude-code", "outputSchema": {"type": "object"}},
        })
    }

    fn dispatch_payload() -> CommandPayload {
        let s = PolicySnapshot::from_json(SNAPSHOT_JSON.as_bytes()).unwrap();
        CommandPayload::DispatchTask(Box::new(DispatchTaskPayload {
            organization_id: OrganizationId::from_uuid(u(20)),
            workspace_id: WorkspaceId::from_uuid(u(21)),
            project_id: ProjectId::from_uuid(u(22)),
            input: input_json(),
            policy_hash: s.hash.clone(),
            policy_snapshot: s,
            secret_refs: vec![SecretRefId::from_uuid(u(6))],
            workspace: WorkspaceDescriptor {
                repo_path: Some("/work/repo".into()),
                repo_url: None,
                revision: Some("main".into()),
            },
            lease_ms: 60_000,
            grace_ms: 5_000,
            kill_grace_ms: 2_000,
            credential_injection: CredentialInjection::Relay,
        }))
    }

    fn payloads() -> Vec<CommandPayload> {
        vec![
            dispatch_payload(),
            CommandPayload::CancelExecution(CancelExecutionPayload {
                grace_ms: 5_000,
                kill_grace_ms: 2_000,
                reason: CancelReason::Timeout,
            }),
            CommandPayload::StopWorker(StopWorkerPayload {
                worker_id: WorkerId::from_uuid(u(WORKER)),
                reason: StopWorkerReason::Orphaned,
            }),
            CommandPayload::ResolveApproval(ResolveApprovalPayload {
                approval_id: ApprovalId::from_uuid(u(8)),
                approval_request_id: u(9),
                decision: ApprovalDecision::Rejected,
                reason: Some("no".into()),
                command_sha256: "ab".repeat(32),
            }),
        ]
    }

    fn command(i: usize) -> Command {
        Command::new(envelope(), payloads().remove(i)).unwrap()
    }

    /// Wire form of command `i` with a tweak, then back to the domain.
    fn command_with(i: usize, f: impl FnOnce(&mut pb::Command)) -> Result<Command, ConvertError> {
        let mut c = command_to_proto(&command(i)).unwrap();
        f(&mut c);
        command_from_proto(c)
    }

    #[test]
    fn the_four_commands_round_trip_and_copies_follow_the_envelope() {
        for i in 0..4 {
            let c = command(i);
            let wire = command_to_proto(&c).unwrap();
            assert_eq!(wire.execution_id, Some(SNAPSHOT_EXEC.into()));
            assert_eq!(wire.fence, Some(3));
            let back = command_from_proto(wire).unwrap();
            assert_eq!(back.envelope(), c.envelope(), "{i}");
            // D8: the input is whatever pbjson writes for AgentExecutionInput, so compare the
            // normal form; everything else is exact.
            match (back.payload(), c.payload()) {
                (CommandPayload::DispatchTask(b), CommandPayload::DispatchTask(a)) => {
                    assert_eq!(b.policy_snapshot, a.policy_snapshot);
                    assert_eq!(b.workspace, a.workspace);
                    assert_eq!(b.secret_refs, a.secret_refs);
                    assert_eq!(
                        (
                            b.lease_ms,
                            b.grace_ms,
                            b.kill_grace_ms,
                            b.credential_injection
                        ),
                        (
                            a.lease_ms,
                            a.grace_ms,
                            a.kill_grace_ms,
                            a.credential_injection
                        )
                    );
                    // `depth` 2.5 is a float already, so the input is a fixed point.
                    assert_eq!(b.input, a.input);
                }
                (b, a) => assert_eq!(b, a),
            }
        }
    }

    #[test]
    fn dispatch_input_is_the_pbjson_normal_form() {
        let c = command_from_proto(command_to_proto(&command(0)).unwrap()).unwrap();
        let CommandPayload::DispatchTask(p) = c.payload() else {
            panic!()
        };
        // u64 as strings, lowerCamelCase, free-form numbers as floats.
        assert_eq!(p.input["timeoutMs"], "60000");
        assert_eq!(p.input["fence"], "3");
        assert_eq!(p.input["context"]["depth"], json!(2.5));
        // An integer inside `context` is written back as a float (D8 note).
        let mut input = input_json();
        input["context"] = json!({"n": 1});
        let mut payload = dispatch_payload();
        if let CommandPayload::DispatchTask(p) = &mut payload {
            p.input = input;
        }
        let c = Command::new(envelope(), payload).unwrap();
        let back = command_from_proto(command_to_proto(&c).unwrap()).unwrap();
        let CommandPayload::DispatchTask(p) = back.payload() else {
            panic!()
        };
        assert_eq!(p.input["context"], json!({"n": 1.0}));
        assert!(p.input["context"]["n"].is_f64());
    }

    #[test]
    fn command_rejects_bad_type_and_payload_pairing() {
        assert_eq!(
            command_with(1, |c| c.command_type = 0).unwrap_err(),
            ConvertError::Unspecified("commandType")
        );
        for n in [6, 99, -1] {
            assert_eq!(
                command_with(1, |c| c.command_type = n).unwrap_err(),
                ConvertError::Unknown("commandType")
            );
        }
        assert_eq!(
            command_with(1, |c| c.command_type =
                pb::CommandType::UploadArtifact as i32)
            .unwrap_err(),
            ConvertError::Command(CommandError::NotConstructible(CommandType::UploadArtifact))
        );
        assert_eq!(
            command_with(1, |c| c.payload = None).unwrap_err(),
            ConvertError::Missing("payload")
        );
        assert_eq!(
            command_with(1, |c| c.command_type = pb::CommandType::StopWorker as i32).unwrap_err(),
            ConvertError::Mismatch("payload")
        );
    }

    #[test]
    fn command_rejects_missing_or_malformed_envelope_fields() {
        assert_eq!(
            command_with(1, |c| c.execution_id = None).unwrap_err(),
            ConvertError::Missing("executionId")
        );
        assert_eq!(
            command_with(1, |c| c.execution_id = Some("x".into())).unwrap_err(),
            ConvertError::Invalid("executionId")
        );
        assert_eq!(
            command_with(1, |c| c.fence = None).unwrap_err(),
            ConvertError::Missing("fence")
        );
        assert_eq!(
            command_with(1, |c| c.authorization = None).unwrap_err(),
            ConvertError::Missing("authorization")
        );
        assert_eq!(
            command_with(1, |c| c.authorization.as_mut().unwrap().actor = None).unwrap_err(),
            ConvertError::Missing("authorization.actor")
        );
        assert_eq!(
            command_with(1, |c| c.authorization.as_mut().unwrap().actor =
                Some(pb::Actor {
                    r#type: "robot".into(),
                    id: "x".into()
                }))
            .unwrap_err(),
            ConvertError::Unknown("authorization.actor.type")
        );
        assert_eq!(
            command_with(1, |c| c.authorization.as_mut().unwrap().actor =
                Some(pb::Actor {
                    r#type: "user".into(),
                    id: "not-a-uuid".into()
                }))
            .unwrap_err(),
            ConvertError::Invalid("authorization.actor.id")
        );
        assert_eq!(
            command_with(1, |c| c.issued_at = None).unwrap_err(),
            ConvertError::Missing("issuedAt")
        );
        assert_eq!(
            command_with(1, |c| c.deadline = None).unwrap_err(),
            ConvertError::Missing("deadline")
        );
        assert_eq!(
            command_with(1, |c| c.deadline = Some(pbjson_types::Timestamp {
                seconds: 0,
                nanos: 1_000_000_000
            }))
            .unwrap_err(),
            ConvertError::Invalid("deadline")
        );
        assert_eq!(
            command_with(1, |c| c.command_id = "x".into()).unwrap_err(),
            ConvertError::Invalid("commandId")
        );
        assert_eq!(
            command_with(1, |c| c.node_id = String::new()).unwrap_err(),
            ConvertError::Invalid("nodeId")
        );
        assert_eq!(
            command_with(1, |c| c.correlation_id = "x".into()).unwrap_err(),
            ConvertError::Invalid("correlationId")
        );
        assert_eq!(
            command_with(1, |c| c.causation_id = Some("x".into())).unwrap_err(),
            ConvertError::Invalid("causationId")
        );
        assert_eq!(
            command_with(1, |c| c.authorization.as_mut().unwrap().on_behalf_of =
                Some("x".into()))
            .unwrap_err(),
            ConvertError::Invalid("authorization.onBehalfOf")
        );
        assert_eq!(
            command_with(1, |c| c
                .authorization
                .as_mut()
                .unwrap()
                .policy_snapshot_id = Some("x".into()))
            .unwrap_err(),
            ConvertError::Invalid("authorization.policySnapshotId")
        );
    }

    #[test]
    fn command_passes_domain_refusals_through() {
        // fence 0 and an empty idempotency key come from `Command::new`.
        assert_eq!(
            command_with(1, |c| {
                c.fence = Some(0);
                if let Some(pb::command::Payload::CancelExecution(p)) = &mut c.payload {
                    p.fence = 0;
                }
            })
            .unwrap_err(),
            ConvertError::Command(CommandError::Invalid("fence"))
        );
        assert_eq!(
            command_with(1, |c| c.idempotency_key = String::new()).unwrap_err(),
            ConvertError::Command(CommandError::Invalid("idempotencyKey"))
        );
        assert_eq!(
            command_with(1, |c| c.deadline = c.issued_at).unwrap_err(),
            ConvertError::Command(CommandError::Invalid("deadline"))
        );
    }

    #[test]
    fn cancel_stop_and_resolve_copies_must_equal_the_envelope() {
        type Tweak = fn(&mut pb::command::Payload);
        for (i, tweak_exec, tweak_fence) in [
            (
                1,
                (|p: &mut pb::command::Payload| {
                    if let pb::command::Payload::CancelExecution(p) = p {
                        p.execution_id = u(0x999).to_string();
                    }
                }) as Tweak,
                (|p: &mut pb::command::Payload| {
                    if let pb::command::Payload::CancelExecution(p) = p {
                        p.fence = 4;
                    }
                }) as Tweak,
            ),
            (
                2,
                |p| {
                    if let pb::command::Payload::StopWorker(p) = p {
                        p.execution_id = u(0x999).to_string();
                    }
                },
                |p| {
                    if let pb::command::Payload::StopWorker(p) = p {
                        p.fence = 2;
                    }
                },
            ),
            (
                3,
                |p| {
                    if let pb::command::Payload::ResolveApproval(p) = p {
                        p.execution_id = u(0x999).to_string();
                    }
                },
                |p| {
                    if let pb::command::Payload::ResolveApproval(p) = p {
                        p.fence = 0;
                    }
                },
            ),
        ] {
            assert_eq!(
                command_with(i, |c| tweak_exec(c.payload.as_mut().unwrap())).unwrap_err(),
                ConvertError::Mismatch("executionId"),
                "exec {i}"
            );
            assert_eq!(
                command_with(i, |c| tweak_fence(c.payload.as_mut().unwrap())).unwrap_err(),
                ConvertError::Mismatch("fence"),
                "fence {i}"
            );
        }
        // A copy that is not a UUID is malformed, not a mismatch.
        assert_eq!(
            command_with(1, |c| {
                if let Some(pb::command::Payload::CancelExecution(p)) = &mut c.payload {
                    p.execution_id = "x".into();
                }
            })
            .unwrap_err(),
            ConvertError::Invalid("executionId")
        );
    }

    #[test]
    fn dispatch_input_copies_must_equal_the_envelope() {
        assert_eq!(
            command_with(0, |c| {
                if let Some(pb::command::Payload::DispatchTask(p)) = &mut c.payload {
                    p.input.as_mut().unwrap().execution_id = u(0x999).to_string();
                }
            })
            .unwrap_err(),
            ConvertError::Mismatch("input.executionId")
        );
        assert_eq!(
            command_with(0, |c| {
                if let Some(pb::command::Payload::DispatchTask(p)) = &mut c.payload {
                    p.input.as_mut().unwrap().fence = 4;
                }
            })
            .unwrap_err(),
            ConvertError::Mismatch("input.fence")
        );
        assert_eq!(
            command_with(0, |c| {
                if let Some(pb::command::Payload::DispatchTask(p)) = &mut c.payload {
                    p.input.as_mut().unwrap().execution_id = String::new();
                }
            })
            .unwrap_err(),
            ConvertError::Invalid("input.executionId")
        );
    }

    /// D30: the input copies of the snapshot id and the credential mode equal the snapshot, in both
    /// directions.
    #[test]
    fn dispatch_input_snapshot_id_and_credential_mode_equal_the_snapshot() {
        for (tweak, want) in [
            (
                (|i: &mut pb::AgentExecutionInput| i.policy_snapshot_id = u(0x999).to_string())
                    as fn(&mut pb::AgentExecutionInput),
                ConvertError::Mismatch("input.policySnapshotId"),
            ),
            (
                |i| i.policy_snapshot_id = String::new(),
                ConvertError::Invalid("input.policySnapshotId"),
            ),
            (
                |i| i.credential_mode = "cli-login".into(),
                ConvertError::Mismatch("input.credentialMode"),
            ),
            (
                |i| i.credential_mode = String::new(),
                ConvertError::Mismatch("input.credentialMode"),
            ),
        ] {
            let err = command_with(0, |c| {
                if let Some(pb::command::Payload::DispatchTask(p)) = &mut c.payload {
                    tweak(p.input.as_mut().unwrap());
                }
            })
            .unwrap_err();
            assert_eq!(err, want);
        }
        // Same checks on the way out.
        for (k, v, want) in [
            (
                "policySnapshotId",
                u(0x999).to_string(),
                ConvertError::Mismatch("input.policySnapshotId"),
            ),
            (
                "credentialMode",
                "cli-login".into(),
                ConvertError::Mismatch("input.credentialMode"),
            ),
        ] {
            let mut p = dispatch_payload();
            if let CommandPayload::DispatchTask(d) = &mut p {
                d.input[k] = json!(v);
            }
            let c = Command::new(envelope(), p).unwrap();
            assert_eq!(command_to_proto(&c), Err(want));
        }
    }

    /// D35: `commandSha256` is copied both ways, and a malformed one is refused by `Command::new`.
    #[test]
    fn resolve_approval_carries_command_sha256() {
        let wire = command_to_proto(&command(3)).unwrap();
        let Some(pb::command::Payload::ResolveApproval(p)) = &wire.payload else {
            panic!("not resolve approval")
        };
        assert_eq!(p.command_sha256, "ab".repeat(32));
        for bad in ["", "AB", "zz"] {
            assert_eq!(
                command_with(3, |c| {
                    if let Some(pb::command::Payload::ResolveApproval(p)) = &mut c.payload {
                        p.command_sha256 = bad.repeat(32);
                    }
                })
                .unwrap_err(),
                ConvertError::Command(CommandError::Invalid("commandSha256")),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn dispatch_rejects_missing_parts_and_bad_values() {
        fn tweak(f: impl FnOnce(&mut pb::DispatchTaskPayload)) -> ConvertError {
            command_with(0, |c| {
                if let Some(pb::command::Payload::DispatchTask(p)) = &mut c.payload {
                    f(p)
                }
            })
            .unwrap_err()
        }
        assert_eq!(tweak(|p| p.input = None), ConvertError::Missing("input"));
        assert_eq!(
            tweak(|p| p.workspace = None),
            ConvertError::Missing("workspace")
        );
        assert_eq!(
            tweak(|p| p.secret_ref_ids = vec!["x".into()]),
            ConvertError::Invalid("secretRefIds")
        );
        assert_eq!(
            tweak(|p| p.credential_injection = "bogus".into()),
            ConvertError::Unknown("credentialInjection")
        );
        // Snapshot bytes that are not a snapshot: the refusal of `PolicySnapshot::from_json`.
        assert!(matches!(
            tweak(|p| p.policy_snapshot = b"{}".to_vec()),
            ConvertError::Command(CommandError::Policy(_))
        ));
        assert!(matches!(
            tweak(|p| p.policy_snapshot = Vec::new()),
            ConvertError::Command(CommandError::Policy(_))
        ));
        // Hash of the message differs from the snapshot's: `Command::new` refuses it.
        assert_eq!(
            tweak(|p| p.policy_snapshot_hash = "sha256:00".into()),
            ConvertError::Command(CommandError::PolicyHashMismatch)
        );
        // Workspace rule and lease rule of `Command::new`.
        assert_eq!(
            tweak(|p| p.workspace = Some(pb::WorkspaceDescriptor::default())),
            ConvertError::Command(CommandError::Invalid("workspace"))
        );
        assert_eq!(
            tweak(|p| p.lease_ms = 0),
            ConvertError::Command(CommandError::Invalid("leaseMs"))
        );
    }

    #[test]
    fn closed_command_vocabularies_reject_unknown_words() {
        // `node_shutdown` exists only in the worker IPC (D7), so the command refuses it.
        assert_eq!(
            command_with(1, |c| {
                if let Some(pb::command::Payload::CancelExecution(p)) = &mut c.payload {
                    p.reason = "node_shutdown".into();
                }
            })
            .unwrap_err(),
            ConvertError::Unknown("reason")
        );
        assert_eq!(
            command_with(2, |c| {
                if let Some(pb::command::Payload::StopWorker(p)) = &mut c.payload {
                    p.reason = "because".into();
                }
            })
            .unwrap_err(),
            ConvertError::Unknown("reason")
        );
        assert_eq!(
            command_with(2, |c| {
                if let Some(pb::command::Payload::StopWorker(p)) = &mut c.payload {
                    p.worker_id = "x".into();
                }
            })
            .unwrap_err(),
            ConvertError::Invalid("workerId")
        );
        assert_eq!(
            command_with(3, |c| {
                if let Some(pb::command::Payload::ResolveApproval(p)) = &mut c.payload {
                    p.decision = "maybe".into();
                }
            })
            .unwrap_err(),
            ConvertError::Unknown("decision")
        );
        assert_eq!(
            command_with(3, |c| {
                if let Some(pb::command::Payload::ResolveApproval(p)) = &mut c.payload {
                    p.approval_id = "x".into();
                }
            })
            .unwrap_err(),
            ConvertError::Invalid("approvalId")
        );
        assert_eq!(
            command_with(3, |c| {
                if let Some(pb::command::Payload::ResolveApproval(p)) = &mut c.payload {
                    p.approval_request_id = "x".into();
                }
            })
            .unwrap_err(),
            ConvertError::Invalid("approvalRequestId")
        );
        // A reason with a control character: `Command::new`.
        assert_eq!(
            command_with(3, |c| {
                if let Some(pb::command::Payload::ResolveApproval(p)) = &mut c.payload {
                    p.reason = Some("a\nb".into());
                }
            })
            .unwrap_err(),
            ConvertError::Command(CommandError::Invalid("reason"))
        );
    }

    #[test]
    fn command_to_proto_requires_input_that_parses_as_agent_execution_input() {
        fn dispatch_with_input(input: Value) -> Command {
            let mut p = dispatch_payload();
            if let CommandPayload::DispatchTask(d) = &mut p {
                d.input = input;
            }
            Command::new(envelope(), p).unwrap()
        }
        // Unknown field, wrong type, an unparsable fence.
        for bad in [
            json!({"executionId": SNAPSHOT_EXEC, "fence": "3", "extra": true}),
            json!({"executionId": SNAPSHOT_EXEC, "fence": "3", "prompt": 5}),
            json!({"executionId": SNAPSHOT_EXEC, "fence": "three"}),
        ] {
            assert_eq!(
                command_to_proto(&dispatch_with_input(bad)),
                Err(ConvertError::Invalid("input"))
            );
        }
        // Parses, but the copies disagree with the envelope.
        assert_eq!(
            command_to_proto(&dispatch_with_input(json!({"fence": "3"}))),
            Err(ConvertError::Invalid("input.executionId"))
        );
        assert_eq!(
            command_to_proto(&dispatch_with_input(
                json!({"executionId": u(0x999).to_string(), "fence": "3"})
            )),
            Err(ConvertError::Mismatch("input.executionId"))
        );
        assert_eq!(
            command_to_proto(&dispatch_with_input(
                json!({"executionId": SNAPSHOT_EXEC, "fence": 4})
            )),
            Err(ConvertError::Mismatch("input.fence"))
        );
        // The number form of a u64 is accepted by pbjson, so this input is valid.
        assert!(
            command_to_proto(&dispatch_with_input(
                json!({"executionId": SNAPSHOT_EXEC, "fence": 3,
                       "policySnapshotId": SNAPSHOT_ID, "credentialMode": "api-key"})
            ))
            .is_ok()
        );
    }

    /// D21 / F-06b: a stored `DISPATCH_TASK` input read back from `jsonb` holds `1.765e+18` as the
    /// integer literal `1765000000000000000`; `command_to_proto` reads it as a float.
    #[test]
    fn command_to_proto_reads_integers_outside_2_pow_53_in_the_stored_input_as_floats() {
        let input: Value = serde_json::from_str(&format!(
            r#"{{"executionId":"{SNAPSHOT_EXEC}","fence":3,"policySnapshotId":"{SNAPSHOT_ID}",
                "credentialMode":"api-key",
                "context":{{"big":1765000000000000000,"neg":-9007199254740992,"edge":9007199254740991,
                            "nested":[18446744073709551615]}}}}"#
        ))
        .unwrap();
        let mut p = dispatch_payload();
        if let CommandPayload::DispatchTask(d) = &mut p {
            d.input = input;
        }
        let out = command_to_proto(&Command::new(envelope(), p).unwrap()).unwrap();
        let Some(pb::command::Payload::DispatchTask(d)) = out.payload else {
            panic!("not a dispatch");
        };
        let ctx = serde_json::to_value(d.input.unwrap().context.unwrap()).unwrap();
        assert_eq!(ctx["big"], json!(1.765e18));
        assert_eq!(ctx["neg"], json!(-9007199254740992.0));
        assert_eq!(ctx["edge"], json!(9007199254740991.0));
        assert_eq!(ctx["nested"][0], json!(18446744073709551615.0));
    }

    #[test]
    fn dispatch_rejects_nan_in_the_input_and_never_echoes_snapshot_text() {
        // A binary message can carry NaN in a free-form field; JSON cannot.
        let nan = pbjson_types::Struct {
            fields: [("n".to_string(), pbjson_types::Value::from(f64::NAN))].into(),
        };
        assert_eq!(
            command_with(0, |c| {
                if let Some(pb::command::Payload::DispatchTask(p)) = &mut c.payload {
                    p.input.as_mut().unwrap().context = Some(nan);
                }
            })
            .unwrap_err(),
            ConvertError::Invalid("input")
        );
        // Snapshot bytes whose parse error would quote the offending text.
        let canary = "s3cr3t-canary";
        let bad = format!(r#"{{"{canary}": 1}}"#).into_bytes();
        let e = command_with(0, |c| {
            if let Some(pb::command::Payload::DispatchTask(p)) = &mut c.payload {
                p.policy_snapshot = bad;
            }
        })
        .unwrap_err();
        assert!(matches!(
            e,
            ConvertError::Command(CommandError::Policy(PolicyError::Json(_)))
        ));
        assert!(!e.to_string().contains(canary) && !format!("{e:?}").contains(canary));
    }

    #[test]
    fn command_times_outside_year_0_to_9999_are_refused() {
        // 253_402_300_800 s is 10000-01-01T00:00:00Z: valid for `time`, refused by `Timestamp`.
        assert_eq!(
            command_with(1, |c| {
                c.deadline = Some(pbjson_types::Timestamp {
                    seconds: 253_402_300_800,
                    nanos: 0,
                })
            })
            .unwrap_err(),
            ConvertError::Invalid("deadline")
        );
        assert_eq!(
            command_with(1, |c| {
                c.issued_at = Some(pbjson_types::Timestamp {
                    seconds: -62_167_219_201,
                    nanos: 0,
                })
            })
            .unwrap_err(),
            ConvertError::Invalid("issuedAt")
        );
    }

    #[test]
    fn lease_expiry_must_be_a_valid_timestamp() {
        for bad in [
            pbjson_types::Timestamp {
                seconds: 0,
                nanos: -1,
            },
            pbjson_types::Timestamp {
                seconds: i64::MAX,
                nanos: 0,
            },
        ] {
            assert_eq!(
                rejects(PbPayload::TaskDispatched(pb::TaskDispatchedPayload {
                    node_id: u(1).to_string(),
                    command_id: u(2).to_string(),
                    lease_expires_at: Some(bad),
                    ..Default::default()
                })),
                ConvertError::Invalid("leaseExpiresAt")
            );
        }
    }
}
