//! One struct per table of `docs/p0/07` section 3 (28 tables). Frozen as part of C2.
//!
//! Conventions:
//! - Field names are the column names. "O/W/P" tables carry `organization_id`, `workspace_id` and
//!   `project_id` (all three required; 07 section 2).
//! - `Option` marks a column the doc calls "rỗng" (empty allowed) or one that is unknown until a later
//!   step (for example `ended_at`). Every other column is required.
//! - Documents with a schema owned elsewhere (`content`, `payload`, `input`, `output`, `spec`) are
//!   `serde_json::Value`.
//! - Counters (`fence`, `attempt`, `seq`) are `u64` like the wire (`uint64`); sizes and small counts are
//!   `u32` or `u64`. `wb-store` converts from the Postgres signed types and rejects a negative value.
//! - `Redacted<T>` hides secret material and hashes of secrets from `Debug`.
//! - Not modelled: generated columns (`project.repo_secret_purpose`). Text columns whose values are
//!   owned by `event.rs` or `command.rs` (`event_stream.kind`, `platform_event.event_type`,
//!   `command.command_type`) are `String`: `entity` does not depend on those modules (WB-001 2.2).
//! - Rows of `platform_event` and `command` are `PlatformEventRow` and `CommandRow`, so they do not
//!   clash with `event::PlatformEvent` and `command::Command`.

use std::fmt;

use serde_json::Value as Json;
use time::OffsetDateTime as Ts;
use uuid::Uuid;

use crate::ids::*;
use crate::state::{AgentExecutionState, RunSubState, WorkflowRunState, WorkflowTaskState};
use crate::values::{AgentFrameworkId, CredentialMode, IsolationProfile, NodeKind, str_enum};

/// A value that must never reach a log: `Debug` prints `<redacted>`. The field is public so that
/// `wb-store` can read and write it.
#[derive(Clone, PartialEq, Eq)]
pub struct Redacted<T>(pub T);

impl<T> fmt::Debug for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

str_enum! {
    pub enum UserStatus {
        Active => "active",
        Disabled => "disabled",
    }
}

str_enum! {
    /// Roles of 08 section 2.
    pub enum MemberRole {
        Admin => "admin",
        Maintainer => "maintainer",
        Operator => "operator",
        Viewer => "viewer",
    }
}

str_enum! {
    pub enum NodeStatus {
        Pending => "pending",
        Online => "online",
        Unreachable => "unreachable",
        Disabled => "disabled",
    }
}

str_enum! {
    pub enum AdapterImpl {
        ClaudeCode => "claude_code",
        Acp => "acp",
    }
}

str_enum! {
    pub enum TimerKind {
        RetryBackoff => "retry_backoff",
        ApprovalExpiry => "approval_expiry",
        CancelGrace => "cancel_grace",
        ExecutionTimeout => "execution_timeout",
        EvidenceWait => "evidence_wait",
    }
}

str_enum! {
    pub enum ApprovalState {
        Pending => "pending",
        Granted => "granted",
        Rejected => "rejected",
        Expired => "expired",
        Cancelled => "cancelled",
    }
}

str_enum! {
    pub enum CommandStatus {
        Pending => "pending",
        Sent => "sent",
        Delivered => "delivered",
        Expired => "expired",
    }
}

str_enum! {
    /// `platform_event.disposition` (ADR-0015).
    pub enum EventDisposition {
        Accepted => "accepted",
        Fenced => "fenced",
        Quarantined => "quarantined",
    }
}

str_enum! {
    pub enum EvidenceStatus {
        Pending => "pending",
        Stored => "stored",
        Failed => "failed",
    }
}

str_enum! {
    pub enum SecretPurpose {
        ModelApiKey => "model_api_key",
        GitToken => "git_token",
    }
}

str_enum! {
    pub enum ActorType {
        User => "user",
        System => "system",
        Node => "node",
    }
}

str_enum! {
    pub enum AuditOutcome {
        Success => "success",
        Denied => "denied",
        Error => "error",
    }
}

// 3.1 Tenancy and users

