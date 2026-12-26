//! Request and response bodies of the full-body routes of contract 2.16 (C5): the AT-01 routes
//! (1, 4 to 10), the AT-16 routes (49, 51, 53, 59 to 61) and, since WB-003, the user, password,
//! member and audit routes (`docs/specs/WB-003-tasks.md` 2.15), and since entry 9 of the change
//! procedure the agent definition, workflow definition and agent framework routes
//! (`docs/specs/WB-011-tasks.md` 2.1). Every other route declares a generic object body.
//!
//! Rules:
//! - JSON field names are camelCase.
//! - Ids, state enums and value types are the `wb-domain` types of contract 2.3 and 2.4. Their
//!   schemas are built from `X::ALL`, so the document never retypes a state name.
//! - Timestamps are RFC 3339 `date-time` strings. `wb-server` has no `time` dependency at M0, so a
//!   handler formats the stored `OffsetDateTime` itself (M1).
//! - Request types reject unknown fields. Secrets never appear in a response type.
//! - D16: `WorkflowRunDto.idempotencyKey` is a required string. The request takes the key from the
//!   `Idempotency-Key` header, never from the body.
//! - D8: `EventDto` is built from the stored row, never from pbjson JSON.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use utoipa::openapi::schema::{Object, ObjectBuilder, SchemaFormat, SchemaType, Type};
use wb_domain::adapter::HealthStatus;
use wb_domain::entity::{
    ActorType, AuditOutcome, EventDisposition, EvidenceStatus, MemberRole, NodeStatus, UserStatus,
};
use wb_domain::event::{EventType, SourceType};
use wb_domain::ids::*;
use wb_domain::policy::{RepoAgentConfig, ShellMode};
use wb_domain::state::{AgentExecutionState, RunSubState, WorkflowRunState, WorkflowTaskState};
use wb_domain::values::{AgentFrameworkId, CredentialMode, NodeKind};

// ---- schema helpers for wb-domain types (they have no `ToSchema`) ----

fn string_enum<'a>(values: impl IntoIterator<Item = &'a str>) -> Object {
    ObjectBuilder::new()
        .schema_type(Type::String)
        .enum_values(Some(values))
        .build()
}

macro_rules! enum_schema {
    ($f:ident, $t:ty) => {
        fn $f() -> Object {
            string_enum(<$t>::ALL.iter().map(|v| v.as_str()))
        }
    };
}

enum_schema!(run_state_schema, WorkflowRunState);
enum_schema!(run_sub_state_schema, RunSubState);
enum_schema!(task_state_schema, WorkflowTaskState);
enum_schema!(execution_state_schema, AgentExecutionState);
enum_schema!(credential_mode_schema, CredentialMode);
enum_schema!(source_type_schema, SourceType);
enum_schema!(evidence_status_schema, EvidenceStatus);
enum_schema!(user_status_schema, UserStatus);
enum_schema!(member_role_schema, MemberRole);
enum_schema!(actor_type_schema, ActorType);
enum_schema!(audit_outcome_schema, AuditOutcome);
enum_schema!(node_kind_schema, NodeKind);
enum_schema!(node_status_schema, NodeStatus);
enum_schema!(repo_agent_config_schema, RepoAgentConfig);
enum_schema!(shell_mode_schema, ShellMode);

/// The words of `HealthStatus`, and `unknown` for a framework that no visible node reports.
fn framework_health_schema() -> Object {
    string_enum(
        HealthStatus::ALL
            .iter()
            .map(|h| h.as_str())
            .chain(["unknown"]),
    )
}

/// Lowercase hyphenated UUID text. `utoipa`'s `uuid` feature is off, so the format is named by hand.
fn uuid_schema() -> Object {
    ObjectBuilder::new()
        .schema_type(Type::String)
        .format(Some(SchemaFormat::Custom("uuid".to_owned())))
        .build()
}

/// `string` or `null`, for a field that is always present (WB-008 2.8 writes `uuid|null`).
fn nullable_uuid_schema() -> Object {
    ObjectBuilder::new()
        .schema_type(SchemaType::Array(vec![Type::String, Type::Null]))
        .format(Some(SchemaFormat::Custom("uuid".to_owned())))
        .build()
}

/// The 06 section 4 names. `NODE_HEARTBEAT` is never stored (D-03), so it is never returned.
fn event_type_schema() -> Object {
    string_enum(
        EventType::ALL
            .iter()
            .filter(|t| **t != EventType::NodeHeartbeat)
            .map(|t| t.as_str()),
    )
}

/// D8: `quarantined` rows are never returned (07 section 3.6).
fn disposition_schema() -> Object {
    string_enum(
        EventDisposition::ALL
            .iter()
            .filter(|d| **d != EventDisposition::Quarantined)
            .map(|d| d.as_str()),
    )
}

/// Same expression as the `CHECK` of migration 0001 and `AgentFrameworkId::parse` (OQ-12).
fn framework_id_schema() -> Object {
    ObjectBuilder::new()
        .schema_type(Type::String)
        .pattern(Some("^[a-z][a-z0-9-]{0,62}$"))
        .build()
}

