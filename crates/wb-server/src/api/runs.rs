//! Run routes (docs/specs/WB-011-tasks.md 2.6, 2.7): submit, the read of a run, its events and its
//! evidence list. Each handler makes one `guard::check_scope` call before it reads the body; a route
//! that has only a run id takes the scope from the stored run, so a run that does not exist and one
//! the caller cannot read answer the same 404. The steps of a submit are `wb-workflow::native`.

use std::collections::BTreeMap;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use uuid::Uuid;
use wb_domain::entity::{PlatformEventRow, WorkflowRun};
use wb_domain::ids::WorkflowRunId;
use wb_domain::policy::PolicySnapshot;
use wb_workflow::backend::{ExecutionView, RunView, SubmitRun, TaskView, WorkflowBackend};

use crate::agent_registry::has_nul;
use crate::api::dto::{
    AgentExecutionDto, EventDto, EventPage, EventSourceDto, EvidencePage, SubmitRunRequest,
    WorkflowRunDto, WorkflowTaskDto,
};
use crate::api::error::ApiError;
use crate::api::extract::{ApiBody, IdPath, PageQuery, json_response, rfc3339};
use crate::api::guard;
use crate::api::router::Mount;
use crate::api::routes::{Method, Permission};
use crate::api::state::{AppState, Caller};
use crate::api::workflows::backend_error;
use crate::policy::projection::project;

type ScopeRef = wb_store::projects::ScopeRef;

/// Entries of an event cursor that a request may carry. The streams of a run are the run stream and,
/// from part B, one per node that ran an execution of it.
const MAX_CURSOR_STREAMS: usize = 64;

pub fn mounts() -> Vec<Mount> {
    vec![
        Mount {
            method: Method::Post,
            path: "/api/v1/projects/{projectId}/workflow-runs",
            handler: post(submit),
        },
        Mount {
            method: Method::Get,
            path: "/api/v1/workflow-runs/{runId}",
            handler: get(get_run),
        },
        Mount {
            method: Method::Get,
            path: "/api/v1/workflow-runs/{runId}/events",
            handler: get(list_events),
        },
        Mount {
            method: Method::Get,
            path: "/api/v1/workflow-runs/{runId}/evidence",
            handler: get(list_evidence),
        },
    ]
}

/// The `Idempotency-Key` header (D16): exactly one, 1 to 255 printable ASCII characters without a
/// space. Else 400 on the field `Idempotency-Key`.
fn idempotency_key(headers: &HeaderMap) -> Result<String, ApiError> {
    let bad = || {
        ApiError::invalid(
            Some("Idempotency-Key"),
            "must be 1 to 255 printable ASCII characters",
        )
    };
    let mut values = headers.get_all("idempotency-key").iter();
    let (Some(v), None) = (values.next(), values.next()) else {
        return Err(bad());
    };
    let key = v.to_str().map_err(|_| bad())?;
    if key.is_empty() || key.len() > 255 || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(bad());
    }
    Ok(key.to_owned())
}

/// `inputs` is a JSON object and holds no NUL (`jsonb` refuses it): else 400 on `inputs`.
fn checked_inputs(req: &SubmitRunRequest) -> Result<(), ApiError> {
    if !req.inputs.is_object() || has_nul(&req.inputs) {
        return Err(ApiError::invalid(
            Some("inputs"),
            "must be a JSON object without a NUL character",
        ));
    }
    Ok(())
}

async fn submit(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([project_id]): IdPath<1>,
    headers: HeaderMap,
    body: ApiBody,
) -> Result<Response, ApiError> {
    // The permission first: a caller without it never learns what the key or the body must be.
    let chain = guard::check_scope(
        &state,
        &caller,
        Permission::RunSubmit,
        Some("run.submitted"),
        ScopeRef::Project(project_id),
    )
    .await?;
    let key = idempotency_key(&headers)?;
    let req: SubmitRunRequest = body.parse()?;
    checked_inputs(&req)?;
    let project = chain
        .project_id
        .ok_or_else(|| ApiError::internal_logged("run submit without a project scope"))?;
    let run = state
        .workflow
        .submit_run(&SubmitRun {
            project_id: project,
            workflow_definition_id: req.workflow_definition_id.as_uuid(),
            inputs: req.inputs,
            idempotency_key: key,
            submitter: caller.user_id,
            client_ip: caller.client_ip,
            request_id: caller.request_id,
        })
        .await
        .map_err(backend_error)?;
    Ok(json_response(StatusCode::ACCEPTED, &run_dto(&run, None)?))
}

