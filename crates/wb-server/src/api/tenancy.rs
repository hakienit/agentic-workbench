//! Tenancy routes (docs/specs/WB-003-tasks.md 2.15): organizations, workspaces, projects. Every
//! handler reads its path parameters, makes exactly one `guard::check` call (2.10 step 7), then the
//! query or the body, then the work. A scoped route takes the organization and workspace ids from
//! the `ScopeChain` the guard returns (the stored rows), never from the request. Writes go through
//! `crate::projects` (one transaction each, audit record last, 2.11). `wb_store::projects` is named
//! by full path only (CI-03).

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use axum::routing::{get, post};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use wb_domain::ids::{OrganizationId, ProjectId, UserId, WorkspaceId};

use crate::api::dto::{
    CreateOrganizationRequest, CreateProjectRequest, CreateWorkspaceRequest, OrganizationDto,
    OrganizationPage, ProjectDto, ProjectPage, WorkspaceDto, WorkspacePage,
};
use crate::api::error::ApiError;
use crate::api::extract::{ApiBody, IdPath, PageQuery, encode_uuid_cursor, json_response};
use crate::api::guard::{self, Target};
use crate::api::router::Mount;
use crate::api::routes::{Method, Permission};
use crate::api::state::{AppState, Caller};

type ScopeChain = wb_store::projects::ScopeChain;

pub fn mounts() -> Vec<Mount> {
    vec![
        Mount {
            method: Method::Get,
            path: "/api/v1/organizations",
            handler: get(list_organizations),
        },
        Mount {
            method: Method::Post,
            path: "/api/v1/organizations",
            handler: post(create_organization),
        },
        Mount {
            method: Method::Get,
            path: "/api/v1/organizations/{orgId}/workspaces",
            handler: get(list_workspaces),
        },
        Mount {
            method: Method::Post,
            path: "/api/v1/organizations/{orgId}/workspaces",
            handler: post(create_workspace),
        },
        Mount {
            method: Method::Get,
            path: "/api/v1/workspaces/{wsId}/projects",
            handler: get(list_projects),
        },
        Mount {
            method: Method::Get,
            path: "/api/v1/projects/{projectId}",
            handler: get(get_project),
        },
        Mount {
            method: Method::Post,
            path: "/api/v1/workspaces/{wsId}/projects",
            handler: post(create_project),
        },
    ]
}

/// A failure that has no body worth sending: the detail goes to the log, never a value.
fn internal(what: &'static str) -> ApiError {
    tracing::error!(kind = "handler_error", what, "request failed");
    ApiError::internal()
}

/// A stored time that cannot be shown is a stored-data fault: 500, not a wrong body.
fn rfc3339(t: OffsetDateTime) -> Result<String, ApiError> {
    t.format(&Rfc3339)
        .map_err(|_| internal("stored time not formattable"))
}

fn rfc3339_opt(t: Option<OffsetDateTime>) -> Result<Option<String>, ApiError> {
    t.map(rfc3339).transpose()
}

fn org_dto(r: &wb_store::projects::OrgRow) -> Result<OrganizationDto, ApiError> {
    Ok(OrganizationDto {
        id: OrganizationId::from_uuid(r.id),
        slug: r.slug.clone(),
        name: r.name.clone(),
        created_at: rfc3339(r.created_at)?,
        archived_at: rfc3339_opt(r.archived_at)?,
    })
}

fn workspace_dto(r: &wb_store::projects::WorkspaceRow) -> Result<WorkspaceDto, ApiError> {
    Ok(WorkspaceDto {
        id: WorkspaceId::from_uuid(r.id),
        organization_id: OrganizationId::from_uuid(r.organization_id),
        slug: r.slug.clone(),
        name: r.name.clone(),
        created_at: rfc3339(r.created_at)?,
        archived_at: rfc3339_opt(r.archived_at)?,
    })
}

fn project_dto(r: &wb_store::projects::ProjectRow) -> Result<ProjectDto, ApiError> {
    Ok(ProjectDto {
        id: ProjectId::from_uuid(r.id),
        organization_id: OrganizationId::from_uuid(r.organization_id),
        workspace_id: WorkspaceId::from_uuid(r.workspace_id),
        slug: r.slug.clone(),
        name: r.name.clone(),
        description: r.description.clone(),
        repo_url: r.repo_url.clone(),
        created_by: UserId::from_uuid(r.created_by),
        created_at: rfc3339(r.created_at)?,
        archived_at: rfc3339_opt(r.archived_at)?,
    })
}

