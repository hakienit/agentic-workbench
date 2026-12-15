//! Member routes (docs/specs/WB-003-tasks.md 2.15): list, put and delete at organization,
//! workspace and project scope. Every handler makes one `guard::check` call (`scope.read` for the
//! list, `member.manage` for the writes) before it reads the query or the body; the chain it
//! returns carries the stored organization, workspace and project ids. The writes are in
//! `crate::projects` (one transaction each, with the T-16 last-admin rule and the audit record).

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, put};
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;
use wb_domain::ids::{OrganizationId, ProjectId, UserId, WorkspaceId};
use wb_store::projects::{MembershipRow, ScopeChain, ScopeRef};

use crate::api::dto::{MembershipDto, MembershipPage, PutMemberRequest};
use crate::api::error::ApiError;
use crate::api::extract::{ApiBody, IdPath, PageQuery, encode_uuid_cursor, json_response};
use crate::api::guard::{self, Target};
use crate::api::router::Mount;
use crate::api::routes::{Method, Permission};
use crate::api::state::{AppState, Caller};

/// Builds the `ScopeRef` of the scope named by the first path id.
type Scope = fn(Uuid) -> ScopeRef;

/// The three routes of one scope: list, put, delete. The path parameters are `{id}` (the scope
/// object) and `{userId}`, in that order (the `ROUTES` rows).
fn scope_mounts(
    list_path: &'static str,
    member_path: &'static str,
    scope: Scope,
) -> impl Iterator<Item = Mount> {
    [
        Mount {
            method: Method::Get,
            path: list_path,
            handler: get(
                move |State(state): State<AppState>,
                      caller: Caller,
                      IdPath([id]): IdPath<1>,
                      uri: Uri| list_members(state, caller, scope(id), uri),
            ),
        },
        Mount {
            method: Method::Put,
            path: member_path,
            handler: put(
                move |State(state): State<AppState>,
                      caller: Caller,
                      IdPath([id, user]): IdPath<2>,
                      body: ApiBody| {
                    put_member(state, caller, scope(id), user, body)
                },
            ),
        },
        Mount {
            method: Method::Delete,
            path: member_path,
            handler: delete(
                move |State(state): State<AppState>,
                      caller: Caller,
                      IdPath([id, user]): IdPath<2>| {
                    delete_member(state, caller, scope(id), user)
                },
            ),
        },
    ]
    .into_iter()
}

pub fn mounts() -> Vec<Mount> {
    let mut mounts = Vec::with_capacity(9);
    mounts.extend(scope_mounts(
        "/api/v1/organizations/{id}/members",
        "/api/v1/organizations/{id}/members/{userId}",
        ScopeRef::Organization,
    ));
    mounts.extend(scope_mounts(
        "/api/v1/workspaces/{id}/members",
        "/api/v1/workspaces/{id}/members/{userId}",
        ScopeRef::Workspace,
    ));
    mounts.extend(scope_mounts(
        "/api/v1/projects/{id}/members",
        "/api/v1/projects/{id}/members/{userId}",
        ScopeRef::Project,
    ));
    mounts
}

/// The guard call of the three handlers. A refused write is audited (`deny_action`); a read is not.
async fn guarded(
    state: &AppState,
    caller: &Caller,
    permission: Permission,
    scope: ScopeRef,
    deny_action: Option<&'static str>,
) -> Result<ScopeChain, ApiError> {
    guard::check(state, caller, permission, Target::Scope(scope), deny_action)
        .await?
        .ok_or_else(|| {
            // `check` returns a chain for every `Target::Scope`; none is a programming error.
            tracing::error!(
                kind = "handler_error",
                what = "guard returned no chain for a scope",
                "request failed"
            );
            ApiError::internal()
        })
}