// ---- errors (02 section 6.1) ----

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ErrorResponse {
    pub error: ErrorBody,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ErrorBody {
    /// Stable code from the error catalogue (09 section 1).
    pub code: String,
    /// Human readable. Never carries a secret or the rejected input.
    pub message: String,
    /// The request field that caused the error, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub field: Option<String>,
}

// ---- session (route 1) ----

// Hand-written `Debug` (D27): the password never reaches a log or an error path.
#[derive(Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoginRequest {
    #[schema(format = Email)]
    pub email: String,
    #[schema(format = Password)]
    pub password: String,
}

impl std::fmt::Debug for LoginRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginRequest")
            .field("email", &self.email)
            .field("password", &"[REDACTED]")
            .finish()
    }
}

/// The signed-in user. The session itself travels in the `wb_session` cookie.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserDto {
    #[schema(schema_with = uuid_schema)]
    pub id: UserId,
    #[schema(format = Email)]
    pub email: String,
    pub display_name: String,
    pub is_installation_admin: bool,
    #[schema(schema_with = user_status_schema)]
    pub status: UserStatus,
}

// ---- passwords and users (routes 3a, 11 to 14) ----

// Hand-written `Debug` on the three password-bearing requests (D27): no password in a log.
#[derive(Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangePasswordRequest {
    #[schema(format = Password)]
    pub current_password: String,
    #[schema(format = Password)]
    pub new_password: String,
}

impl std::fmt::Debug for ChangePasswordRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChangePasswordRequest")
            .field("current_password", &"[REDACTED]")
            .field("new_password", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateUserRequest {
    #[schema(format = Email)]
    pub email: String,
    #[schema(min_length = 1, max_length = 200)]
    pub display_name: String,
    #[schema(format = Password)]
    pub password: String,
}

impl std::fmt::Debug for CreateUserRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateUserRequest")
            .field("email", &self.email)
            .field("display_name", &self.display_name)
            .field("password", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResetPasswordRequest {
    #[schema(format = Password)]
    pub password: String,
}

impl std::fmt::Debug for ResetPasswordRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResetPasswordRequest")
            .field("password", &"[REDACTED]")
            .finish()
    }
}

// ---- members (routes 15 to 23) ----

/// A membership row exactly at one scope: `workspaceId` and `projectId` are set only for the
/// scope they name.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MembershipDto {
    #[schema(schema_with = uuid_schema)]
    pub user_id: UserId,
    #[schema(format = Email)]
    pub email: String,
    pub display_name: String,
    #[schema(schema_with = member_role_schema)]
    pub role: MemberRole,
    #[schema(schema_with = uuid_schema)]
    pub organization_id: OrganizationId,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub project_id: Option<ProjectId>,
    #[schema(format = DateTime)]
    pub created_at: String,
}

/// The Rust field is a `String`, checked by `validate::role`, so a wrong value answers 400 with
/// `field` `role`; the schema lists the four values.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PutMemberRequest {
    #[schema(schema_with = member_role_schema)]
    pub role: String,
}

// ---- audit records (route 62) ----

/// A stored audit record. The hashes are not exposed at M1.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AuditRecordDto {
    #[schema(schema_with = uuid_schema)]
    pub id: AuditRecordId,
    pub chain_seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub organization_id: Option<OrganizationId>,
    #[schema(format = DateTime)]
    pub occurred_at: String,
    #[schema(schema_with = actor_type_schema)]
    pub actor_type: ActorType,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub actor_id: Option<uuid::Uuid>,
    pub action: String,
    pub target_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub target_id: Option<String>,
    #[schema(schema_with = audit_outcome_schema)]
    pub outcome: AuditOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub correlation_id: Option<uuid::Uuid>,
    /// Redacted before it is stored (08 section 12).
    #[schema(value_type = Object)]
    pub details: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub client_ip: Option<String>,
}

// ---- tenancy (routes 4 to 10) ----