/// The chain `guard::check` returns for a `Target::Scope` that was allowed. `None` there is a
/// programming error of the handler, not a caller error.
fn scoped(chain: Option<ScopeChain>) -> Result<ScopeChain, ApiError> {
    chain.ok_or_else(|| internal("guard returned no scope chain for a scoped route"))
}

/// The workspace id of a workspace or project chain.
fn workspace_of(chain: &ScopeChain) -> Result<uuid::Uuid, ApiError> {
    chain
        .workspace_id
        .ok_or_else(|| internal("scope chain without a workspace"))
}

// ---- organizations ----

/// `GET /organizations` (`authenticated`): the organizations where the caller has a membership at
/// any level. No guard call: the list is the filter.
async fn list_organizations(
    State(state): State<AppState>,
    caller: Caller,
    uri: Uri,
) -> Result<Response, ApiError> {
    let page = PageQuery::from_uri(&uri)?;
    let after = page.uuid_cursor()?;
    let conn = state.db.client().await?;
    let rows = wb_store::projects::list_organizations_for(&conn, caller.user_id, after, page.limit)
        .await?;
    let next_cursor = page.next_cursor(&rows, |r| encode_uuid_cursor(r.id));
    let items = rows.iter().map(org_dto).collect::<Result<Vec<_>, _>>()?;
    Ok(json_response(
        StatusCode::OK,
        &OrganizationPage { items, next_cursor },
    ))
}

async fn create_organization(
    State(state): State<AppState>,
    caller: Caller,
    body: ApiBody,
) -> Result<Response, ApiError> {
    guard::check(
        &state,
        &caller,
        Permission::OrgCreate,
        Target::Installation,
        Some("organization.created"),
    )
    .await?;
    let req: CreateOrganizationRequest = body.parse()?;
    let org = crate::projects::create_organization(&state, &caller, &req).await?;
    Ok(json_response(StatusCode::CREATED, &org_dto(&org)?))
}

// ---- workspaces ----

async fn list_workspaces(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([org_id]): IdPath<1>,
    uri: Uri,
) -> Result<Response, ApiError> {
    let chain = scoped(
        guard::check(
            &state,
            &caller,
            Permission::ScopeRead,
            Target::Scope(wb_store::projects::ScopeRef::Organization(org_id)),
            None,
        )
        .await?,
    )?;
    let page = PageQuery::from_uri(&uri)?;
    let after = page.uuid_cursor()?;
    let conn = state.db.client().await?;
    let rows = wb_store::projects::list_workspaces(&conn, chain.organization_id, after, page.limit)
        .await?;
    let next_cursor = page.next_cursor(&rows, |r| encode_uuid_cursor(r.id));
    let items = rows
        .iter()
        .map(workspace_dto)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json_response(
        StatusCode::OK,
        &WorkspacePage { items, next_cursor },
    ))
}

async fn create_workspace(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([org_id]): IdPath<1>,
    body: ApiBody,
) -> Result<Response, ApiError> {
    let chain = scoped(
        guard::check(
            &state,
            &caller,
            Permission::OrgManage,
            Target::Scope(wb_store::projects::ScopeRef::Organization(org_id)),
            Some("workspace.created"),
        )
        .await?,
    )?;
    let req: CreateWorkspaceRequest = body.parse()?;
    let ws = crate::projects::create_workspace(&state, &caller, &chain, &req).await?;
    Ok(json_response(StatusCode::CREATED, &workspace_dto(&ws)?))
}

// ---- projects ----

