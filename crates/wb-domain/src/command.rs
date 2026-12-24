//! Commands from the control plane to a daemon (C2): the envelope of `docs/p0/06` section 7.1 and
//! the four payloads of section 7.2. Pure: no IO, no clock, no randomness.
//!
//! `Command::new` is the only constructor. It checks the envelope, the payload, and the links
//! between them. `command_type` is read from the payload variant, so the two cannot disagree.
//! `UPLOAD_ARTIFACT` is a `CommandType` (it is a stored value of `command.command_type`) but has no
//! payload in P0, so no `Command` of that type can be built.
//!
//! `executionId` and `fence` are required on the envelope for all four commands: each of them
//! targets one execution attempt (06 section 7.1, D-17). The payloads do not repeat them. A wire
//! message that carries them in both places must be checked for equality by the conversion.
//!
//! `AgentExecutionInput` is owned by `docs/p0/03` (C7, `crate::adapter`), which is not frozen yet,
//! so `DispatchTaskPayload::input` stays a JSON object.
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::ids::{
    AgentExecutionId, ApprovalId, CommandId, ExecutionPolicySnapshotId, NodeId, OrganizationId,
    ProjectId, SecretRefId, UserId, WorkerId, WorkspaceId,
};
use crate::policy::{PolicyError, PolicySnapshot, Timestamp, is_safe_abs_path};
use crate::values::str_enum;

/// Longest `idempotencyKey`, `reason` and system actor id, in bytes.
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = 255;
pub const MAX_REASON_BYTES: usize = 1024;
pub const MAX_ACTOR_ID_BYTES: usize = 64;

str_enum! {
    pub enum CommandType {
        DispatchTask => "DISPATCH_TASK",
        CancelExecution => "CANCEL_EXECUTION",
        StopWorker => "STOP_WORKER",
        ResolveApproval => "RESOLVE_APPROVAL",
        UploadArtifact => "UPLOAD_ARTIFACT",
    }
}

impl CommandType {
    /// `UPLOAD_ARTIFACT` has no payload in P0 (06 section 7.2): asking to build it is an error.
    pub fn ensure_constructible(self) -> Result<(), CommandError> {
        match self {
            Self::UploadArtifact => Err(CommandError::NotConstructible(self)),
            _ => Ok(()),
        }
    }
}

str_enum! {
    /// How the model credential reaches the worker (ADR-0016).
    pub enum CredentialInjection {
        Relay => "relay",
        Env => "env",
    }
}

str_enum! {
    pub enum StopWorkerReason {
        Fenced => "fenced",
        Orphaned => "orphaned",
        CancelUnconfirmed => "cancel_unconfirmed",
    }
}

str_enum! {
    /// Why the control plane cancels an execution (04 sections 4.2 and 12; 05 E11 branches on
    /// `timeout`). `node_shutdown` is not here: it exists only in the daemon's `IpcCancel`.
    pub enum CancelReason {
        User => "user",
        Timeout => "timeout",
    }
}

str_enum! {
    pub enum ApprovalDecision {
        Granted => "granted",
        Rejected => "rejected",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    /// `UPLOAD_ARTIFACT`.
    NotConstructible(CommandType),
    /// A rule of the envelope or payload; names the field.
    Invalid(&'static str),
    /// The carried snapshot breaks a rule of 08 section 3.
    Policy(PolicyError),
    /// `DISPATCH_TASK`: the carried hash is not the hash of the carried snapshot (the daemon
    /// answers `TASK_REJECTED`).
    PolicyHashMismatch,
    /// `DISPATCH_TASK`: the snapshot belongs to another execution than the envelope names.
    SnapshotExecutionMismatch,
    /// `DISPATCH_TASK`: `authorization.policySnapshotId` names another snapshot than the carried
    /// one (D30).
    SnapshotIdMismatch,
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotConstructible(t) => write!(f, "command type {t} cannot be built in P0"),
            Self::Invalid(field) => write!(f, "invalid command field {field}"),
            Self::Policy(e) => write!(f, "{e}"),
            Self::PolicyHashMismatch => f.write_str("policy snapshot hash mismatch"),
            Self::SnapshotExecutionMismatch => {
                f.write_str("policy snapshot belongs to another execution")
            }
            Self::SnapshotIdMismatch => {
                f.write_str("authorization policy snapshot id is not the carried snapshot")
            }
        }
    }
}