/// The stored row as the response body. A time that cannot be formatted is a stored-data fault:
/// 500, not a wrong body.
fn member_dto(m: &MembershipRow) -> Result<MembershipDto, ApiError> {
    Ok(MembershipDto {
        user_id: UserId::from_uuid(m.user_id),
        email: m.email.clone(),
        display_name: m.display_name.clone(),
        role: m.role,
        organization_id: OrganizationId::from_uuid(m.organization_id),
        workspace_id: m.workspace_id.map(WorkspaceId::from_uuid),
        project_id: m.project_id.map(ProjectId::from_uuid),
        created_at: m.created_at.format(&Rfc3339).map_err(|_| {
            tracing::error!(
                kind = "handler_error",
                what = "membership created_at not formattable",
                "request failed"
            );
            ApiError::internal()
        })?,
    })
}

async fn list_members(
    state: AppState,
    caller: Caller,
    scope: ScopeRef,
    uri: Uri,
) -> Result<Response, ApiError> {
    let chain = guarded(&state, &caller, Permission::ScopeRead, scope, None).await?;
    let page = PageQuery::from_uri(&uri)?;
    let after = page.uuid_cursor()?;
    let conn = state.db.client().await?;
    let rows = wb_store::projects::list_members(&conn, &chain, after, page.limit).await?;
    let next_cursor = page.next_cursor(&rows, |m| encode_uuid_cursor(m.user_id));
    let items = rows.iter().map(member_dto).collect::<Result<Vec<_>, _>>()?;
    Ok(json_response(
        StatusCode::OK,
        &MembershipPage { items, next_cursor },
    ))
}

async fn put_member(
    state: AppState,
    caller: Caller,
    scope: ScopeRef,
    user: Uuid,
    body: ApiBody,
) -> Result<Response, ApiError> {
    let chain = guarded(
        &state,
        &caller,
        Permission::MemberManage,
        scope,
        Some("membership.set"),
    )
    .await?;
    let req: PutMemberRequest = body.parse()?;
    let member = crate::projects::set_membership(&state, &caller, &chain, user, &req).await?;
    Ok(json_response(StatusCode::OK, &member_dto(&member)?))
}