fn run_dto(
    r: &WorkflowRun,
    tasks: Option<Vec<WorkflowTaskDto>>,
) -> Result<WorkflowRunDto, ApiError> {
    let time = |t: Option<time::OffsetDateTime>| t.map(rfc3339).transpose();
    Ok(WorkflowRunDto {
        id: r.id,
        correlation_id: r.id,
        organization_id: r.organization_id,
        workspace_id: r.workspace_id,
        project_id: r.project_id,
        workflow_definition_id: r.workflow_definition_id,
        backend: r.backend.clone(),
        state: r.state,
        sub_state: r.sub_state,
        inputs: r.inputs.clone(),
        result: r.result.clone(),
        failure: r.failure.clone(),
        cancel_requested_at: time(r.cancel_requested_at)?,
        cancel_requested_by: r.cancel_requested_by,
        submitted_by: r.submitted_by,
        idempotency_key: r.idempotency_key.clone(),
        created_at: rfc3339(r.created_at)?,
        started_at: time(r.started_at)?,
        ended_at: time(r.ended_at)?,
        tasks,
    })
}

/// The execution without its input, its snapshot and its lease columns. `leftOutShellCommands` is
/// computed from the stored snapshot with the projection (never stored): a snapshot that does not
/// read back is a stored-data fault.
pub(super) fn execution_dto(v: &ExecutionView) -> Result<AgentExecutionDto, ApiError> {
    let e = &v.execution;
    let time = |t: Option<time::OffsetDateTime>| t.map(rfc3339).transpose();
    let left_out = match &v.snapshot {
        None => None,
        Some(content) => {
            let snapshot: PolicySnapshot = serde_json::from_value(content.clone())
                .map_err(|_| ApiError::internal_logged("stored policy snapshot"))?;
            Some(project(&snapshot).left_out).filter(|l| !l.is_empty())
        }
    };
    Ok(AgentExecutionDto {
        id: e.id,
        parent_execution_id: e.parent_execution_id,
        framework_id: e.framework_id.clone(),
        state: e.state,
        credential_mode: e.credential_mode,
        node_id: e.node_id,
        worker_id: e.current_worker_id,
        fence: e.fence,
        attempt: e.attempt,
        output: e.output.clone(),
        error: e.error.clone(),
        usage: e.usage.clone(),
        created_at: rfc3339(e.created_at)?,
        started_at: time(e.started_at)?,
        ended_at: time(e.ended_at)?,
        left_out_shell_commands: left_out,
    })
}

fn task_dto(v: &TaskView) -> Result<WorkflowTaskDto, ApiError> {
    let t = &v.task;
    let time = |t: Option<time::OffsetDateTime>| t.map(rfc3339).transpose();
    Ok(WorkflowTaskDto {
        id: t.id,
        task_key: t.task_key.clone(),
        state: t.state,
        depends_on: t.depends_on.clone(),
        agent_definition_id: t.agent_definition_id,
        idempotent: t.idempotent,
        current_execution_id: t.current_execution_id,
        result: t.result.clone(),
        failure: t.failure.clone(),
        created_at: rfc3339(t.created_at)?,
        started_at: time(t.started_at)?,
        ended_at: time(t.ended_at)?,
        executions: v
            .executions
            .iter()
            .map(execution_dto)
            .collect::<Result<_, _>>()?,
    })
}