#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrganizationDto {
    #[schema(schema_with = uuid_schema)]
    pub id: OrganizationId,
    pub slug: String,
    pub name: String,
    #[schema(format = DateTime)]
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(format = DateTime)]
    pub archived_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceDto {
    #[schema(schema_with = uuid_schema)]
    pub id: WorkspaceId,
    #[schema(schema_with = uuid_schema)]
    pub organization_id: OrganizationId,
    pub slug: String,
    pub name: String,
    #[schema(format = DateTime)]
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(format = DateTime)]
    pub archived_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDto {
    #[schema(schema_with = uuid_schema)]
    pub id: ProjectId,
    #[schema(schema_with = uuid_schema)]
    pub organization_id: OrganizationId,
    #[schema(schema_with = uuid_schema)]
    pub workspace_id: WorkspaceId,
    pub slug: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub description: Option<String>,
    /// `https://` only (08 section 9a). The git credential is never returned.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub repo_url: Option<String>,
    #[schema(schema_with = uuid_schema)]
    pub created_by: UserId,
    #[schema(format = DateTime)]
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(format = DateTime)]
    pub archived_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateOrganizationRequest {
    pub slug: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateWorkspaceRequest {
    pub slug: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateProjectRequest {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    #[schema(pattern = "^https://")]
    pub repo_url: Option<String>,
}

// ---- runs (routes 49 and 51) ----

/// A run. Route 49 answers 202 with it and no `tasks`; route 51 adds `tasks`, each with its
/// executions. `correlationId` equals `id` (06 section 2).
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRunDto {
    #[schema(schema_with = uuid_schema)]
    pub id: WorkflowRunId,
    #[schema(schema_with = uuid_schema)]
    pub correlation_id: WorkflowRunId,
    #[schema(schema_with = uuid_schema)]
    pub organization_id: OrganizationId,
    #[schema(schema_with = uuid_schema)]
    pub workspace_id: WorkspaceId,
    #[schema(schema_with = uuid_schema)]
    pub project_id: ProjectId,
    #[schema(schema_with = uuid_schema)]
    pub workflow_definition_id: WorkflowDefinitionId,
    /// `native` in P0 (ADR-0004).
    pub backend: String,
    #[schema(schema_with = run_state_schema)]
    pub state: WorkflowRunState,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = run_sub_state_schema)]
    pub sub_state: Option<RunSubState>,
    #[schema(value_type = Object)]
    pub inputs: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(value_type = Option<Object>)]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(value_type = Option<Object>)]
    pub failure: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(format = DateTime)]
    pub cancel_requested_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub cancel_requested_by: Option<UserId>,
    #[schema(schema_with = uuid_schema)]
    pub submitted_by: UserId,
    /// D16: required. The request carries it in the `Idempotency-Key` header.
    pub idempotency_key: String,
    #[schema(format = DateTime)]
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(format = DateTime)]
    pub started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(format = DateTime)]
    pub ended_at: Option<String>,
    /// Present on route 51 only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub tasks: Option<Vec<WorkflowTaskDto>>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowTaskDto {
    #[schema(schema_with = uuid_schema)]
    pub id: WorkflowTaskId,
    pub task_key: String,
    #[schema(schema_with = task_state_schema)]
    pub state: WorkflowTaskState,
    /// `task_key`s of the tasks this one waits for.
    pub depends_on: Vec<String>,
    #[schema(schema_with = uuid_schema)]
    pub agent_definition_id: AgentDefinitionId,
    pub idempotent: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub current_execution_id: Option<AgentExecutionId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(value_type = Option<Object>)]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(value_type = Option<Object>)]
    pub failure: Option<Value>,
    #[schema(format = DateTime)]
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(format = DateTime)]
    pub started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(format = DateTime)]
    pub ended_at: Option<String>,
    pub executions: Vec<AgentExecutionDto>,
}

/// An execution row without its prompt `input`, its policy snapshot and its lease bookkeeping.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentExecutionDto {
    #[schema(schema_with = uuid_schema)]
    pub id: AgentExecutionId,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub parent_execution_id: Option<AgentExecutionId>,
    #[schema(schema_with = framework_id_schema)]
    pub framework_id: AgentFrameworkId,
    #[schema(schema_with = execution_state_schema)]
    pub state: AgentExecutionState,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = credential_mode_schema)]
    pub credential_mode: Option<CredentialMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub node_id: Option<NodeId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub worker_id: Option<WorkerId>,
    pub fence: u64,
    pub attempt: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(value_type = Option<Object>)]
    pub output: Option<Value>,
    /// `code`, `class`, `message`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(value_type = Option<Object>)]
    pub error: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(value_type = Option<Object>)]
    pub usage: Option<Value>,
    #[schema(format = DateTime)]
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(format = DateTime)]
    pub started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(format = DateTime)]
    pub ended_at: Option<String>,
    /// Each argv of `shell.allow` that the projection for the worker left out because a word of it
    /// has a space (`docs/p0/08` section 3). Computed from the stored snapshot; absent when none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub left_out_shell_commands: Option<Vec<Vec<String>>>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[expect(
    dead_code,
    reason = "route submitWorkflowRun, M4 (no handler reads it yet)"
)]
pub struct SubmitRunRequest {
    #[schema(schema_with = uuid_schema)]
    pub workflow_definition_id: WorkflowDefinitionId,
    #[schema(value_type = Object)]
    pub inputs: Value,
}

// ---- events (route 53; D8) ----

/// `{type, id}` of 06 section 2.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct EventSourceDto {
    #[serde(rename = "type")]
    #[schema(rename = "type", schema_with = source_type_schema)]
    pub kind: SourceType,
    pub id: String,
}

