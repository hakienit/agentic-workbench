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
/// from part B, one per node that ran an execution of it. Each entry is 24 bytes (16-byte stream id
/// + 8-byte sequence), so 1,500 is 36,000 bytes of binary, 48,000 characters of base64url.
///
/// ponytail: a reverse proxy with an 8 KB limit of the request line stops at about 240 streams;
/// a stored cursor is the way out if a run ever gets there.
const MAX_CURSOR_STREAMS: usize = 1_500;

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

/// The cursor of the event list: base64url, without padding, of a table of stream and sequence.
/// Each entry is 24 bytes: 16-byte stream id (big-endian) + 8-byte sequence (big-endian).
/// (opaque to the client; `docs/p0/06` and ĐX-06-10). One entry per stream that the pages so far
/// reached, so the order of the streams never decides what a page skips. Anything else is 400.
fn decode_cursor(page: &PageQuery) -> Result<BTreeMap<Uuid, i64>, ApiError> {
    let Some(c) = &page.cursor else {
        return Ok(BTreeMap::new());
    };
    let bad = || ApiError::invalid(Some("cursor"), "is not a cursor of this list");
    let bytes = URL_SAFE_NO_PAD.decode(c).map_err(|_| bad())?;

    // Check length is a multiple of 24 (16-byte stream id + 8-byte sequence).
    if bytes.len() % 24 != 0 {
        return Err(bad());
    }
    let count = bytes.len() / 24;
    if count > MAX_CURSOR_STREAMS {
        return Err(bad());
    }

    let mut result = BTreeMap::new();
    let mut last_stream = Uuid::nil();
    for i in 0..count {
        let offset = i * 24;
        let stream_bytes = &bytes[offset..offset + 16];
        let seq_bytes = &bytes[offset + 16..offset + 24];

        let stream_id = Uuid::from_bytes(*<&[u8; 16]>::try_from(stream_bytes).map_err(|_| bad())?);
        let seq_u64 = u64::from_be_bytes(*<&[u8; 8]>::try_from(seq_bytes).map_err(|_| bad())?);
        let seq = i64::try_from(seq_u64).map_err(|_| bad())?;

        // Streams must be strictly ascending (no repeats, no unordered).
        if stream_id <= last_stream {
            return Err(bad());
        }
        last_stream = stream_id;
        result.insert(stream_id, seq);
    }

    Ok(result)
}