async fn list_projects(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([ws_id]): IdPath<1>,
    uri: Uri,
) -> Result<Response, ApiError> {
    let chain = scoped(
        guard::check(
            &state,
            &caller,
            Permission::ScopeRead,
            Target::Scope(wb_store::projects::ScopeRef::Workspace(ws_id)),
            None,
        )
        .await?,
    )?;
    let ws = workspace_of(&chain)?;
    let page = PageQuery::from_uri(&uri)?;
    let after = page.uuid_cursor()?;
    let conn = state.db.client().await?;
    let rows = wb_store::projects::list_projects(&conn, ws, after, page.limit).await?;
    let next_cursor = page.next_cursor(&rows, |r| encode_uuid_cursor(r.id));
    let items = rows
        .iter()
        .map(project_dto)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json_response(
        StatusCode::OK,
        &ProjectPage { items, next_cursor },
    ))
}

async fn get_project(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([project_id]): IdPath<1>,
) -> Result<Response, ApiError> {
    let chain = scoped(
        guard::check(
            &state,
            &caller,
            Permission::ScopeRead,
            Target::Scope(wb_store::projects::ScopeRef::Project(project_id)),
            None,
        )
        .await?,
    )?;
    let id = chain
        .project_id
        .ok_or_else(|| internal("project chain without a project"))?;
    let conn = state.db.client().await?;
    // Gone between the guard and the read: the same answer as an object that never existed.
    let project = wb_store::projects::get_project(&conn, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(json_response(StatusCode::OK, &project_dto(&project)?))
}

async fn create_project(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([ws_id]): IdPath<1>,
    body: ApiBody,
) -> Result<Response, ApiError> {
    let chain = scoped(
        guard::check(
            &state,
            &caller,
            Permission::ProjectCreate,
            Target::Scope(wb_store::projects::ScopeRef::Workspace(ws_id)),
            Some("project.created"),
        )
        .await?,
    )?;
    let req: CreateProjectRequest = body.parse()?;
    let project = crate::projects::create_project(&state, &caller, &chain, &req).await?;
    Ok(json_response(StatusCode::CREATED, &project_dto(&project)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::routes::ROUTES;
    use crate::api::state::testing::{body_json, request, state};
    use axum::Router;
    use axum::body::Body;
    use axum::extract::Request;
    use axum::middleware::{self, Next};
    use tower::ServiceExt;
    use uuid::Uuid;
    use wb_domain::entity::MemberRole;

    const NIL: &str = "00000000-0000-0000-0000-000000000000";

    fn caller(admin: bool) -> Caller {
        Caller {
            user_id: Uuid::from_u128(1),
            email: "a@example.com".into(),
            display_name: "A".into(),
            is_installation_admin: admin,
            session_id: "0".repeat(64),
            client_ip: None,
            request_id: None,
        }
    }

    fn time(secs: i64) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(secs).unwrap()
    }

    fn chain(ws: Option<u128>, project: Option<u128>) -> ScopeChain {
        ScopeChain {
            organization_id: Uuid::from_u128(100),
            workspace_id: ws.map(Uuid::from_u128),
            project_id: project.map(Uuid::from_u128),
            org_role: Some(MemberRole::Admin),
            workspace_role: None,
            project_role: None,
        }
    }

    // ---- mounts ----

    #[test]
    fn mounts_are_the_seven_tenancy_rows_with_their_permissions() {
        use Method::*;
        use Permission::*;
        let want = [
            (Get, "/api/v1/organizations", Authenticated),
            (Post, "/api/v1/organizations", OrgCreate),
            (Get, "/api/v1/organizations/{orgId}/workspaces", ScopeRead),
            (Post, "/api/v1/organizations/{orgId}/workspaces", OrgManage),
            (Get, "/api/v1/workspaces/{wsId}/projects", ScopeRead),
            (Get, "/api/v1/projects/{projectId}", ScopeRead),
            (Post, "/api/v1/workspaces/{wsId}/projects", ProjectCreate),
        ];
        let mounted = mounts();
        assert_eq!(mounted.len(), want.len());
        for (method, path, permission) in want {
            assert!(
                mounted.iter().any(|m| m.method == method && m.path == path),
                "{path} not mounted"
            );
            let row = ROUTES
                .iter()
                .find(|r| r.method == method && r.path == path)
                .unwrap_or_else(|| panic!("{path} is not a ROUTES row"));
            assert_eq!(row.permission, permission, "{path}");
        }
        let mut pairs: Vec<_> = mounted.iter().map(|m| (m.method, m.path)).collect();
        pairs.sort();
        pairs.dedup();
        assert_eq!(pairs.len(), want.len(), "no pair twice");
    }

    // ---- DTOs ----

    #[test]
    fn org_dto_carries_the_stored_row_and_omits_an_absent_archive_time() {
        let row = wb_store::projects::OrgRow {
            id: Uuid::from_u128(5),
            slug: "acme".into(),
            name: "Acme".into(),
            created_at: time(0),
            archived_at: None,
        };
        let v = serde_json::to_value(org_dto(&row).unwrap()).unwrap();
        assert_eq!(v["id"], Uuid::from_u128(5).to_string());
        assert_eq!(
            (v["slug"].as_str(), v["name"].as_str()),
            (Some("acme"), Some("Acme"))
        );
        assert_eq!(v["createdAt"], "1970-01-01T00:00:00Z");
        assert!(v.get("archivedAt").is_none());
    }

    #[test]
    fn workspace_dto_takes_the_organization_from_the_row() {
        let row = wb_store::projects::WorkspaceRow {
            id: Uuid::from_u128(6),
            organization_id: Uuid::from_u128(100),
            slug: "ws".into(),
            name: "W".into(),
            created_at: time(60),
            archived_at: Some(time(120)),
        };
        let v = serde_json::to_value(workspace_dto(&row).unwrap()).unwrap();
        assert_eq!(v["organizationId"], Uuid::from_u128(100).to_string());
        assert_eq!(v["createdAt"], "1970-01-01T00:01:00Z");
        assert_eq!(v["archivedAt"], "1970-01-01T00:02:00Z");
    }

    #[test]
    fn project_dto_keeps_optionals_out_when_absent_and_never_has_a_credential() {
        let mut row = wb_store::projects::ProjectRow {
            id: Uuid::from_u128(7),
            organization_id: Uuid::from_u128(100),
            workspace_id: Uuid::from_u128(6),
            slug: "p".into(),
            name: "P".into(),
            description: None,
            repo_url: None,
            created_by: Uuid::from_u128(1),
            created_at: time(0),
            archived_at: None,
        };
        let v = serde_json::to_value(project_dto(&row).unwrap()).unwrap();
        assert!(v.get("description").is_none() && v.get("repoUrl").is_none());
        assert_eq!(v["workspaceId"], Uuid::from_u128(6).to_string());
        assert_eq!(v["createdBy"], Uuid::from_u128(1).to_string());
        row.description = Some("d".into());
        row.repo_url = Some("https://git.example/x.git".into());
        let v = serde_json::to_value(project_dto(&row).unwrap()).unwrap();
        assert_eq!(v["description"], "d");
        assert_eq!(v["repoUrl"], "https://git.example/x.git");
        assert!(!v.to_string().to_lowercase().contains("credential"));
    }

    #[test]
    fn a_time_outside_rfc3339_is_a_500_not_a_wrong_body() {
        // RFC 3339 has four year digits and no sign: year -1 cannot be shown.
        let far = OffsetDateTime::from_unix_timestamp(-62_167_219_201).unwrap();
        assert_eq!(rfc3339(far).unwrap_err(), ApiError::internal());
    }

    // ---- guard result helpers ----

    #[test]
    fn a_missing_chain_or_workspace_is_a_programming_error_500() {
        assert_eq!(scoped(None).unwrap_err(), ApiError::internal());
        assert_eq!(scoped(Some(chain(None, None))).unwrap(), chain(None, None));
        assert_eq!(
            workspace_of(&chain(None, None)).unwrap_err(),
            ApiError::internal()
        );
        assert_eq!(
            workspace_of(&chain(Some(3), Some(4))).unwrap(),
            Uuid::from_u128(3)
        );
    }

    // ---- paging, as the list handlers use it ----

    #[test]
    fn next_cursor_is_the_last_id_of_a_full_page_only() {
        let page = |limit: i64| PageQuery {
            limit,
            cursor: None,
        };
        let ids: Vec<Uuid> = (1..=3).map(Uuid::from_u128).collect();
        let cursor =
            |p: &PageQuery, items: &[Uuid]| p.next_cursor(items, |i| encode_uuid_cursor(*i));
        // full page: the cursor names the last item and round-trips to it
        let full = cursor(&page(3), &ids).expect("a full page has a cursor");
        let back = PageQuery {
            limit: 3,
            cursor: Some(full),
        };
        assert_eq!(back.uuid_cursor().unwrap(), Some(ids[2]));
        // short page and empty page: no cursor
        assert_eq!(cursor(&page(4), &ids), None);
        assert_eq!(cursor(&page(1), &[]), None);
    }

    // ---- through the router ----

    /// The routes behind a layer that puts a fixed `Caller` into the extensions (the session layer's
    /// job). The database behind `state()` has no tables, so only the paths that answer before a
    /// query are reachable: the path parameter and the query of `GET /organizations`. A refusal on
    /// a write route appends a `denied` record, so the 403 and 404 answers of the guard are proved
    /// against a migrated database by the acceptance tests (Q-04), not here.
    async fn app() -> Router {
        let mut router = Router::new();
        for m in mounts() {
            router = router.route(m.path, m.handler);
        }
        router
            .layer(middleware::from_fn(
                |mut req: Request, next: Next| async move {
                    req.extensions_mut().insert(caller(true));
                    next.run(req).await
                },
            ))
            .with_state(state().await)
    }

    async fn send(method: &str, uri: &str, body: &str) -> (u16, serde_json::Value) {
        let req = request(method, uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_owned()))
            .unwrap();
        let res = app().await.oneshot(req).await.unwrap();
        (res.status().as_u16(), body_json(res).await)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_path_parameter_that_is_not_a_uuid_answers_404_before_anything_else() {
        for (method, uri) in [
            ("GET", "/api/v1/organizations/x/workspaces?limit=0"),
            ("POST", "/api/v1/organizations/x/workspaces"),
            ("GET", "/api/v1/workspaces/x/projects"),
            ("POST", "/api/v1/workspaces/x/projects"),
            ("GET", "/api/v1/projects/x"),
            ("GET", &format!("/api/v1/projects/{NIL}0")),
        ] {
            let (status, body) = send(method, uri, "{}").await;
            assert_eq!(status, 404, "{method} {uri}");
            assert_eq!(body["error"]["code"], "not_found", "{method} {uri}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn list_organizations_names_the_bad_query_field() {
        for (uri, field) in [
            ("/api/v1/organizations?limit=0", "limit"),
            ("/api/v1/organizations?limit=201", "limit"),
            ("/api/v1/organizations?limit=-1", "limit"),
            ("/api/v1/organizations?limit=1&limit=2", "limit"),
            ("/api/v1/organizations?cursor=AAAA", "cursor"),
            // an 8-byte (audit) cursor is not a UUID cursor
            ("/api/v1/organizations?cursor=AAAAAAAAAAA", "cursor"),
            ("/api/v1/organizations?cursor=", "cursor"),
        ] {
            let (status, body) = send("GET", uri, "").await;
            assert_eq!(status, 400, "{uri}");
            assert_eq!(body["error"]["code"], "input.invalid", "{uri}");
            assert_eq!(body["error"]["field"], field, "{uri}");
        }
    }

    /// An installation admin passes the guard without a query; a body that is refused answers 400
    /// before any connection is used (a query would answer 500 here). Authorization comes first
    /// (2.10 step 7), then the body.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn create_organization_validates_after_the_guard_and_names_the_field() {
        let cases: [(&str, Option<&str>); 6] = [
            (r#"{"slug":"Bad Slug","name":"Acme"}"#, Some("slug")),
            (r#"{"slug":"acme","name":"   "}"#, Some("name")),
            (r#"{"slug":"acme","name":"a\u202eb"}"#, Some("name")),
            (r#"{"slug":"acme"}"#, Some("name")),
            (
                r#"{"slug":"acme","name":"Acme","organizationId":"x"}"#,
                Some("organizationId"),
            ),
            ("not json", None),
        ];
        for (body, field) in cases {
            let (status, got) = send("POST", "/api/v1/organizations", body).await;
            assert_eq!(status, 400, "{body}");
            assert_eq!(got["error"]["code"], "input.invalid", "{body}");
            assert_eq!(got["error"]["field"].as_str(), field, "{body}");
        }
    }
}