/// A stored event, built from the `platform_event` row. `eventType` uses the 06 section 4 names;
/// `sequence`, `fence` and `schemaVersion` are JSON integers; `payload` is the stored D8 form.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EventDto {
    #[schema(schema_with = uuid_schema)]
    pub event_id: EventId,
    #[schema(schema_with = event_type_schema)]
    pub event_type: EventType,
    pub schema_version: u32,
    #[schema(schema_with = uuid_schema)]
    pub organization_id: OrganizationId,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub project_id: Option<ProjectId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub workflow_run_id: Option<WorkflowRunId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub task_id: Option<WorkflowTaskId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub execution_id: Option<AgentExecutionId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub node_id: Option<NodeId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub worker_id: Option<WorkerId>,
    #[schema(schema_with = uuid_schema)]
    pub stream_id: StreamId,
    pub sequence: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub fence: Option<u64>,
    #[schema(format = DateTime)]
    pub occurred_at: String,
    #[schema(format = DateTime)]
    pub recorded_at: String,
    pub source: EventSourceDto,
    /// Equals `workflowRunId` on run streams (06 section 2).
    #[schema(schema_with = uuid_schema)]
    pub correlation_id: String,
    /// A command id or an event id.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(schema_with = uuid_schema)]
    pub causation_id: Option<String>,
    /// An object with no declared schema: the stored D8 form of the payload message.
    #[schema(value_type = Object)]
    pub payload: Value,
    #[schema(schema_with = disposition_schema)]
    pub disposition: EventDisposition,
}

// ---- evidence (routes 59 to 61) ----

/// An evidence artifact. Content is served by route 61, never inline.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceDto {
    #[schema(schema_with = uuid_schema)]
    pub id: EvidenceArtifactId,
    #[schema(schema_with = uuid_schema)]
    pub organization_id: OrganizationId,
    #[schema(schema_with = uuid_schema)]
    pub workspace_id: WorkspaceId,
    #[schema(schema_with = uuid_schema)]
    pub project_id: ProjectId,
    #[schema(schema_with = uuid_schema)]
    pub run_id: WorkflowRunId,
    #[schema(schema_with = uuid_schema)]
    pub task_id: WorkflowTaskId,
    #[schema(schema_with = uuid_schema)]
    pub execution_id: AgentExecutionId,
    #[schema(schema_with = uuid_schema)]
    pub worker_instance_id: WorkerId,
    pub logical_path: String,
    pub media_type: String,
    pub size_bytes: u64,
    /// Lowercase hex SHA-256 of the stored content; absent until stored.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub sha256: Option<String>,
    /// Lowercase hex SHA-256 declared in `EVIDENCE_CREATED`.
    pub declared_sha256: String,
    #[schema(schema_with = evidence_status_schema)]
    pub status: EvidenceStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(value_type = Option<Object>)]
    pub failure: Option<Value>,
    #[schema(format = DateTime)]
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(format = DateTime)]
    pub stored_at: Option<String>,
}

// ---- nodes (routes 24 to 29; docs/specs/WB-008-tasks.md 2.8) ----

/// Body of `createNodeEnrollment`. `kind` is a `String`, checked by the handler, so a wrong value
/// answers 400 with `field` `kind`; the schema lists the two values.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateNodeEnrollmentRequest {
    #[schema(schema_with = node_kind_schema)]
    pub kind: String,
    #[schema(schema_with = uuid_schema)]
    pub organization_id: OrganizationId,
    #[serde(default)]
    #[schema(schema_with = uuid_schema)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    #[schema(schema_with = uuid_schema)]
    pub reenroll_node_id: Option<NodeId>,
}

/// The one answer that carries an enrollment token: shown once, never stored in clear, never logged
/// (the hand-written `Debug` hides it). `Cache-Control: no-store`.
#[derive(Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NodeEnrollmentDto {
    /// `wbenroll1.<P>.<S>` (WB-008 2.4). A credential for one hour.
    #[schema(format = Password)]
    pub token: String,
    #[schema(schema_with = node_kind_schema)]
    pub kind: NodeKind,
    #[schema(schema_with = uuid_schema)]
    pub organization_id: OrganizationId,
    #[schema(schema_with = nullable_uuid_schema, required = true)]
    pub workspace_id: Option<WorkspaceId>,
    #[schema(schema_with = nullable_uuid_schema, required = true)]
    pub reenroll_node_id: Option<NodeId>,
    #[schema(format = DateTime)]
    pub expires_at: String,
}

impl std::fmt::Debug for NodeEnrollmentDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeEnrollmentDto")
            .field("token", &"[REDACTED]")
            .field("kind", &self.kind)
            .field("organization_id", &self.organization_id)
            .field("workspace_id", &self.workspace_id)
            .field("reenroll_node_id", &self.reenroll_node_id)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// A node as the API shows it. Every nullable field is present, with `null` when unknown.