fn encode_cursor(cursor: &BTreeMap<Uuid, i64>) -> Result<String, ApiError> {
    if cursor.len() > MAX_CURSOR_STREAMS {
        return Err(ApiError::internal_logged(&format!(
            "cursor has {} streams, exceeds MAX_CURSOR_STREAMS {}",
            cursor.len(),
            MAX_CURSOR_STREAMS
        )));
    }
    let mut bytes = Vec::with_capacity(cursor.len() * 24);
    for (stream_id, seq) in cursor.iter() {
        bytes.extend_from_slice(stream_id.as_bytes());
        let seq_u64 = u64::try_from(*seq)
            .map_err(|_| ApiError::internal_logged("cursor sequence above i64::MAX"))?;
        bytes.extend_from_slice(&seq_u64.to_be_bytes());
    }
    Ok(URL_SAFE_NO_PAD.encode(&bytes))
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

#[cfg(test)]
mod cursor_tests {
    use super::*;

    #[test]
    fn encode_decode_roundtrip() {
        let mut cursor = BTreeMap::new();
        cursor.insert(Uuid::from_u128(1), 100);
        cursor.insert(Uuid::from_u128(2), 200);
        cursor.insert(Uuid::from_u128(3), 300);

        let encoded = encode_cursor(&cursor).expect("encode");
        let decoded = decode_cursor(&PageQuery {
            cursor: Some(encoded),
            limit: 10,
        })
        .expect("decode");

        assert_eq!(decoded, cursor);
    }

    #[test]
    fn reject_unordered_streams() {
        // Build a cursor with streams out of order by directly manipulating the binary format.
        let binary = {
            let mut bytes = Vec::new();
            // First entry: stream id 2
            bytes.extend_from_slice(Uuid::from_u128(2).as_bytes());
            bytes.extend_from_slice(&(200u64).to_be_bytes());
            // Second entry: stream id 1 (before 2, violates ascending order)
            bytes.extend_from_slice(Uuid::from_u128(1).as_bytes());
            bytes.extend_from_slice(&(100u64).to_be_bytes());
            URL_SAFE_NO_PAD.encode(bytes)
        };

        let result = decode_cursor(&PageQuery {
            cursor: Some(binary),
            limit: 10,
        });

        assert!(result.is_err());
    }

    #[test]
    fn reject_repeated_streams() {
        let binary = {
            let mut bytes = Vec::new();
            let stream = Uuid::from_u128(1);
            bytes.extend_from_slice(stream.as_bytes());
            bytes.extend_from_slice(&(100u64).to_be_bytes());
            bytes.extend_from_slice(stream.as_bytes());
            bytes.extend_from_slice(&(200u64).to_be_bytes());
            URL_SAFE_NO_PAD.encode(bytes)
        };

        let result = decode_cursor(&PageQuery {
            cursor: Some(binary),
            limit: 10,
        });

        assert!(result.is_err());
    }

    #[test]
    fn max_1500_streams_pass() {
        let mut cursor = BTreeMap::new();
        for i in 1..=1_500 {
            cursor.insert(Uuid::from_u128(i as u128), i as i64);
        }

        let encoded = encode_cursor(&cursor).expect("encode");
        let decoded = decode_cursor(&PageQuery {
            cursor: Some(encoded),
            limit: 10,
        })
        .expect("decode");

        assert_eq!(decoded.len(), 1_500);
    }

    #[test]
    fn max_1501_streams_fail_in_both_directions() {
        let mut cursor = BTreeMap::new();
        for i in 1..=1_501u128 {
            cursor.insert(Uuid::from_u128(i), i as i64);
        }
        // Out: the server never hands the client a cursor that it would refuse (an internal error).
        let out = encode_cursor(&cursor).expect_err("1,501 streams do not encode");
        assert_eq!(out.status, StatusCode::INTERNAL_SERVER_ERROR);
        // In: a well-formed cursor of 1,501 streams, built by hand, is a 400.
        let mut bytes = Vec::new();
        for (stream, seq) in &cursor {
            bytes.extend_from_slice(stream.as_bytes());
            bytes.extend_from_slice(&u64::try_from(*seq).unwrap().to_be_bytes());
        }
        let back = decode_cursor(&PageQuery {
            cursor: Some(URL_SAFE_NO_PAD.encode(bytes)),
            limit: 10,
        })
        .expect_err("1,501 streams do not decode");
        assert_eq!(back.status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn reject_invalid_base64() {
        let result = decode_cursor(&PageQuery {
            cursor: Some("!!!".to_string()),
            limit: 10,
        });
        assert!(result.is_err());
    }

    #[test]
    fn reject_bad_length() {
        let binary = URL_SAFE_NO_PAD.encode(b"not_multiple_of_24");
        let result = decode_cursor(&PageQuery {
            cursor: Some(binary),
            limit: 10,
        });
        assert!(result.is_err());
    }

    #[test]
    fn reject_padding_in_base64url() {
        let valid_cursor = {
            let mut bytes = Vec::new();
            let stream = Uuid::from_u128(1);
            bytes.extend_from_slice(stream.as_bytes());
            bytes.extend_from_slice(&(100u64).to_be_bytes());
            URL_SAFE_NO_PAD.encode(bytes)
        };

        // Add padding to make it invalid.
        let invalid_cursor = format!("{}=", valid_cursor);

        let result = decode_cursor(&PageQuery {
            cursor: Some(invalid_cursor),
            limit: 10,
        });
        assert!(result.is_err());
    }

    #[test]
    fn reject_plus_and_slash_in_base64url() {
        let binary_with_plus_slash = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz+/";

        let result = decode_cursor(&PageQuery {
            cursor: Some(binary_with_plus_slash.to_string()),
            limit: 10,
        });
        assert!(result.is_err());
    }

    #[test]
    fn reject_old_json_format() {
        // Old JSON format: {"uuid-string": sequence}
        let old_json =
            URL_SAFE_NO_PAD.encode(r#"{"00000000-0000-0000-0000-000000000001":100}"#.as_bytes());

        let result = decode_cursor(&PageQuery {
            cursor: Some(old_json),
            limit: 10,
        });
        assert!(result.is_err());
    }

    #[test]
    fn reject_sequence_above_i64_max() {
        // A sequence value above i64::MAX is refused.
        let binary = {
            let mut bytes = Vec::new();
            bytes.extend_from_slice(Uuid::from_u128(1).as_bytes());
            // u64::MAX, which is above i64::MAX
            bytes.extend_from_slice(&u64::MAX.to_be_bytes());
            URL_SAFE_NO_PAD.encode(bytes)
        };

        let result = decode_cursor(&PageQuery {
            cursor: Some(binary),
            limit: 10,
        });
        assert!(result.is_err());
    }

    #[test]
    fn encode_rejects_too_many_streams() {
        // Encode should reject more than MAX_CURSOR_STREAMS.
        let mut cursor = BTreeMap::new();
        for i in 0..=MAX_CURSOR_STREAMS {
            cursor.insert(Uuid::from_u128(i as u128), i as i64);
        }

        let result = encode_cursor(&cursor);
        assert!(result.is_err());
    }
}