async fn delete_member(
    state: AppState,
    caller: Caller,
    scope: ScopeRef,
    user: Uuid,
) -> Result<Response, ApiError> {
    let chain = guarded(
        &state,
        &caller,
        Permission::MemberManage,
        scope,
        Some("membership.removed"),
    )
    .await?;
    crate::projects::remove_membership(&state, &caller, &chain, user).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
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
    use std::collections::HashSet;
    use time::OffsetDateTime;
    use tower::ServiceExt;
    use wb_domain::entity::MemberRole;

    #[test]
    fn nine_mounts_each_a_distinct_row_of_routes_with_the_right_permission() {
        let m = mounts();
        assert_eq!(m.len(), 9);
        let mut seen = HashSet::new();
        for mount in &m {
            assert!(seen.insert((mount.method, mount.path)), "{}", mount.path);
            let row = ROUTES
                .iter()
                .find(|r| r.method == mount.method && r.path == mount.path)
                .unwrap_or_else(|| panic!("no ROUTES row for {}", mount.path));
            let expected = match mount.method {
                Method::Get => Permission::ScopeRead,
                Method::Put | Method::Delete => Permission::MemberManage,
                Method::Post => panic!("no POST member route"),
            };
            assert_eq!(row.permission, expected, "{}", mount.path);
        }
        for scope in ["organizations", "workspaces", "projects"] {
            for (method, tail) in [
                (Method::Get, "/members"),
                (Method::Put, "/members/{userId}"),
                (Method::Delete, "/members/{userId}"),
            ] {
                let path = format!("/api/v1/{scope}/{{id}}{tail}");
                assert!(
                    m.iter().any(|x| x.method == method && x.path == path),
                    "{path}"
                );
            }
        }
    }

    /// Each scope's routes build the `ScopeRef` of its own scope.
    #[test]
    fn the_scope_constructors_are_the_three_levels() {
        let id = Uuid::from_u128(7);
        assert_eq!(
            [
                ScopeRef::Organization,
                ScopeRef::Workspace,
                ScopeRef::Project
            ]
            .map(|f| f(id)),
            [
                ScopeRef::Organization(id),
                ScopeRef::Workspace(id),
                ScopeRef::Project(id)
            ]
        );
    }

    fn row(ws: Option<u128>, project: Option<u128>) -> MembershipRow {
        MembershipRow {
            id: Uuid::from_u128(1),
            user_id: Uuid::from_u128(2),
            organization_id: Uuid::from_u128(3),
            workspace_id: ws.map(Uuid::from_u128),
            project_id: project.map(Uuid::from_u128),
            role: MemberRole::Operator,
            created_by: Some(Uuid::from_u128(9)),
            created_at: OffsetDateTime::UNIX_EPOCH,
            email: "m@example.com".into(),
            display_name: "M".into(),
        }
    }

    #[test]
    fn dto_carries_the_row_and_omits_absent_levels() {
        let v = serde_json::to_value(member_dto(&row(None, None)).unwrap()).unwrap();
        assert_eq!(v["userId"], Uuid::from_u128(2).to_string());
        assert_eq!(v["email"], "m@example.com");
        assert_eq!(v["displayName"], "M");
        assert_eq!(v["role"], "operator");
        assert_eq!(v["organizationId"], Uuid::from_u128(3).to_string());
        assert_eq!(v["createdAt"], "1970-01-01T00:00:00Z");
        assert!(v.get("workspaceId").is_none() && v.get("projectId").is_none());
        // created_by is not part of the body
        assert!(!v.to_string().contains(&Uuid::from_u128(9).to_string()));
        let v = serde_json::to_value(member_dto(&row(Some(4), Some(5))).unwrap()).unwrap();
        assert_eq!(v["workspaceId"], Uuid::from_u128(4).to_string());
        assert_eq!(v["projectId"], Uuid::from_u128(5).to_string());
    }

    async fn send(
        admin: bool,
        method: &str,
        uri: &str,
        body: &'static str,
    ) -> (u16, serde_json::Value) {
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
                        is_installation_admin: admin,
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

    /// A path id that is not a UUID answers 404 before the guard or the database is touched (the
    /// database of `state()` has no tables: a query would answer 500).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_path_id_that_is_not_a_uuid_answers_404() {
        let org = Uuid::from_u128(1);
        let user = Uuid::from_u128(2);
        for (method, uri) in [
            ("GET", "/api/v1/organizations/x/members".to_owned()),
            ("PUT", format!("/api/v1/workspaces/x/members/{user}")),
            ("DELETE", format!("/api/v1/projects/x/members/{user}")),
            ("PUT", format!("/api/v1/organizations/{org}/members/x")),
            ("DELETE", format!("/api/v1/workspaces/{org}/members/x")),
            ("DELETE", format!("/api/v1/projects/{org}/members/7")),
        ] {
            let body = if method == "PUT" {
                r#"{"role":"viewer"}"#
            } else {
                ""
            };
            let (status, v) = send(true, method, &uri, body).await;
            assert_eq!(status, 404, "{method} {uri}");
            assert_eq!(v["error"]["code"], "not_found", "{method} {uri}");
            assert!(v["error"].get("field").is_none(), "{method} {uri}");
        }
    }

    /// The guard runs before the query and the body are read: with the store unable to answer, a
    /// bad query or a bad body still answers the guard's 500, never a 400 that confirms the input
    /// shape (2.10 step 7).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_guard_runs_before_the_query_and_the_body() {
        let id = Uuid::from_u128(1);
        let user = Uuid::from_u128(2);
        for (method, uri, body) in [
            ("GET", format!("/api/v1/projects/{id}/members?limit=0"), ""),
            (
                "PUT",
                format!("/api/v1/workspaces/{id}/members/{user}"),
                r#"{"role":"root"}"#,
            ),
            (
                "PUT",
                format!("/api/v1/organizations/{id}/members/{user}"),
                r#"{"role":"admin","x":1}"#,
            ),
            (
                "PUT",
                format!("/api/v1/projects/{id}/members/{user}"),
                "not json",
            ),
        ] {
            for admin in [false, true] {
                let (status, v) = send(admin, method, &uri, body).await;
                assert_eq!(status, 500, "{method} {uri}");
                assert_eq!(v["error"]["code"], "internal.error", "{method} {uri}");
            }
        }
    }
}