// No certificate, serial, token, key or capability value is in this type: `pubkeySha256` is a
// public hash. A test keeps those words out of the schema text (the doc comments are the
// OpenAPI descriptions).
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NodeDto {
    #[schema(schema_with = uuid_schema)]
    pub id: NodeId,
    #[schema(schema_with = uuid_schema)]
    pub organization_id: OrganizationId,
    #[schema(schema_with = nullable_uuid_schema, required = true)]
    pub workspace_id: Option<WorkspaceId>,
    pub name: String,
    #[schema(schema_with = node_kind_schema)]
    pub kind: NodeKind,
    #[schema(schema_with = nullable_uuid_schema, required = true)]
    pub owner_user_id: Option<UserId>,
    #[schema(schema_with = node_status_schema)]
    pub status: NodeStatus,
    /// Lower-case hex SHA-256 of the DER public key; `wb-daemon status` prints the same value.
    #[schema(pattern = "^[0-9a-f]{64}$", required = true)]
    pub pubkey_sha256: Option<String>,
    #[schema(required = true)]
    pub daemon_version: Option<String>,
    #[schema(required = true)]
    pub os: Option<String>,
    #[schema(required = true)]
    pub arch: Option<String>,
    pub capacity_total: u32,
    pub capacity_used: u32,
    #[schema(format = DateTime, required = true)]
    pub last_heartbeat_at: Option<String>,
    #[schema(format = DateTime, required = true)]
    pub enrolled_at: Option<String>,
    /// `status` is `disabled` and the system, not a person, disabled it (`disabled_by` is empty).
    /// "Enable" answers 409 `conflict.reenroll_required` until the node is enrolled again.
    pub disabled_automatically: bool,
}

/// Body of `activateNode`: the key hash the administrator compared with `wb-daemon status`.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivateNodeRequest {
    #[schema(pattern = "^[0-9a-f]{64}$")]
    pub pubkey_sha256: String,
}

/// Body of `setNodeRootfulRuntime`: `true` accepts the rootful container runtime of the node
/// (08 section 6.4), `false` removes the acceptance. A request for the state the node is in
/// changes nothing and answers 204 as well.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetNodeRootfulRuntimeRequest {
    pub accepted: bool,
}

// ---- agents and workflows (routes 31 to 34, 47, 48; docs/specs/WB-011-tasks.md 2.1) ----

/// A struct whose every field is optional and left out when empty, for the policy and the retry
/// fields (every key optional, unknown keys refused).
macro_rules! optional_struct {
    ($(#[$meta:meta])* $name:ident { $($(#[$fmeta:meta])* $field:ident: $ty:ty),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        pub struct $name {
            $(
                $(#[$fmeta])*
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[schema(nullable = false)]
                pub $field: Option<$ty>,
            )+
        }
    };
}

optional_struct!(
    /// `default_policy` of a tier or an agent (`docs/p0/08` section 3): the nested names of the
    /// snapshot, every key optional. In an agent definition `tools.allow` is refused.
    DefaultPolicy {
        filesystem: PolicyFilesystem,
        network: PolicyNetwork,
        shell: PolicyShell,
        tools: PolicyTools,
        subagents: PolicySubagents,
        limits: PolicyLimits,
    }
);

optional_struct!(
    PolicyFilesystem {
        read_only: Vec<String>,
        deny: Vec<String>,
        #[schema(schema_with = repo_agent_config_schema)]
        repo_agent_config: RepoAgentConfig,
    }
);

/// An exact host name or `*.` plus a domain, with the allowed ports.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyNetworkHost {
    pub host: String,
    pub ports: Vec<u16>,
}

optional_struct!(
    PolicyNetwork {
        allow: Vec<PolicyNetworkHost>,
        allow_ip_literals: bool,
        allow_private_ranges: bool,
        allow_plain_http: bool,
    }
);

optional_struct!(
    PolicyShell {
        #[schema(schema_with = shell_mode_schema)]
        mode: ShellMode,
        /// Exact argv lists.
        allow: Vec<Vec<String>>,
        approval_timeout_seconds: u64,
    }
);

optional_struct!(
    PolicyTools {
        allow: Vec<String>,
        deny: Vec<String>,
        mcp_servers: Vec<String>,
    }
);

optional_struct!(PolicySubagents {
    allowed: bool,
    max_depth: u32,
});

optional_struct!(
    /// The ten numeric limits of `docs/p0/08` section 3.
    PolicyLimits {
        wall_clock_seconds: u64,
        tool_call_timeout_seconds: u64,
        memory_mb: u64,
        max_processes: u64,
        cpu_cores: u64,
        max_file_bytes: u64,
        max_event_bytes: u64,
        max_events: u64,
        max_artifact_bytes: u64,
        max_policy_denials: u64,
    }
);

/// Body of `createAgentDefinition`. `frameworkId` is a `String`, checked by the handler, so an
/// unknown or disabled framework answers 422 and not 400; the schema names the pattern.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[expect(
    dead_code,
    reason = "route createAgentDefinition, WB-011 11A-T1 (no handler reads it yet)"
)]
pub struct CreateAgentDefinitionRequest {
    pub name: String,
    #[schema(schema_with = framework_id_schema)]
    pub framework_id: String,
    pub prompt_template: String,
    /// Platform tool names. The one source of the tools of the agent.
    pub tools: Vec<String>,
    /// A JSON Schema for the result of the agent.
    #[serde(default)]
    #[schema(nullable = false)]
    #[schema(value_type = Option<Object>)]
    pub output_schema: Option<Value>,
    #[serde(default)]
    #[schema(nullable = false)]
    pub default_policy: Option<DefaultPolicy>,
    #[serde(default)]
    #[schema(nullable = false)]
    pub model: Option<String>,
}