impl std::error::Error for CommandError {}

impl From<PolicyError> for CommandError {
    fn from(e: PolicyError) -> Self {
        Self::Policy(e)
    }
}

/// `{type: user | system, id}` of 06 section 7.1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "id", rename_all = "lowercase")]
pub enum Actor {
    User(UserId),
    /// A named platform component, for example `orchestrator`.
    System(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Authorization {
    pub actor: Actor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_behalf_of: Option<UserId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_snapshot_id: Option<ExecutionPolicySnapshotId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Envelope of 06 section 7.1, without `commandType` and `payload` (see `Command`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommandEnvelope {
    pub command_id: CommandId,
    /// Deterministic from the intent, for example `dispatch:<executionId>:<fence>`. 1 to 255 bytes
    /// of printable ASCII.
    pub idempotency_key: String,
    pub node_id: NodeId,
    pub execution_id: AgentExecutionId,
    /// At least 1: the first dispatch raises the fence from 0 (07 section 3.5).
    pub fence: u64,
    pub issued_at: Timestamp,
    /// Later than `issued_at`.
    pub deadline: Timestamp,
    pub authorization: Authorization,
    /// The workflow run id; for a node-only command, the node id (06 section 2).
    pub correlation_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub causation_id: Option<Uuid>,
}

/// Where the repository is (01 section 5.4): exactly one of `repoPath` (personal node, a local
/// path) or `repoUrl` (shared node, an `https` URL).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceDescriptor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DispatchTaskPayload {
    /// The scope of the execution, which every event of it carries (06 section 2.1).
    pub organization_id: OrganizationId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    /// `AgentExecutionInput` (03 section 3.1), a JSON object. Contains no secret.
    pub input: Value,
    pub policy_snapshot: PolicySnapshot,
    /// Must equal `policy_snapshot.compute_hash()` and `policy_snapshot.hash`.
    pub policy_hash: String,
    /// `SecretRef` ids only, never values.
    pub secret_refs: Vec<SecretRefId>,
    pub workspace: WorkspaceDescriptor,
    /// Greater than 0.
    pub lease_ms: u64,
    pub grace_ms: u64,
    pub kill_grace_ms: u64,
    pub credential_injection: CredentialInjection,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelExecutionPayload {
    pub grace_ms: u64,
    pub kill_grace_ms: u64,
    pub reason: CancelReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StopWorkerPayload {
    pub worker_id: WorkerId,
    pub reason: StopWorkerReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolveApprovalPayload {
    pub approval_id: ApprovalId,
    /// Generated by the worker (06 section 4, `APPROVAL_REQUIRED`).
    pub approval_request_id: Uuid,
    pub decision: ApprovalDecision,
    pub reason: Option<String>,
    /// Hash of the command the approval UI showed: 64 lowercase hex (D35; 05 section 7, 03
    /// section 6). The worker gate compares it with the held call.
    pub command_sha256: String,
}

/// Serialises as the inner payload object; the type name is `command.command_type`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum CommandPayload {
    /// Boxed: the snapshot makes this variant much larger than the others.
    DispatchTask(Box<DispatchTaskPayload>),
    CancelExecution(CancelExecutionPayload),
    StopWorker(StopWorkerPayload),
    ResolveApproval(ResolveApprovalPayload),
}

impl CommandPayload {
    pub fn command_type(&self) -> CommandType {
        match self {
            Self::DispatchTask(_) => CommandType::DispatchTask,
            Self::CancelExecution(_) => CommandType::CancelExecution,
            Self::StopWorker(_) => CommandType::StopWorker,
            Self::ResolveApproval(_) => CommandType::ResolveApproval,
        }
    }

    fn validate(&self, envelope: &CommandEnvelope) -> Result<(), CommandError> {
        match self {
            Self::DispatchTask(p) => {
                if !p.input.is_object() {
                    return Err(CommandError::Invalid("input"));
                }
                p.policy_snapshot.validate()?;
                if p.policy_hash != p.policy_snapshot.hash || !p.policy_snapshot.hash_matches() {
                    return Err(CommandError::PolicyHashMismatch);
                }
                if p.policy_snapshot.agent_execution_id != envelope.execution_id {
                    return Err(CommandError::SnapshotExecutionMismatch);
                }
                if let Some(id) = &envelope.authorization.policy_snapshot_id
                    && *id != p.policy_snapshot.id
                {
                    return Err(CommandError::SnapshotIdMismatch);
                }
                if p.lease_ms == 0 {
                    return Err(CommandError::Invalid("leaseMs"));
                }
                p.workspace.validate()
            }
            Self::CancelExecution(_) | Self::StopWorker(_) => Ok(()),
            Self::ResolveApproval(p) => {
                if p.command_sha256.len() != 64
                    || !p
                        .command_sha256
                        .bytes()
                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                {
                    return Err(CommandError::Invalid("commandSha256"));
                }
                match &p.reason {
                    Some(r) => check_text(r, MAX_REASON_BYTES, "reason"),
                    None => Ok(()),
                }
            }
        }
    }
}

impl WorkspaceDescriptor {
    fn validate(&self) -> Result<(), CommandError> {
        match (&self.repo_path, &self.repo_url) {
            (Some(path), None) if is_safe_abs_path(path) => {}
            (None, Some(url)) if is_safe_https_url(url) => {}
            _ => return Err(CommandError::Invalid("workspace")),
        }
        match &self.revision {
            Some(r) => check_text(r, 256, "workspace.revision"),
            None => Ok(()),
        }
    }
}

/// A validated command. Fields are private so that every value went through `Command::new`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    envelope: CommandEnvelope,
    payload: CommandPayload,
}

impl Command {
    pub fn new(envelope: CommandEnvelope, payload: CommandPayload) -> Result<Self, CommandError> {
        let key = envelope.idempotency_key.as_bytes();
        if key.is_empty()
            || key.len() > MAX_IDEMPOTENCY_KEY_BYTES
            || !key.iter().all(u8::is_ascii_graphic)
        {
            return Err(CommandError::Invalid("idempotencyKey"));
        }
        // `fence` is stored as a signed 64-bit integer.
        if envelope.fence == 0 || envelope.fence > i64::MAX as u64 {
            return Err(CommandError::Invalid("fence"));
        }
        if envelope.deadline <= envelope.issued_at {
            return Err(CommandError::Invalid("deadline"));
        }
        if let Actor::System(id) = &envelope.authorization.actor
            && (id.is_empty()
                || id.len() > MAX_ACTOR_ID_BYTES
                || !id.bytes().all(|b| b.is_ascii_graphic()))
        {
            return Err(CommandError::Invalid("authorization.actor"));
        }
        if let Some(reason) = &envelope.authorization.reason {
            check_text(reason, MAX_REASON_BYTES, "authorization.reason")?;
        }
        payload.validate(&envelope)?;
        Ok(Self { envelope, payload })
    }

    pub fn command_type(&self) -> CommandType {
        self.payload.command_type()
    }

    pub fn envelope(&self) -> &CommandEnvelope {
        &self.envelope
    }

    pub fn payload(&self) -> &CommandPayload {
        &self.payload
    }
}

/// D29 (06 section 11, 08 section 9a): `https://`, a non-empty host, no userinfo, no whitespace or
/// control character, at most 2048 bytes. A token never travels in the URL.
fn is_safe_https_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    if url.len() > 2048 || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if authority.starts_with('[') {
        authority
    } else {
        authority.split(':').next().unwrap_or("")
    };
    !host.is_empty() && !authority.contains('@')
}

/// At most `max` bytes and no control character (a reason is shown to people and written to logs).
fn check_text(s: &str, max: usize, field: &'static str) -> Result<(), CommandError> {
    if s.len() <= max && !s.chars().any(char::is_control) {
        Ok(())
    } else {
        Err(CommandError::Invalid(field))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::fixtures::SNAPSHOT_JSON;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn ts(s: &str) -> Timestamp {
        Timestamp::parse(s).unwrap()
    }

    fn snapshot() -> PolicySnapshot {
        PolicySnapshot::from_json(SNAPSHOT_JSON.as_bytes()).unwrap()
    }

    fn exec_id() -> AgentExecutionId {
        snapshot().agent_execution_id
    }

    fn envelope() -> CommandEnvelope {
        CommandEnvelope {
            command_id: CommandId::from_uuid(id(1)),
            idempotency_key: format!("dispatch:{}:3", exec_id()),
            node_id: NodeId::from_uuid(id(2)),
            execution_id: exec_id(),
            fence: 3,
            issued_at: ts("2026-12-15T08:30:00.000000Z"),
            deadline: ts("2026-12-15T08:31:00.000000Z"),
            authorization: Authorization {
                actor: Actor::System("orchestrator".into()),
                on_behalf_of: Some(UserId::from_uuid(id(3))),
                policy_snapshot_id: Some(snapshot().id),
                reason: Some("submitted".into()),
            },
            correlation_id: id(4),
            causation_id: Some(id(5)),
        }
    }

    fn dispatch() -> DispatchTaskPayload {
        let s = snapshot();
        DispatchTaskPayload {
            organization_id: OrganizationId::from_uuid(id(10)),
            workspace_id: WorkspaceId::from_uuid(id(11)),
            project_id: ProjectId::from_uuid(id(12)),
            input: serde_json::json!({"prompt": "run tests", "attempt": 1}),
            policy_hash: s.hash.clone(),
            policy_snapshot: s,
            secret_refs: vec![SecretRefId::from_uuid(id(6))],
            workspace: WorkspaceDescriptor {
                repo_path: Some("/work/repo".into()),
                repo_url: None,
                revision: Some("main".into()),
            },
            lease_ms: 60_000,
            grace_ms: 5_000,
            kill_grace_ms: 2_000,
            credential_injection: CredentialInjection::Relay,
        }
    }

    fn payloads() -> Vec<CommandPayload> {
        vec![
            CommandPayload::DispatchTask(Box::new(dispatch())),
            CommandPayload::CancelExecution(CancelExecutionPayload {
                grace_ms: 5_000,
                kill_grace_ms: 2_000,
                reason: CancelReason::User,
            }),
            CommandPayload::StopWorker(StopWorkerPayload {
                worker_id: WorkerId::from_uuid(id(7)),
                reason: StopWorkerReason::Fenced,
            }),
            CommandPayload::ResolveApproval(ResolveApprovalPayload {
                approval_id: ApprovalId::from_uuid(id(8)),
                approval_request_id: id(9),
                decision: ApprovalDecision::Granted,
                reason: None,
                command_sha256: "ab".repeat(32),
            }),
        ]
    }

    fn with_envelope(f: impl FnOnce(&mut CommandEnvelope)) -> Result<Command, CommandError> {
        let mut e = envelope();
        f(&mut e);
        Command::new(e, payloads().remove(1))
    }

    // ---- A-22 (domain side): each payload in an envelope with nodeId, executionId, fence

    #[test]
    fn builds_each_of_the_four_commands_and_keeps_the_envelope() {
        let expected = [
            CommandType::DispatchTask,
            CommandType::CancelExecution,
            CommandType::StopWorker,
            CommandType::ResolveApproval,
        ];
        for (payload, ty) in payloads().into_iter().zip(expected) {
            let c = Command::new(envelope(), payload.clone()).unwrap();
            assert_eq!(c.command_type(), ty);
            assert_eq!(c.payload(), &payload);
            assert_eq!(c.envelope(), &envelope());
            assert_eq!(c.envelope().node_id, NodeId::from_uuid(id(2)));
            assert_eq!(c.envelope().execution_id, exec_id());
            assert_eq!(c.envelope().fence, 3);
        }
    }

    #[test]
    fn payload_and_envelope_serialise_to_the_stored_json() {
        let c = Command::new(envelope(), payloads().remove(2)).unwrap();
        assert_eq!(
            serde_json::to_value(c.payload()).unwrap(),
            serde_json::json!({"workerId": id(7).to_string(), "reason": "fenced"})
        );
        let e = serde_json::to_value(c.envelope()).unwrap();
        assert_eq!(e["fence"], 3);
        assert_eq!(
            e["authorization"]["actor"],
            serde_json::json!({"type": "system", "id": "orchestrator"})
        );
        assert_eq!(e["issuedAt"], "2026-12-15T08:30:00.000000Z");
        // optional fields that are absent are omitted
        let mut bare = envelope();
        bare.causation_id = None;
        bare.authorization = Authorization {
            actor: Actor::User(UserId::from_uuid(id(3))),
            on_behalf_of: None,
            policy_snapshot_id: None,
            reason: None,
        };
        let e = serde_json::to_value(&bare).unwrap();
        assert!(e.get("causationId").is_none());
        assert_eq!(
            e["authorization"],
            serde_json::json!({"actor": {"type": "user", "id": id(3).to_string()}})
        );
        // the payload types parse back from their stored form
        let p = serde_json::to_value(&payloads()[0]).unwrap();
        assert_eq!(
            serde_json::from_value::<DispatchTaskPayload>(p).unwrap(),
            dispatch()
        );
    }

    #[test]
    fn command_type_strings_and_upload_artifact() {
        let names: Vec<_> = CommandType::ALL.iter().map(|t| t.as_str()).collect();
        assert_eq!(
            names,
            [
                "DISPATCH_TASK",
                "CANCEL_EXECUTION",
                "STOP_WORKER",
                "RESOLVE_APPROVAL",
                "UPLOAD_ARTIFACT"
            ]
        );
        assert!("upload_artifact".parse::<CommandType>().is_err());
        assert!("START_WORKER".parse::<CommandType>().is_err());
        for t in CommandType::ALL {
            let r = t.ensure_constructible();
            if *t == CommandType::UploadArtifact {
                assert_eq!(
                    r,
                    Err(CommandError::NotConstructible(CommandType::UploadArtifact))
                );
            } else {
                assert_eq!(r, Ok(()));
            }
        }
        // no payload variant maps to UPLOAD_ARTIFACT
        assert!(
            payloads()
                .iter()
                .all(|p| p.command_type() != CommandType::UploadArtifact)
        );
    }

    // ---- envelope refusals

    #[test]
    fn refuses_a_bad_idempotency_key() {
        for bad in ["", "has space", "tab\t", "é", &"k".repeat(256)] {
            let r = with_envelope(|e| e.idempotency_key = bad.to_owned());
            assert_eq!(r, Err(CommandError::Invalid("idempotencyKey")), "{bad:?}");
        }
        assert!(with_envelope(|e| e.idempotency_key = "k".repeat(255)).is_ok());
    }

    #[test]
    fn refuses_a_fence_outside_one_to_i64_max() {
        for bad in [0, i64::MAX as u64 + 1, u64::MAX] {
            assert_eq!(
                with_envelope(|e| e.fence = bad),
                Err(CommandError::Invalid("fence")),
                "{bad}"
            );
        }
        assert!(with_envelope(|e| e.fence = 1).is_ok());
        assert!(with_envelope(|e| e.fence = i64::MAX as u64).is_ok());
    }

    #[test]
    fn refuses_a_deadline_that_is_not_after_issued_at() {
        for deadline in ["2026-12-15T08:30:00.000000Z", "2026-12-15T08:29:59.999999Z"] {
            let r = with_envelope(|e| e.deadline = ts(deadline));
            assert_eq!(r, Err(CommandError::Invalid("deadline")), "{deadline}");
        }
        assert!(with_envelope(|e| e.deadline = ts("2026-12-15T08:30:00.000001Z")).is_ok());
    }

    #[test]
    fn refuses_a_bad_actor_or_reason() {
        for bad in ["", "has space", &"s".repeat(65)] {
            let r = with_envelope(|e| e.authorization.actor = Actor::System(bad.to_owned()));
            assert_eq!(
                r,
                Err(CommandError::Invalid("authorization.actor")),
                "{bad:?}"
            );
        }
        for bad in ["a\nb", "\u{7}"] {
            let r = with_envelope(|e| e.authorization.reason = Some(bad.to_owned()));
            assert_eq!(r, Err(CommandError::Invalid("authorization.reason")));
        }
        let r = with_envelope(|e| e.authorization.reason = Some("r".repeat(MAX_REASON_BYTES + 1)));
        assert_eq!(r, Err(CommandError::Invalid("authorization.reason")));
        assert!(
            with_envelope(|e| e.authorization.reason = Some("r".repeat(MAX_REASON_BYTES))).is_ok()
        );
    }

    // ---- DISPATCH_TASK

    #[test]
    fn a_dispatch_payload_needs_the_three_ids_of_its_scope() {
        let full = serde_json::to_value(dispatch()).unwrap();
        for (field, n) in [
            ("organizationId", 10),
            ("workspaceId", 11),
            ("projectId", 12),
        ] {
            assert_eq!(full[field], id(n).to_string(), "{field}");
            for bad in [None, Some("")] {
                let mut v = full.clone();
                let object = v.as_object_mut().unwrap();
                match bad {
                    Some(text) => object.insert(field.to_owned(), text.into()),
                    None => object.remove(field),
                };
                let parsed = serde_json::from_value::<DispatchTaskPayload>(v);
                assert!(parsed.is_err(), "{field} {bad:?}");
            }
        }
    }

    fn dispatch_with(f: impl FnOnce(&mut DispatchTaskPayload)) -> Result<Command, CommandError> {
        let mut p = dispatch();
        f(&mut p);
        Command::new(envelope(), CommandPayload::DispatchTask(Box::new(p)))
    }

    #[test]
    fn dispatch_refuses_a_hash_that_does_not_match() {
        // carried hash differs from the snapshot's own field
        let r = dispatch_with(|p| p.policy_hash = format!("sha256:{}", "0".repeat(64)));
        assert_eq!(r, Err(CommandError::PolicyHashMismatch));
        // the snapshot content changed after sealing: its `hash` field is stale
        let r = dispatch_with(|p| p.policy_snapshot.limits.max_events += 1);
        assert_eq!(r, Err(CommandError::PolicyHashMismatch));
        // a changed and resealed snapshot is accepted
        assert!(
            dispatch_with(|p| {
                p.policy_snapshot.limits.max_events += 1;
                p.policy_snapshot = p.policy_snapshot.clone().sealed();
                p.policy_hash = p.policy_snapshot.hash.clone();
            })
            .is_ok()
        );
    }

    #[test]
    fn dispatch_refuses_a_snapshot_that_breaks_the_schema_rules() {
        let r = dispatch_with(|p| {
            p.policy_snapshot.filesystem.deny.push("relative".into());
            p.policy_snapshot = p.policy_snapshot.clone().sealed();
            p.policy_hash = p.policy_snapshot.hash.clone();
        });
        assert_eq!(
            r,
            Err(CommandError::Policy(PolicyError::Invalid(
                "filesystem.deny"
            )))
        );
    }

    #[test]
    fn dispatch_refuses_a_snapshot_of_another_execution() {
        let r = dispatch_with(|p| {
            p.policy_snapshot.agent_execution_id = AgentExecutionId::from_uuid(id(99));
            p.policy_snapshot = p.policy_snapshot.clone().sealed();
            p.policy_hash = p.policy_snapshot.hash.clone();
        });
        assert_eq!(r, Err(CommandError::SnapshotExecutionMismatch));
    }

    #[test]
    fn dispatch_refuses_bad_input_lease_and_workspace() {
        for bad in [Value::Null, serde_json::json!([]), serde_json::json!("x")] {
            assert_eq!(
                dispatch_with(|p| p.input = bad.clone()),
                Err(CommandError::Invalid("input"))
            );
        }
        assert_eq!(
            dispatch_with(|p| p.lease_ms = 0),
            Err(CommandError::Invalid("leaseMs"))
        );
        assert!(dispatch_with(|p| p.grace_ms = 0).is_ok());
        let ws = |path: Option<&str>, url: Option<&str>| WorkspaceDescriptor {
            repo_path: path.map(str::to_owned),
            repo_url: url.map(str::to_owned),
            revision: None,
        };
        for bad in [
            ws(None, None),
            ws(Some("/a"), Some("https://h/r.git")),
            ws(Some("rel/path"), None),
            ws(Some("/a/../b"), None),
            ws(None, Some("http://h/r.git")),
            ws(None, Some("git@h:r.git")),
            ws(None, Some("file:///r")),
            ws(None, Some("https://")),
        ] {
            assert_eq!(
                dispatch_with(|p| p.workspace = bad.clone()),
                Err(CommandError::Invalid("workspace")),
                "{bad:?}"
            );
        }
        assert!(dispatch_with(|p| p.workspace = ws(None, Some("https://h.example/r.git"))).is_ok());
        let long_rev = WorkspaceDescriptor {
            revision: Some("r".repeat(257)),
            ..ws(Some("/a"), None)
        };
        assert!(dispatch_with(|p| p.workspace = long_rev.clone()).is_err());
    }

    #[test]
    fn dispatch_refuses_a_repo_url_with_userinfo_or_unsafe_characters() {
        let url = |u: &str| WorkspaceDescriptor {
            repo_path: None,
            repo_url: Some(u.to_owned()),
            revision: None,
        };
        let long = format!("https://h/{}", "a".repeat(2048));
        for bad in [
            "https://user:TOKEN@host/repo.git",
            "https://TOKEN@host/repo.git",
            "https://@host/repo.git",
            "https://host@evil/r.git",
            "https://h.example/r .git",
            "https://h.example/r.git\r\n",
            "https://h.example/r\t.git",
            "https://h.example/r\u{0}.git",
            "https://h.example/r\u{a0}.git",
            "https:///r.git",
            "https://:443/r.git",
            "https://?x=1",
            long.as_str(),
        ] {
            assert_eq!(
                dispatch_with(|p| p.workspace = url(bad)),
                Err(CommandError::Invalid("workspace")),
                "{bad:?}"
            );
        }
        for ok in [
            "https://h.example/r.git",
            "https://h.example:8443/r.git",
            "https://[::1]:8443/r.git",
            "https://h.example/a@b/r.git",
            "https://h.example",
        ] {
            assert!(dispatch_with(|p| p.workspace = url(ok)).is_ok(), "{ok:?}");
        }
    }

    #[test]
    fn dispatch_refuses_an_authorization_snapshot_id_that_is_not_the_snapshot() {
        let mut e = envelope();
        e.authorization.policy_snapshot_id = Some(ExecutionPolicySnapshotId::from_uuid(id(98)));
        let r = Command::new(e, CommandPayload::DispatchTask(Box::new(dispatch())));
        assert_eq!(r, Err(CommandError::SnapshotIdMismatch));
        // unset is accepted; equal is accepted (the default envelope)
        let mut e = envelope();
        e.authorization.policy_snapshot_id = None;
        assert!(Command::new(e, CommandPayload::DispatchTask(Box::new(dispatch()))).is_ok());
        assert!(
            Command::new(
                envelope(),
                CommandPayload::DispatchTask(Box::new(dispatch()))
            )
            .is_ok()
        );
    }

    // ---- the other payloads

    fn resolve_with_hash(h: &str) -> Result<Command, CommandError> {
        Command::new(
            envelope(),
            CommandPayload::ResolveApproval(ResolveApprovalPayload {
                approval_id: ApprovalId::from_uuid(id(8)),
                approval_request_id: id(9),
                decision: ApprovalDecision::Granted,
                reason: None,
                command_sha256: h.to_owned(),
            }),
        )
    }

    #[test]
    fn resolve_requires_a_64_lowercase_hex_command_sha256() {
        assert!(resolve_with_hash(&"0123456789abcdef".repeat(4)).is_ok());
        for bad in [
            "",
            "ab",
            &"a".repeat(63),
            &"a".repeat(65),
            &"A".repeat(64),
            &"g".repeat(64),
            &format!("sha256:{}", "a".repeat(58)),
            &format!("{}\n", "a".repeat(63)),
        ] {
            assert_eq!(
                resolve_with_hash(bad),
                Err(CommandError::Invalid("commandSha256")),
                "{bad:?}"
            );
        }
        // the wire form requires the field
        let ok = format!(
            "{{\"approvalId\":\"{}\",\"approvalRequestId\":\"{}\",\"decision\":\"granted\",\"reason\":null}}",
            id(8),
            id(9)
        );
        assert!(serde_json::from_str::<ResolveApprovalPayload>(&ok).is_err());
    }

    #[test]
    fn resolve_refuses_a_bad_reason() {
        let long = "r".repeat(MAX_REASON_BYTES + 1);
        for bad in [long.as_str(), "line\nbreak"] {
            let resolve = CommandPayload::ResolveApproval(ResolveApprovalPayload {
                approval_id: ApprovalId::from_uuid(id(8)),
                approval_request_id: id(9),
                decision: ApprovalDecision::Rejected,
                reason: Some(bad.to_owned()),
                command_sha256: "ab".repeat(32),
            });
            assert_eq!(
                Command::new(envelope(), resolve),
                Err(CommandError::Invalid("reason"))
            );
        }
    }

    #[test]
    fn cancel_reason_is_user_or_timeout_only() {
        assert_eq!(CancelReason::ALL.len(), 2);
        assert_eq!("user".parse::<CancelReason>(), Ok(CancelReason::User));
        assert_eq!("timeout".parse::<CancelReason>(), Ok(CancelReason::Timeout));
        // `node_shutdown` is daemon-only; free text and case variants are refused
        for bad in ["node_shutdown", "User", "", "because I said so"] {
            assert!(bad.parse::<CancelReason>().is_err(), "{bad:?}");
            let json = format!("{{\"graceMs\":1,\"killGraceMs\":1,\"reason\":{bad:?}}}");
            assert!(serde_json::from_str::<CancelExecutionPayload>(&json).is_err());
        }
        let p = CancelExecutionPayload {
            grace_ms: 1,
            kill_grace_ms: 2,
            reason: CancelReason::Timeout,
        };
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            serde_json::json!({"graceMs": 1, "killGraceMs": 2, "reason": "timeout"})
        );
    }

    #[test]
    fn envelope_requires_execution_id_and_fence() {
        // D7: both are required for every command; the envelope has no default for them.
        let full = serde_json::to_value(envelope()).unwrap();
        assert!(serde_json::from_value::<CommandEnvelope>(full.clone()).is_ok());
        for field in ["executionId", "fence"] {
            let mut v = full.clone();
            v.as_object_mut().unwrap().remove(field);
            assert!(
                serde_json::from_value::<CommandEnvelope>(v).is_err(),
                "{field}"
            );
        }
        // the payloads do not repeat them
        for payload in payloads() {
            let v = serde_json::to_value(&payload).unwrap();
            assert!(v.get("executionId").is_none() && v.get("fence").is_none());
        }
    }

    #[test]
    fn closed_vocabularies_reject_other_strings() {
        assert!("expired".parse::<StopWorkerReason>().is_err());
        assert_eq!(
            "cancel_unconfirmed".parse::<StopWorkerReason>().unwrap(),
            StopWorkerReason::CancelUnconfirmed
        );
        assert!("approved".parse::<ApprovalDecision>().is_err());
        assert!("file".parse::<CredentialInjection>().is_err());
        assert!(
            serde_json::from_str::<StopWorkerPayload>(&format!(
                "{{\"workerId\":\"{}\",\"reason\":\"gone\"}}",
                id(7)
            ))
            .is_err()
        );
        // an unknown field is not ignored
        assert!(
            serde_json::from_str::<CancelExecutionPayload>(
                "{\"graceMs\":1,\"killGraceMs\":1,\"reason\":\"user\",\"x\":1}"
            )
            .is_err()
        );
    }
}