/// The stored run, and the guard on the scope that it names. A run that does not exist and one that
/// the caller cannot read answer the same 404.
async fn scoped_run(
    state: &AppState,
    caller: &Caller,
    run_id: Uuid,
    perm: Permission,
) -> Result<WorkflowRun, ApiError> {
    let conn = state.db.client().await?;
    let run = wb_store::workflow::get_workflow_run(&conn, run_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    drop(conn);
    guard::check_scope(
        state,
        caller,
        perm,
        None,
        ScopeRef::Project(run.project_id.as_uuid()),
    )
    .await?;
    Ok(run)
}

async fn get_run(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([run_id]): IdPath<1>,
) -> Result<Response, ApiError> {
    scoped_run(&state, &caller, run_id, Permission::RunRead).await?;
    let RunView { run, tasks } = state
        .workflow
        .query_run(WorkflowRunId::from_uuid(run_id))
        .await
        .map_err(backend_error)?
        .ok_or_else(ApiError::not_found)?;
    let tasks = tasks.iter().map(task_dto).collect::<Result<Vec<_>, _>>()?;
    Ok(json_response(StatusCode::OK, &run_dto(&run, Some(tasks))?))
}

/// The cursor of the event list: base64url, without padding, of a JSON object `{streamId: seq}`
/// (opaque to the client; `docs/p0/06` and ĐX-06-10). One entry per stream that the pages so far
/// reached, so the order of the streams never decides what a page skips. Anything else is 400.
fn decode_cursor(page: &PageQuery) -> Result<BTreeMap<Uuid, i64>, ApiError> {
    let Some(c) = &page.cursor else {
        return Ok(BTreeMap::new());
    };
    let bad = || ApiError::invalid(Some("cursor"), "is not a cursor of this list");
    let bytes = URL_SAFE_NO_PAD.decode(c).map_err(|_| bad())?;
    let text: BTreeMap<String, i64> = serde_json::from_slice(&bytes).map_err(|_| bad())?;
    if text.len() > MAX_CURSOR_STREAMS {
        return Err(bad());
    }
    text.into_iter()
        .map(|(k, v)| match (Uuid::parse_str(&k), v >= 0) {
            (Ok(id), true) => Ok((id, v)),
            _ => Err(bad()),
        })
        .collect()
}

fn encode_cursor(cursor: &BTreeMap<Uuid, i64>) -> Result<String, ApiError> {
    let text: BTreeMap<String, i64> = cursor.iter().map(|(k, v)| (k.to_string(), *v)).collect();
    let json = serde_json::to_vec(&text).map_err(|_| ApiError::internal())?;
    Ok(URL_SAFE_NO_PAD.encode(json))
}

fn event_dto(r: &PlatformEventRow) -> Result<EventDto, ApiError> {
    let fault = |what: &str| ApiError::internal_logged(&format!("stored event {what}"));
    Ok(EventDto {
        event_id: r.event_id,
        event_type: r.event_type.parse().map_err(|_| fault("type"))?,
        schema_version: r.schema_version,
        organization_id: r.organization_id,
        workspace_id: r.workspace_id,
        project_id: r.project_id,
        workflow_run_id: r.workflow_run_id,
        task_id: r.task_id,
        execution_id: r.execution_id,
        node_id: r.node_id,
        worker_id: r.worker_id,
        stream_id: r.stream_id,
        sequence: r.seq,
        fence: r.fence,
        occurred_at: rfc3339(r.occurred_at)?,
        recorded_at: rfc3339(r.recorded_at)?,
        source: EventSourceDto {
            kind: r.source_type.parse().map_err(|_| fault("source"))?,
            id: r.source_id.clone(),
        },
        correlation_id: r.correlation_id.to_string(),
        causation_id: r.causation_id.map(|c| c.to_string()),
        payload: r.payload.clone(),
        disposition: r.disposition,
    })
}

async fn list_events(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([run_id]): IdPath<1>,
    uri: Uri,
) -> Result<Response, ApiError> {
    scoped_run(&state, &caller, run_id, Permission::RunRead).await?;
    let page = PageQuery::from_uri(&uri)?;
    let mut cursor = decode_cursor(&page)?;
    let after: Vec<(Uuid, i64)> = cursor.iter().map(|(k, v)| (*k, *v)).collect();
    let conn = state.db.client().await?;
    // Quarantined rows are never returned (06 section 5); the order is (stream, seq).
    let rows = wb_store::events::list_run_events(&conn, run_id, &after, page.limit).await?;
    drop(conn);
    for r in &rows {
        let seq = i64::try_from(r.seq).map_err(|_| ApiError::internal_logged("stored sequence"))?;
        let at = cursor.entry(r.stream_id.as_uuid()).or_insert(0);
        *at = (*at).max(seq);
    }
    let next_cursor = if rows.len() as i64 == page.limit {
        Some(encode_cursor(&cursor)?)
    } else {
        None
    };
    let items = rows.iter().map(event_dto).collect::<Result<Vec<_>, _>>()?;
    Ok(json_response(
        StatusCode::OK,
        &EventPage { items, next_cursor },
    ))
}

// ponytail: no evidence exists before part B stores it; the scope check is real, the list is empty.
// Add the keyset query on `evidence_artifact` with the first writer of that table.
async fn list_evidence(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([run_id]): IdPath<1>,
    uri: Uri,
) -> Result<Response, ApiError> {
    scoped_run(&state, &caller, run_id, Permission::EvidenceRead).await?;
    PageQuery::from_uri(&uri)?.uuid_cursor()?;
    Ok(json_response(
        StatusCode::OK,
        &EvidencePage {
            items: Vec::new(),
            next_cursor: None,
        },
    ))
}