#[derive(Debug, Clone, PartialEq)]
pub struct Organization {
    pub id: OrganizationId,
    pub slug: String,
    pub name: String,
    /// Policy ceiling of tier 1 (08 section 2); `None` is the installation baseline.
    pub default_policy: Option<Json>,
    pub created_at: Ts,
    pub archived_at: Option<Ts>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub organization_id: OrganizationId,
    pub slug: String,
    pub name: String,
    pub default_policy: Option<Json>,
    pub created_at: Ts,
    pub archived_at: Option<Ts>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub id: ProjectId,
    pub organization_id: OrganizationId,
    pub workspace_id: WorkspaceId,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    /// `https://` only (08 section 9a).
    pub repo_url: Option<String>,
    pub repo_secret_ref_id: Option<SecretRefId>,
    pub default_policy: Option<Json>,
    pub created_by: UserId,
    pub created_at: Ts,
    pub archived_at: Option<Ts>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppUser {
    pub id: UserId,
    /// `citext` in the database.
    pub email: String,
    pub display_name: String,
    pub password_hash: Redacted<String>,
    pub status: UserStatus,
    pub is_installation_admin: bool,
    pub created_at: Ts,
    pub last_login_at: Option<Ts>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UserSession {
    /// Lowercase hex SHA-256 of the cookie value. The cookie value is never stored.
    pub id: Redacted<String>,
    pub user_id: UserId,
    pub created_at: Ts,
    pub expires_at: Ts,
    pub last_seen_at: Ts,
    pub revoked_at: Option<Ts>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Membership {
    pub id: MembershipId,
    pub user_id: UserId,
    pub organization_id: OrganizationId,
    /// `None` = the whole organization.
    pub workspace_id: Option<WorkspaceId>,
    /// `None` = the whole workspace.
    pub project_id: Option<ProjectId>,
    pub role: MemberRole,
    pub created_by: Option<UserId>,
    pub created_at: Ts,
}

// 3.2 Node

#[derive(Debug, Clone, PartialEq)]
pub struct ExecutionNode {
    pub id: NodeId,
    pub organization_id: OrganizationId,
    /// `None` = serves every workspace of the organization.
    pub workspace_id: Option<WorkspaceId>,
    pub name: String,
    pub kind: NodeKind,
    /// Required when `kind` is `personal`.
    pub owner_user_id: Option<UserId>,
    pub status: NodeStatus,
    pub cert_serial: Option<String>,
    pub prev_cert_serial: Option<String>,
    pub cert_first_used_at: Option<Ts>,
    pub activated_at: Option<Ts>,
    pub activated_by: Option<UserId>,
    pub pubkey_sha256: Option<String>,
    pub disabled_by: Option<UserId>,
    pub cert_expires_at: Option<Ts>,
    pub last_boot_id: Option<BootId>,
    pub last_heartbeat_at: Option<Ts>,
    pub daemon_version: Option<String>,
    pub protocol_version: Option<String>,
    pub os: Option<String>,
    pub arch: Option<String>,
    pub capacity_total: u32,
    pub capacity_used: u32,
    pub enrolled_at: Option<Ts>,
    pub disabled_at: Option<Ts>,
    pub created_at: Ts,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NodeCapability {
    pub node_id: NodeId,
    /// For example `framework/claude-code`, `isolation/process`.
    pub key: String,
    pub value: Json,
    pub reported_at: Ts,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnrollmentToken {
    pub id: EnrollmentTokenId,
    pub organization_id: OrganizationId,
    pub token_hash: Redacted<String>,
    pub node_kind: NodeKind,
    pub owner_user_id: Option<UserId>,
    pub workspace_id: Option<WorkspaceId>,
    /// `None` = new node; a value = re-enroll exactly that node (04 section 6).
    pub reenroll_node_id: Option<NodeId>,
    pub created_by: UserId,
    pub created_at: Ts,
    pub expires_at: Ts,
    pub used_at: Option<Ts>,
    pub used_by_node_id: Option<NodeId>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PkiCa {
    pub id: PkiCaId,
    pub cert_pem: String,
    pub fingerprint_sha256: String,
    pub key_ciphertext: Redacted<Vec<u8>>,
    pub wrapped_dek: Redacted<Vec<u8>>,
    pub key_id: String,
    pub not_after: Ts,
    pub created_at: Ts,
    pub retired_at: Option<Ts>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NodeProjectConsent {
    pub id: NodeProjectConsentId,
    pub organization_id: OrganizationId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    pub node_id: NodeId,
    /// Must be the node owner.
    pub granted_by: UserId,
    pub scope: Json,
    pub granted_at: Ts,
    pub revoked_at: Option<Ts>,
}

// 3.3 Agent

#[derive(Debug, Clone, PartialEq)]
pub struct AgentFramework {
    pub id: AgentFrameworkId,
    /// `None` for a framework with no adapter in P0 (the seeded placeholders).
    pub adapter_impl: Option<AdapterImpl>,
    pub display_name: String,
    pub enabled: bool,
    pub min_version: Option<String>,
    pub created_at: Ts,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentDefinition {
    pub id: AgentDefinitionId,
    pub organization_id: OrganizationId,
    pub workspace_id: Option<WorkspaceId>,
    pub project_id: Option<ProjectId>,
    pub name: String,
    pub version: u32,
    pub framework_id: AgentFrameworkId,
    pub prompt_template: String,
    pub tools: Json,
    pub output_schema: Option<Json>,
    pub default_policy: Option<Json>,
    pub model: Option<String>,
    pub created_by: UserId,
    pub created_at: Ts,
    pub archived_at: Option<Ts>,
}

// 3.4 Workflow

#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowDefinition {
    pub id: WorkflowDefinitionId,
    pub organization_id: OrganizationId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    pub name: String,
    pub version: u32,
    pub spec: Json,
    pub spec_sha256: String,
    pub created_by: UserId,
    pub created_at: Ts,
    pub archived_at: Option<Ts>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowRun {
    pub id: WorkflowRunId,
    pub organization_id: OrganizationId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    pub workflow_definition_id: WorkflowDefinitionId,
    /// `native` in P0 (ADR-0004).
    pub backend: String,
    pub state: WorkflowRunState,
    pub sub_state: Option<RunSubState>,
    pub inputs: Json,
    pub result: Option<Json>,
    pub failure: Option<Json>,
    pub cancel_requested_at: Option<Ts>,
    pub cancel_requested_by: Option<UserId>,
    pub submitted_by: UserId,
    pub idempotency_key: String,
    pub created_at: Ts,
    pub started_at: Option<Ts>,
    pub ended_at: Option<Ts>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowTask {
    pub id: WorkflowTaskId,
    pub run_id: WorkflowRunId,
    pub organization_id: OrganizationId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    pub task_key: String,
    pub state: WorkflowTaskState,
    /// `task_key`s of the tasks this one waits for.
    pub depends_on: Vec<String>,
    pub agent_definition_id: AgentDefinitionId,
    pub idempotent: bool,
    /// Merged with the defaults at R5 (05 section 6.1).
    pub retry_policy: Json,
    /// Counters per retry class.
    pub retry_counts: Json,
    pub current_execution_id: Option<AgentExecutionId>,
    pub result: Option<Json>,
    pub failure: Option<Json>,
    pub created_at: Ts,
    pub started_at: Option<Ts>,
    pub ended_at: Option<Ts>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowTimer {
    pub id: WorkflowTimerId,
    pub run_id: WorkflowRunId,
    pub task_id: Option<WorkflowTaskId>,
    pub execution_id: Option<AgentExecutionId>,
    pub kind: TimerKind,
    pub dedupe_key: String,
    pub due_at: Ts,
    pub fired_at: Option<Ts>,
    pub payload: Json,
    pub created_at: Ts,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Approval {
    pub id: ApprovalId,
    pub organization_id: OrganizationId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    pub run_id: WorkflowRunId,
    pub task_id: WorkflowTaskId,
    pub execution_id: AgentExecutionId,
    pub fence: u64,
    /// Generated by the worker.
    pub approval_request_id: Uuid,
    /// `shell_command` in P0.
    pub kind: String,
    /// Redacted before storage.
    pub request: Json,
    /// SHA-256 of the exact argv and `cwd` (05 section 7).
    pub command_sha256: String,
    pub state: ApprovalState,
    pub requested_at: Ts,
    pub expires_at: Ts,
    pub decided_by: Option<UserId>,
    pub decided_at: Option<Ts>,
    pub decision_reason: Option<String>,
}

// 3.5 Execution

/// Both column groups of `agent_execution`: state group (Workflow Orchestrator) and lease group
/// (Task Dispatcher); 07 section 4.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentExecution {
    // state group
    pub id: AgentExecutionId,
    pub task_id: WorkflowTaskId,
    pub run_id: WorkflowRunId,
    pub organization_id: OrganizationId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    /// Subagent record (D-07); the lease group of such a row holds placeholders.
    pub parent_execution_id: Option<AgentExecutionId>,
    pub agent_definition_id: AgentDefinitionId,
    pub framework_id: AgentFrameworkId,
    pub state: AgentExecutionState,
    /// `None` until E2 writes the snapshot.
    pub policy_snapshot_id: Option<ExecutionPolicySnapshotId>,
    pub credential_mode: Option<CredentialMode>,
    pub input: Json,
    pub output: Option<Json>,
    /// `code`, `class`, `message`.
    pub error: Option<Json>,
    pub usage: Option<Json>,
    pub cancel_unconfirmed: bool,
    /// Daemon end-of-attempt event waiting for `final_worker_seq` (05 section 4.1).
    pub deferred_exit: Option<Json>,
    pub created_at: Ts,
    pub started_at: Option<Ts>,
    pub ended_at: Option<Ts>,
    // lease group
    pub node_id: Option<NodeId>,
    pub fence: u64,
    pub attempt: u64,
    pub lease_expires_at: Option<Ts>,
    pub assigned_at: Option<Ts>,
    pub current_worker_id: Option<WorkerId>,
    pub last_rejected_node_id: Option<NodeId>,
    pub last_rejected_at: Option<Ts>,
    pub reconcile_started_at: Option<Ts>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExecutionPolicySnapshot {
    pub id: ExecutionPolicySnapshotId,
    pub organization_id: OrganizationId,
    pub project_id: ProjectId,
    pub schema_version: u32,
    /// Opaque here; the schema belongs to 08 (`policy.rs`).
    pub content: Json,
    pub content_sha256: String,
    /// Copied from `content` so the dispatcher can filter.
    pub isolation: IsolationProfile,
    pub credential_mode: CredentialMode,
    pub created_at: Ts,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkerInstance {
    /// Equals `workerId` and the `streamId` of the worker stream.
    pub id: WorkerId,
    pub organization_id: OrganizationId,
    pub agent_execution_id: AgentExecutionId,
    pub attempt: u64,
    pub fence: u64,
    pub node_id: NodeId,
    /// D17: `None` until `WORKER_STARTED`; the row can be created by an earlier event (07 section 3.5).
    pub daemon_boot_id: Option<BootId>,
    pub isolation_profile: Option<IsolationProfile>,
    pub pid: Option<u32>,
    pub started_at: Option<Ts>,
    pub exited_at: Option<Ts>,
    pub exit_code: Option<i32>,
    pub exit_signal: Option<String>,
    pub resource_usage: Option<Json>,
    pub final_worker_seq: Option<u64>,
}

// 3.6 Event and command

#[derive(Debug, Clone, PartialEq)]
pub struct EventStream {
    pub stream_id: StreamId,
    /// `worker`, `daemon`, `run` or `node` (06 section 3); typed in `event::StreamKind`.
    pub kind: String,
    pub organization_id: OrganizationId,
    pub node_id: Option<NodeId>,
    pub workflow_run_id: Option<WorkflowRunId>,
    pub agent_execution_id: Option<AgentExecutionId>,
    pub last_seq: u64,
    pub created_at: Ts,
    pub closed_at: Option<Ts>,
}

/// Row of `platform_event`. Columns map 1 to 1 to the envelope of 06 section 2; which are optional per
/// stream kind is 06 section 2.1.
#[derive(Debug, Clone, PartialEq)]
pub struct PlatformEventRow {
    pub stream_id: StreamId,
    pub seq: u64,
    pub event_id: EventId,
    /// Name of 06 section 4, for example `EXECUTION_STARTED`.
    pub event_type: String,
    pub schema_version: u32,
    pub organization_id: OrganizationId,
    pub workspace_id: Option<WorkspaceId>,
    pub project_id: Option<ProjectId>,
    pub workflow_run_id: Option<WorkflowRunId>,
    pub task_id: Option<WorkflowTaskId>,
    pub execution_id: Option<AgentExecutionId>,
    pub node_id: Option<NodeId>,
    pub worker_id: Option<WorkerId>,
    pub fence: Option<u64>,
    /// `platform`, `daemon`, `worker` or `agent`.
    pub source_type: String,
    pub source_id: String,
    pub correlation_id: Uuid,
    pub causation_id: Option<Uuid>,
    pub occurred_at: Ts,
    pub recorded_at: Ts,
    pub payload: Json,
    pub disposition: EventDisposition,
}

/// Row of `command` (the outbox).
#[derive(Debug, Clone, PartialEq)]
pub struct CommandRow {
    pub command_id: CommandId,
    pub idempotency_key: String,
    /// Name of 06 section 7, for example `DISPATCH_TASK`.
    pub command_type: String,
    pub organization_id: OrganizationId,
    pub node_id: NodeId,
    pub workflow_run_id: Option<WorkflowRunId>,
    pub agent_execution_id: Option<AgentExecutionId>,
    pub fence: Option<u64>,
    /// Never holds a secret value (06 section 11).
    pub payload: Json,
    pub authorization: Json,
    pub correlation_id: Uuid,
    pub causation_id: Option<Uuid>,
    pub deadline: Ts,
    pub status: CommandStatus,
    pub created_at: Ts,
    pub sent_at: Option<Ts>,
    pub delivered_at: Option<Ts>,
    pub expired_at: Option<Ts>,
}

// 3.7 Evidence, secret, audit

#[derive(Debug, Clone, PartialEq)]
pub struct EvidenceArtifact {
    pub id: EvidenceArtifactId,
    pub organization_id: OrganizationId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    pub run_id: WorkflowRunId,
    pub task_id: WorkflowTaskId,
    pub execution_id: AgentExecutionId,
    pub worker_instance_id: WorkerId,
    pub logical_path: String,
    pub media_type: String,
    pub size_bytes: u64,
    /// Hash of the stored content; `None` until stored.
    pub sha256: Option<String>,
    /// Hash declared in `EVIDENCE_CREATED`.
    pub declared_sha256: String,
    pub status: EvidenceStatus,
    pub created_stream_id: StreamId,
    pub created_seq: u64,
    pub upload_attempts: u32,
    pub failure: Option<Json>,
    pub created_at: Ts,
    pub stored_at: Option<Ts>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SecretRef {
    pub id: SecretRefId,
    /// `None` = installation level (Q-15).
    pub organization_id: Option<OrganizationId>,
    /// Required when `purpose` is `git_token`, empty for `model_api_key`.
    pub project_id: Option<ProjectId>,
    pub purpose: SecretPurpose,
    pub provider: String,
    pub name: String,
    pub ciphertext: Redacted<Vec<u8>>,
    pub wrapped_dek: Redacted<Vec<u8>>,
    pub key_id: String,
    pub created_by: UserId,
    pub created_at: Ts,
    pub rotated_at: Option<Ts>,
    pub last_used_at: Option<Ts>,
    pub disabled_at: Option<Ts>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SecretFetch {
    pub agent_execution_id: AgentExecutionId,
    pub fence: u64,
    pub secret_ref_id: SecretRefId,
    pub node_id: NodeId,
    pub fetched_at: Ts,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AuditRecord {
    pub id: AuditRecordId,
    /// Gapless, assigned under the audit advisory lock (ADR-0010).
    pub chain_seq: u64,
    /// `None` = installation level.
    pub organization_id: Option<OrganizationId>,
    pub occurred_at: Ts,
    pub actor_type: ActorType,
    /// User id or node id; `None` for `system`.
    pub actor_id: Option<Uuid>,
    /// Dotted action name (list in 08).
    pub action: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub outcome: AuditOutcome,
    pub correlation_id: Option<Uuid>,
    /// Redacted.
    pub details: Json,
    pub client_ip: Option<String>,
    /// 32 zero bytes for the first record.
    pub prev_hash: Vec<u8>,
    /// HMAC-SHA-256 (08 section 12).
    pub hash: Vec<u8>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacted_hides_the_value() {
        let u = AppUser {
            id: UserId::from_uuid(Uuid::nil()),
            email: "a@example.test".into(),
            display_name: "A".into(),
            password_hash: Redacted("$argv$SECRETHASH".into()),
            status: UserStatus::Active,
            is_installation_admin: false,
            created_at: Ts::UNIX_EPOCH,
            last_login_at: None,
        };
        let shown = format!("{u:?}");
        assert!(!shown.contains("SECRETHASH"), "{shown}");
        assert!(shown.contains("<redacted>"));
        let k = SecretRef {
            id: SecretRefId::from_uuid(Uuid::nil()),
            organization_id: None,
            project_id: None,
            purpose: SecretPurpose::ModelApiKey,
            provider: "anthropic".into(),
            name: "default".into(),
            ciphertext: Redacted(b"CIPHERTEXTBYTES".to_vec()),
            wrapped_dek: Redacted(vec![7, 7, 7]),
            key_id: "k1".into(),
            created_by: UserId::from_uuid(Uuid::nil()),
            created_at: Ts::UNIX_EPOCH,
            rotated_at: None,
            last_used_at: None,
            disabled_at: None,
        };
        let shown = format!("{k:?}");
        assert!(!shown.contains("67") && !shown.contains("[7"), "{shown}");
        assert!(shown.matches("<redacted>").count() == 2);
    }

    #[test]
    fn worker_instance_may_lack_start_facts() {
        // D17: a row created by `WORKER_EXITED` or a daemon-stream event has no start facts yet.
        let w = WorkerInstance {
            id: WorkerId::from_uuid(Uuid::nil()),
            organization_id: OrganizationId::from_uuid(Uuid::nil()),
            agent_execution_id: AgentExecutionId::from_uuid(Uuid::nil()),
            attempt: 1,
            fence: 1,
            node_id: NodeId::from_uuid(Uuid::nil()),
            daemon_boot_id: None,
            isolation_profile: None,
            pid: None,
            started_at: None,
            exited_at: None,
            exit_code: None,
            exit_signal: None,
            resource_usage: None,
            final_worker_seq: None,
        };
        assert!(w.daemon_boot_id.is_none() && w.isolation_profile.is_none());
        assert!(w.started_at.is_none());
    }

    #[test]
    fn check_values_match_the_07_lists() {
        fn names<T: Copy>(all: &[T], f: fn(&T) -> &'static str) -> Vec<&'static str> {
            all.iter().map(f).collect()
        }
        assert_eq!(
            names(UserStatus::ALL, UserStatus::as_str),
            ["active", "disabled"]
        );
        assert_eq!(
            names(MemberRole::ALL, MemberRole::as_str),
            ["admin", "maintainer", "operator", "viewer"]
        );
        assert_eq!(
            names(NodeStatus::ALL, NodeStatus::as_str),
            ["pending", "online", "unreachable", "disabled"]
        );
        assert_eq!(
            names(AdapterImpl::ALL, AdapterImpl::as_str),
            ["claude_code", "acp"]
        );
        assert_eq!(
            names(TimerKind::ALL, TimerKind::as_str),
            [
                "retry_backoff",
                "approval_expiry",
                "cancel_grace",
                "execution_timeout",
                "evidence_wait"
            ]
        );
        assert_eq!(
            names(ApprovalState::ALL, ApprovalState::as_str),
            ["pending", "granted", "rejected", "expired", "cancelled"]
        );
        assert_eq!(
            names(CommandStatus::ALL, CommandStatus::as_str),
            ["pending", "sent", "delivered", "expired"]
        );
        assert_eq!(
            names(EventDisposition::ALL, EventDisposition::as_str),
            ["accepted", "fenced", "quarantined"]
        );
        assert_eq!(
            names(EvidenceStatus::ALL, EvidenceStatus::as_str),
            ["pending", "stored", "failed"]
        );
        assert_eq!(
            names(SecretPurpose::ALL, SecretPurpose::as_str),
            ["model_api_key", "git_token"]
        );
        assert_eq!(
            names(ActorType::ALL, ActorType::as_str),
            ["user", "system", "node"]
        );
        assert_eq!(
            names(AuditOutcome::ALL, AuditOutcome::as_str),
            ["success", "denied", "error"]
        );
        assert!("Admin".parse::<MemberRole>().is_err());
        assert!("quarantined ".parse::<EventDisposition>().is_err());
    }
}
