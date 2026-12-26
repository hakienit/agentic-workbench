//! Agent routes (docs/specs/WB-011-tasks.md 2.2, 2.7): the framework list, and the definitions of a
//! project. Every handler with a permission makes one `guard::check` call before it reads the query
//! or the body; a route that has only an id takes the scope from the stored row (`agent_registry::get`).
//! The work is in `crate::agent_registry`.

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use wb_domain::values::AgentFrameworkId;

use crate::agent_registry;
use crate::api::dto::{AgentDefinitionPage, AgentFrameworkPage, CreateAgentDefinitionRequest};
use crate::api::error::ApiError;
use crate::api::extract::{ApiBody, IdPath, PageQuery, encode_uuid_cursor, json_response};
use crate::api::guard;
use crate::api::router::Mount;
use crate::api::routes::{Method, Permission};
use crate::api::state::{AppState, Caller};

type ScopeRef = wb_store::projects::ScopeRef;

pub fn mounts() -> Vec<Mount> {
    vec![
        Mount {
            method: Method::Get,
            path: "/api/v1/agent-frameworks",
            handler: get(list_frameworks),
        },
        Mount {
            method: Method::Get,
            path: "/api/v1/projects/{projectId}/agent-definitions",
            handler: get(list_definitions),
        },
        Mount {
            method: Method::Get,
            path: "/api/v1/agent-definitions/{id}",
            handler: get(get_definition),
        },
        Mount {
            method: Method::Post,
            path: "/api/v1/projects/{projectId}/agent-definitions",
            handler: post(create_definition),
        },
    ]
}

/// The cursor of the framework list: base64url, without padding, of the last id (the id is text, so
/// `PageQuery::uuid_cursor` does not fit). A cursor that is not an id is 400, as for the other lists.
fn framework_cursor(page: &PageQuery) -> Result<Option<String>, ApiError> {
    let Some(c) = &page.cursor else {
        return Ok(None);
    };
    URL_SAFE_NO_PAD
        .decode(c)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .filter(|id| AgentFrameworkId::parse(id).is_ok())
        .map(Some)
        .ok_or_else(|| ApiError::invalid(Some("cursor"), "is not a cursor of this list"))
}

/// `GET /agent-frameworks` (`authenticated`): no guard call, the list is the filter.
async fn list_frameworks(
    State(state): State<AppState>,
    caller: Caller,
    uri: Uri,
) -> Result<Response, ApiError> {
    let page = PageQuery::from_uri(&uri)?;
    let after = framework_cursor(&page)?;
    let items =
        agent_registry::list_frameworks(&state, &caller, after.as_deref(), page.limit).await?;
    let next_cursor = page.next_cursor(&items, |f| URL_SAFE_NO_PAD.encode(f.id.as_str()));
    Ok(json_response(
        StatusCode::OK,
        &AgentFrameworkPage { items, next_cursor },
    ))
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
    let rows = agent_registry::list(&state, project, after, page.limit).await?;
    let next_cursor = page.next_cursor(&rows, |r| encode_uuid_cursor(r.id));
    let items = rows
        .iter()
        .map(agent_registry::dto)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json_response(
        StatusCode::OK,
        &AgentDefinitionPage { items, next_cursor },
    ))
}