/// A stored version of an agent. Immutable: a change is a new version.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentDefinitionDto {
    #[schema(schema_with = uuid_schema)]
    pub id: AgentDefinitionId,
    #[schema(schema_with = uuid_schema)]
    pub organization_id: OrganizationId,
    #[schema(schema_with = nullable_uuid_schema, required = true)]
    pub workspace_id: Option<WorkspaceId>,
    #[schema(schema_with = nullable_uuid_schema, required = true)]
    pub project_id: Option<ProjectId>,
    pub name: String,
    pub version: u32,
    #[schema(schema_with = framework_id_schema)]
    pub framework_id: AgentFrameworkId,
    pub prompt_template: String,
    pub tools: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    #[schema(value_type = Option<Object>)]
    pub output_schema: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub default_policy: Option<DefaultPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub model: Option<String>,
    #[schema(schema_with = uuid_schema)]
    pub created_by: UserId,
    #[schema(format = DateTime)]
    pub created_at: String,
}

/// The `spec` of a workflow definition (`docs/p0/05` section 6.1, in camelCase).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowSpec {
    #[schema(min_items = 1)]
    pub tasks: Vec<WorkflowTaskSpec>,
}

/// A task of the spec. The defaults named here are those of `docs/p0/05` section 6.1; the value
/// that applies is copied into the task at step R5, so a run never changes with its definition.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowTaskSpec {
    pub task_key: String,
    #[schema(schema_with = uuid_schema)]
    pub agent_definition_id: AgentDefinitionId,
    /// `taskKey`s of the tasks this one waits for. Default: none.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Default `false`.
    #[serde(default)]
    pub idempotent: bool,
    /// Logical paths that must exist as evidence. Default: none.
    #[serde(default)]
    pub required_evidence: Vec<String>,
    /// Timeout of one attempt, with the wait for an approval. Default 3600000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub retry: Option<RetrySpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub cancel: Option<CancelSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub approval: Option<ApprovalSpec>,
}

optional_struct!(
    /// Retry fields per class (`docs/p0/05` section 6.1).
    RetrySpec {
        infrastructure: RetryClassSpec,
        framework: RetryClassSpec,
        agent_reasoning: RetryClassSpec,
        testing: RetryClassSpec,
        /// Error codes (`docs/p0/09`) that are retried. Default: none.
        retryable_errors: Vec<String>,
        /// Error codes that are never retried; wins over `retryableErrors`. Default: none.
        non_retryable_errors: Vec<String>,
    }
);

optional_struct!(
    /// Defaults: `maxRetries` 2 (infrastructure), 1 for an idempotent task and 0 otherwise
    /// (framework), 0 (agentReasoning, testing); backoff `{5000, 2.0, 60000}`.
    RetryClassSpec {
        max_retries: u64,
        backoff: BackoffSpec,
    }
);

optional_struct!(BackoffSpec {
    initial_ms: u64,
    multiplier: f64,
    max_ms: u64,
});

optional_struct!(
    /// Default `graceMs` 30000.
    CancelSpec { grace_ms: u64 }
);

optional_struct!(
    /// Default `timeoutMs` 900000; it must be below the `timeoutMs` of the task.
    ApprovalSpec { timeout_ms: u64 }
);

/// Body of `createWorkflowDefinition`.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[expect(
    dead_code,
    reason = "route createWorkflowDefinition, WB-011 11A-T3 (no handler reads it yet)"
)]
pub struct CreateWorkflowDefinitionRequest {
    pub name: String,
    pub spec: WorkflowSpec,
}

/// A stored version of a workflow. Immutable: a change is a new version.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowDefinitionDto {
    #[schema(schema_with = uuid_schema)]
    pub id: WorkflowDefinitionId,
    #[schema(schema_with = uuid_schema)]
    pub organization_id: OrganizationId,
    #[schema(schema_with = uuid_schema)]
    pub workspace_id: WorkspaceId,
    #[schema(schema_with = uuid_schema)]
    pub project_id: ProjectId,
    pub name: String,
    pub version: u32,
    pub spec: WorkflowSpec,
    #[schema(schema_with = uuid_schema)]
    pub created_by: UserId,
    #[schema(format = DateTime)]
    pub created_at: String,
}

/// A framework of the installation and how its adapter does on the nodes the caller can see.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentFrameworkDto {
    #[schema(schema_with = framework_id_schema)]
    pub id: AgentFrameworkId,
    pub display_name: String,
    pub enabled: bool,
    /// The best value of the capability `adapter/<id>` over the online nodes the caller can see.
    #[schema(schema_with = framework_health_schema)]
    pub health: String,
}

// ---- pages (02 section 6.1: `?cursor=&limit=`, response `nextCursor`) ----

