//! Workflow definition routes (docs/specs/WB-011-tasks.md 2.2, 2.7): the list and the creation of a
//! version. Every handler makes one `guard::check_scope` call before it reads the query or the body.
//! The creation is a writer and lives in `wb-workflow::native` (CI-03); the rules of 422 that need no
//! database are `wb_workflow::definition`, which this file only calls.

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use axum::routing::{get, post};
use serde_json::Value;
use wb_domain::entity::WorkflowDefinition;
use wb_workflow::backend::WorkflowError;
use wb_workflow::definition;
use wb_workflow::native::{Error, NewDefinition};

use crate::agent_registry::has_nul;
use crate::api::dto::{
    CreateWorkflowDefinitionRequest, WorkflowDefinitionDto, WorkflowDefinitionPage, WorkflowSpec,
};
use crate::api::error::ApiError;
use crate::api::extract::{ApiBody, IdPath, PageQuery, encode_uuid_cursor, json_response, rfc3339};
use crate::api::guard;
use crate::api::router::Mount;
use crate::api::routes::{Method, Permission};
use crate::api::state::{AppState, Caller};
use crate::api::validate;

type ScopeRef = wb_store::projects::ScopeRef;

pub fn mounts() -> Vec<Mount> {
    vec![
        Mount {
            method: Method::Get,
            path: "/api/v1/projects/{projectId}/workflow-definitions",
            handler: get(list_definitions),
        },
        Mount {
            method: Method::Post,
            path: "/api/v1/projects/{projectId}/workflow-definitions",
            handler: post(create_definition),
        },
    ]
}

/// The answer for an error of the native backend. A fault of the code or of stored data is logged
/// and answers 500 with no detail.
pub(crate) fn backend_error(e: Error) -> ApiError {
    match e {
        Error::Store(e) => e.into(),
        Error::Workflow(w) => match w {
            // The definition of another project and one that does not exist: one answer.
            WorkflowError::DefinitionNotFound => ApiError::not_found_field("workflowDefinitionId"),
            WorkflowError::KeyReused => ApiError::duplicate("Idempotency-Key"),
            WorkflowError::ConcurrentChange => ApiError::creation_conflict(),
            WorkflowError::Definition(d) => ApiError::unprocessable(&d.field, d.message),
            WorkflowError::Internal(what) => ApiError::internal_logged(what),
        },
    }
}

fn dto(d: &WorkflowDefinition) -> Result<WorkflowDefinitionDto, ApiError> {
    let fault = ApiError::internal_logged;
    Ok(WorkflowDefinitionDto {
        id: d.id,
        organization_id: d.organization_id,
        workspace_id: d.workspace_id,
        project_id: d.project_id,
        name: d.name.clone(),
        version: d.version,
        spec: serde_json::from_value::<WorkflowSpec>(d.spec.clone())
            .map_err(|_| fault("stored workflow spec"))?,
        created_by: d.created_by,
        created_at: rfc3339(d.created_at)?,
    })
}

async fn list_definitions(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([project_id]): IdPath<1>,
    uri: Uri,
) -> Result<Response, ApiError> {
    let chain = guard::check_scope(
        &state,
        &caller,
        Permission::ScopeRead,
        None,
        ScopeRef::Project(project_id),
    )
    .await?;
    let project = chain
        .project_id
        .ok_or_else(|| ApiError::internal_logged("project chain without a project"))?;
    let page = PageQuery::from_uri(&uri)?;
    let after = page.uuid_cursor()?;
    let conn = state.db.client().await?;
    let rows =
        wb_store::workflow::list_workflow_definitions(&conn, project, after, page.limit).await?;
    let next_cursor = page.next_cursor(&rows, |r| encode_uuid_cursor(r.id.as_uuid()));
    let items = rows.iter().map(dto).collect::<Result<Vec<_>, _>>()?;
    Ok(json_response(
        StatusCode::OK,
        &WorkflowDefinitionPage { items, next_cursor },
    ))
}

/// 400 for a field of the wrong shape, then 422 for a value that breaks a rule of the definition
/// (the first one, with the path of its field). What is stored is the SERIALIZED typed spec: serde
/// reads a JSON array as a struct, so the text of the request can say what the typed value does
/// not, and `require_same_shape` refuses such a request.
fn checked_spec(req: &CreateWorkflowDefinitionRequest, raw: &Value) -> Result<Value, ApiError> {
    let typed = serde_json::to_value(&req.spec).map_err(|_| ApiError::internal())?;
    let rule = |e: definition::DefinitionError| ApiError::unprocessable(&e.field, e.message);
    definition::require_same_shape(raw.get("spec").unwrap_or(&Value::Null), &typed, "spec")
        .map_err(rule)?;
    if has_nul(&typed) {
        return Err(ApiError::unprocessable(
            "spec",
            "the spec holds a character that cannot be stored",
        ));
    }
    definition::check(&definition::Spec::parse(&typed).map_err(rule)?).map_err(rule)?;
    Ok(typed)
}

async fn create_definition(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([project_id]): IdPath<1>,
    body: ApiBody,
) -> Result<Response, ApiError> {
    let chain = guard::check_scope(
        &state,
        &caller,
        Permission::AgentEdit,
        Some("workflow_definition.created"),
        ScopeRef::Project(project_id),
    )
    .await?;
    let req: CreateWorkflowDefinitionRequest = body.parse()?;
    let raw: Value = body.parse()?;
    let name = validate::name("name", &req.name)?;
    let spec = checked_spec(&req, &raw)?;
    let (Some(workspace), Some(project)) = (chain.workspace_id, chain.project_id) else {
        return Err(ApiError::internal_logged(
            "workflow create without a project scope",
        ));
    };
    let row = state
        .workflow
        .create_definition(&NewDefinition {
            organization_id: chain.organization_id,
            workspace_id: workspace,
            project_id: project,
            name: &name,
            spec: &spec,
            created_by: caller.user_id,
            client_ip: caller.client_ip,
            request_id: caller.request_id,
        })
        .await
        .map_err(backend_error)?;
    Ok(json_response(StatusCode::CREATED, &dto(&row)?))
}
