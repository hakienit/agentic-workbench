//! Request and response bodies of the full-body routes of contract 2.16 (C5): the AT-01 routes
//! (1, 4 to 10) and the AT-16 routes (49, 51, 53, 59 to 61). Every other route declares a generic
//! object body.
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

// ponytail: nothing serves these types at M0, so most are only reached through the schema; the M1
// handlers construct them. Remove this when the first handler lands.
#![allow(dead_code)]

use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use utoipa::openapi::schema::{Object, ObjectBuilder, SchemaFormat, Type};
use wb_domain::entity::{EventDisposition, EvidenceStatus};
use wb_domain::event::{EventType, SourceType};
use wb_domain::ids::*;
use wb_domain::state::{AgentExecutionState, RunSubState, WorkflowRunState, WorkflowTaskState};
use wb_domain::values::{AgentFrameworkId, CredentialMode};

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

/// Lowercase hyphenated UUID text. `utoipa`'s `uuid` feature is off, so the format is named by hand.
fn uuid_schema() -> Object {
    ObjectBuilder::new()
        .schema_type(Type::String)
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
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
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

page!(OrganizationPage, OrganizationDto);
page!(WorkspacePage, WorkspaceDto);
page!(ProjectPage, ProjectDto);
page!(
    /// The cursor is per stream (02 section 6.3), opaque to the client.
    EventPage,
    EventDto
);
page!(EvidencePage, EvidenceDto);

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
}