macro_rules! page {
    ($(#[$meta:meta])* $name:ident, $item:ty) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Serialize, ToSchema)]
        #[serde(rename_all = "camelCase")]
        pub struct $name {
            pub items: Vec<$item>,
            /// Absent on the last page.
            #[serde(skip_serializing_if = "Option::is_none")]
            #[schema(nullable = false)]
            pub next_cursor: Option<String>,
        }
    };
}

page!(UserPage, UserDto);
page!(MembershipPage, MembershipDto);
page!(
    /// Newest first (`chainSeq` descending).
    AuditRecordPage,
    AuditRecordDto
);
page!(OrganizationPage, OrganizationDto);
page!(WorkspacePage, WorkspaceDto);
page!(ProjectPage, ProjectDto);
page!(
    /// The cursor is per stream (02 section 6.3), opaque to the client.
    EventPage,
    EventDto
);
page!(EvidencePage, EvidenceDto);
page!(
    /// Id ascending, keyset (the cursor is the id of the last item); only nodes the caller can see.
    NodePage,
    NodeDto
);
page!(AgentDefinitionPage, AgentDefinitionDto);
page!(WorkflowDefinitionPage, WorkflowDefinitionDto);
page!(AgentFrameworkPage, AgentFrameworkDto);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_request_debug_does_not_print_the_password() {
        let req: LoginRequest =
            serde_json::from_str(r#"{"email":"a@b.example","password":"hunter2-secret"}"#).unwrap();
        for text in [format!("{req:?}"), format!("{req:#?}")] {
            assert!(!text.contains("hunter2-secret"), "{text}");
            assert!(text.contains("[REDACTED]"), "{text}");
            assert!(text.contains("a@b.example"), "{text}");
        }
    }

    #[test]
    fn password_bearing_requests_redact_every_password_in_debug() {
        let change: ChangePasswordRequest = serde_json::from_str(
            r#"{"currentPassword":"old-secret-1","newPassword":"new-secret-2"}"#,
        )
        .unwrap();
        let create: CreateUserRequest = serde_json::from_str(
            r#"{"email":"a@b.example","displayName":"A","password":"create-secret-3"}"#,
        )
        .unwrap();
        let reset: ResetPasswordRequest =
            serde_json::from_str(r#"{"password":"reset-secret-4"}"#).unwrap();
        let texts = [
            format!("{change:?}{change:#?}"),
            format!("{create:?}{create:#?}"),
            format!("{reset:?}{reset:#?}"),
        ];
        for text in &texts {
            assert!(text.contains("[REDACTED]"), "{text}");
            for secret in [
                "old-secret-1",
                "new-secret-2",
                "create-secret-3",
                "reset-secret-4",
            ] {
                assert!(!text.contains(secret), "{text}");
            }
        }
        assert!(texts[1].contains("a@b.example"));
    }

    #[test]
    fn new_requests_reject_unknown_fields() {
        assert!(
            serde_json::from_str::<ChangePasswordRequest>(
                r#"{"currentPassword":"a","newPassword":"b","x":1}"#
            )
            .is_err()
        );
        assert!(serde_json::from_str::<ResetPasswordRequest>(r#"{"password":"a","x":1}"#).is_err());
        assert!(serde_json::from_str::<PutMemberRequest>(r#"{"role":"admin","x":1}"#).is_err());
        assert!(
            serde_json::from_str::<CreateUserRequest>(
                r#"{"email":"a@b.example","displayName":"A","password":"p","isInstallationAdmin":true}"#
            )
            .is_err()
        );
    }
    #[test]
    fn definition_requests_reject_unknown_fields_at_every_level() {
        let agent = |extra: &str| {
            format!(
                r#"{{"name":"a","frameworkId":"example-framework","promptTemplate":"p","tools":["fs.read"]{extra}}}"#
            )
        };
        assert!(serde_json::from_str::<CreateAgentDefinitionRequest>(&agent("")).is_ok());
        for extra in [
            r#","version":2"#,
            r#","createdBy":"x""#,
            r#","defaultPolicy":{"secrets":[]}"#,
            r#","defaultPolicy":{"network":{"allowAll":true}}"#,
            r#","defaultPolicy":{"limits":{"cpu":1}}"#,
            r#","defaultPolicy":{"shell":{"mode":"anything"}}"#,
        ] {
            assert!(
                serde_json::from_str::<CreateAgentDefinitionRequest>(&agent(extra)).is_err(),
                "{extra}"
            );
        }
        let ok = serde_json::from_str::<CreateAgentDefinitionRequest>(&agent(
            r#","defaultPolicy":{"shell":{"mode":"allowlist","allow":[["git","status"]]},"limits":{"memoryMb":512}},"outputSchema":{"type":"object"},"model":"m""#,
        ))
        .unwrap();
        assert!(ok.default_policy.unwrap().shell.is_some());
        // required fields
        assert!(serde_json::from_str::<CreateAgentDefinitionRequest>(r#"{"name":"a"}"#).is_err());

        let task = |extra: &str| {
            let id = AgentDefinitionId::from_uuid(uuid::Uuid::now_v7());
            format!(
                r#"{{"name":"w","spec":{{"tasks":[{{"taskKey":"t","agentDefinitionId":"{id}"{extra}}}]}}}}"#
            )
        };
        let req: CreateWorkflowDefinitionRequest = serde_json::from_str(&task("")).unwrap();
        let t = &req.spec.tasks[0];
        // the defaults of 05 section 6.1 for the three fields that have one without a value
        assert!(t.depends_on.is_empty() && !t.idempotent && t.required_evidence.is_empty());
        assert!(t.timeout_ms.is_none() && t.retry.is_none());
        assert!(
            serde_json::from_str::<CreateWorkflowDefinitionRequest>(&task(
                r#","retry":{"infrastructure":{"maxRetries":1,"backoff":{"initialMs":10,"multiplier":2.0,"maxMs":100}},"nonRetryableErrors":["x"]},"cancel":{"graceMs":1},"approval":{"timeoutMs":5}"#
            ))
            .is_ok()
        );
        for extra in [
            r#","retry":{"network":{}}"#,
            r#","retry":{"infrastructure":{"maxRetry":1}}"#,
            r#","cancel":{"grace":1}"#,
            r#","approval":{"timeout":1}"#,
            r#","unknown":1"#,
        ] {
            assert!(
                serde_json::from_str::<CreateWorkflowDefinitionRequest>(&task(extra)).is_err(),
                "{extra}"
            );
        }
    }

    #[test]
    fn a_policy_that_sets_nothing_serialises_to_an_empty_object() {
        let policy: DefaultPolicy = serde_json::from_str("{}").unwrap();
        assert_eq!(
            serde_json::to_value(&policy).unwrap(),
            serde_json::json!({})
        );
        let text = r#"{"filesystem":{"repoAgentConfig":"ignore"},"subagents":{"allowed":false}}"#;
        let policy: DefaultPolicy = serde_json::from_str(text).unwrap();
        assert_eq!(
            serde_json::to_string(&policy).unwrap(),
            text,
            "keys that were not set stay out"
        );
    }

    #[test]
    fn node_enrollment_debug_hides_the_token() {
        let dto = NodeEnrollmentDto {
            token: "wbenroll1.payload-zz9.secret-zz9".to_owned(),
            kind: NodeKind::Shared,
            organization_id: OrganizationId::from_uuid(uuid::Uuid::now_v7()),
            workspace_id: None,
            reenroll_node_id: None,
            expires_at: "2026-12-22T10:00:00Z".to_owned(),
        };
        for text in [format!("{dto:?}"), format!("{dto:#?}")] {
            assert!(
                !text.contains("zz9") && !text.contains("wbenroll1"),
                "{text}"
            );
            assert!(text.contains("[REDACTED]"), "{text}");
        }
        // The wire form still carries it: it is the one answer that shows the token.
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["token"], "wbenroll1.payload-zz9.secret-zz9");
        assert_eq!(json["workspaceId"], Value::Null, "present, with null");
        assert_eq!(json["reenrollNodeId"], Value::Null);
    }

    #[test]
    fn node_dto_serialises_every_field_with_null_for_the_unknown_ones() {
        let dto = NodeDto {
            id: NodeId::from_uuid(uuid::Uuid::now_v7()),
            organization_id: OrganizationId::from_uuid(uuid::Uuid::now_v7()),
            workspace_id: None,
            name: "build-1".to_owned(),
            kind: NodeKind::Shared,
            owner_user_id: None,
            status: NodeStatus::Pending,
            pubkey_sha256: None,
            daemon_version: None,
            os: None,
            arch: None,
            capacity_total: 0,
            capacity_used: 0,
            last_heartbeat_at: None,
            enrolled_at: None,
            disabled_automatically: false,
        };
        let json = serde_json::to_value(&dto).unwrap();
        let keys: std::collections::BTreeSet<_> =
            json.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys.len(), 16);
        for key in [
            "workspaceId",
            "ownerUserId",
            "pubkeySha256",
            "daemonVersion",
            "os",
            "arch",
            "lastHeartbeatAt",
            "enrolledAt",
        ] {
            assert_eq!(json[key], Value::Null, "{key}");
        }
        assert_eq!(json["status"], "pending");
        assert_eq!(json["disabledAutomatically"], false);
    }

    #[test]
    fn node_requests_reject_unknown_fields_and_a_bad_hash_shape_is_for_the_handler() {
        let org = OrganizationId::from_uuid(uuid::Uuid::now_v7());
        let ok = format!(r#"{{"kind":"personal","organizationId":"{org}"}}"#);
        let req: CreateNodeEnrollmentRequest = serde_json::from_str(&ok).unwrap();
        assert_eq!((req.workspace_id, req.reenroll_node_id), (None, None));
        for extra in [r#","token":"x""#, r#","createdBy":"x""#] {
            let body = format!(r#"{{"kind":"personal","organizationId":"{org}"{extra}}}"#);
            assert!(
                serde_json::from_str::<CreateNodeEnrollmentRequest>(&body).is_err(),
                "{extra}"
            );
        }
        assert!(
            serde_json::from_str::<CreateNodeEnrollmentRequest>(r#"{"kind":"personal"}"#).is_err()
        );
        assert!(
            serde_json::from_str::<CreateNodeEnrollmentRequest>(
                r#"{"kind":"personal","organizationId":"not-a-uuid"}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ActivateNodeRequest>(r#"{"pubkeySha256":"ab","x":1}"#).is_err()
        );
        assert!(serde_json::from_str::<ActivateNodeRequest>("{}").is_err());
    }
}