async fn get_definition(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([id]): IdPath<1>,
) -> Result<Response, ApiError> {
    let row = agent_registry::get(&state, &caller, id).await?;
    Ok(json_response(StatusCode::OK, &agent_registry::dto(&row)?))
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
        Some("agent_definition.created"),
        ScopeRef::Project(project_id),
    )
    .await?;
    let req: CreateAgentDefinitionRequest = body.parse()?;
    // The policy as the client sent it: the typed field cannot tell a nested array from an object
    // (`agent_registry::checked_policy`).
    let raw: serde_json::Value = body.parse()?;
    let row =
        agent_registry::create(&state, &caller, &chain, &req, raw.get("defaultPolicy")).await?;
    Ok(json_response(
        StatusCode::CREATED,
        &agent_registry::dto(&row)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::routes::ROUTES;
    use crate::api::state::testing::{body_json, empty, request, state};
    use axum::Router;
    use axum::body::Body;
    use axum::extract::Request;
    use axum::middleware::{self, Next};
    use tower::ServiceExt;
    use uuid::Uuid;

    #[test]
    fn four_mounts_each_a_row_of_routes_with_the_permission_of_08_section_2() {
        let m = mounts();
        assert_eq!(m.len(), 4);
        for (method, path, permission) in [
            (
                Method::Get,
                "/api/v1/agent-frameworks",
                Permission::Authenticated,
            ),
            (
                Method::Get,
                "/api/v1/projects/{projectId}/agent-definitions",
                Permission::ScopeRead,
            ),
            (
                Method::Get,
                "/api/v1/agent-definitions/{id}",
                Permission::ScopeRead,
            ),
            (
                Method::Post,
                "/api/v1/projects/{projectId}/agent-definitions",
                Permission::AgentEdit,
            ),
        ] {
            assert!(
                m.iter().any(|x| x.method == method && x.path == path),
                "{path}"
            );
            let row = ROUTES
                .iter()
                .find(|r| r.method == method && r.path == path)
                .unwrap_or_else(|| panic!("no ROUTES row for {path}"));
            assert_eq!(row.permission, permission, "{path}");
        }
    }

    #[test]
    fn the_framework_cursor_is_an_id_and_nothing_else() {
        let page = |c: Option<&str>| PageQuery {
            limit: 50,
            cursor: c.map(str::to_owned),
        };
        assert_eq!(framework_cursor(&page(None)).unwrap(), None);
        let ok = URL_SAFE_NO_PAD.encode("claude-code");
        assert_eq!(
            framework_cursor(&page(Some(&ok))).unwrap().as_deref(),
            Some("claude-code")
        );
        for bad in [
            URL_SAFE_NO_PAD.encode("Claude Code"),
            URL_SAFE_NO_PAD.encode(""),
            URL_SAFE_NO_PAD.encode([0xff, 0xfe]),
            URL_SAFE_NO_PAD.encode("a\0b"),
            "!!".to_owned(),
        ] {
            let e = framework_cursor(&page(Some(&bad))).unwrap_err();
            assert_eq!(
                (e.status.as_u16(), e.field.as_deref()),
                (400, Some("cursor"))
            );
        }
    }

    async fn send(method: &str, uri: &str, body: &'static str) -> (u16, serde_json::Value) {
        let mut router = Router::new();
        for m in mounts() {
            router = router.route(m.path, m.handler);
        }
        let app = router
            .layer(middleware::from_fn(
                move |mut req: Request, next: Next| async move {
                    req.extensions_mut().insert(Caller {
                        user_id: Uuid::nil(),
                        email: "a@example.com".into(),
                        display_name: "A".into(),
                        is_installation_admin: true,
                        session_id: "0".repeat(64),
                        client_ip: None,
                        request_id: None,
                    });
                    next.run(req).await
                },
            ))
            .with_state(state().await);
        let req = if body.is_empty() {
            empty(request(method, uri))
        } else {
            request(method, uri)
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap()
        };
        let res = app.oneshot(req).await.unwrap();
        (res.status().as_u16(), body_json(res).await)
    }

    /// A path id that is not a UUID answers 404 before the guard or the database is touched.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_path_id_that_is_not_a_uuid_answers_404() {
        for (method, uri, body) in [
            ("GET", "/api/v1/projects/x/agent-definitions", ""),
            ("GET", "/api/v1/agent-definitions/x", ""),
            (
                "POST",
                "/api/v1/projects/x/agent-definitions",
                r#"{"name":"a"}"#,
            ),
        ] {
            let (status, v) = send(method, uri, body).await;
            assert_eq!(status, 404, "{method} {uri}");
            assert_eq!(v["error"]["code"], "not_found");
        }
    }

    /// The guard runs before the query and the body are read: with a store that cannot answer, a
    /// body or a query that is wrong still answers the guard's 500, never a 400 or a 422 that
    /// confirms the shape to a caller whose permission is not decided.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_guard_runs_before_the_query_and_the_body() {
        let id = Uuid::from_u128(1);
        for (method, uri, body) in [
            (
                "GET",
                format!("/api/v1/projects/{id}/agent-definitions?limit=0"),
                "",
            ),
            (
                "POST",
                format!("/api/v1/projects/{id}/agent-definitions"),
                "not json",
            ),
            (
                "POST",
                format!("/api/v1/projects/{id}/agent-definitions"),
                r#"{"name":"a","frameworkId":"nope","promptTemplate":"p","tools":["Bad"],"defaultPolicy":{"network":[null,true,true,true]}}"#,
            ),
        ] {
            let (status, v) = send(method, &uri, body).await;
            assert_eq!(status, 500, "{method} {uri}");
            assert_eq!(v["error"]["code"], "internal.error");
        }
    }
}
