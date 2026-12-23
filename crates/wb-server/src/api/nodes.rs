//! Node routes of WB-008 part A (docs/specs/WB-008-tasks.md 2.8): `createNodeEnrollment`,
//! `listNodes`, `getNode`. No SQL and no `tonic`: reads go to `wb-store`, the write to
//! `node_gateway::admin`.
//!
//! The order of the checks is: visible (else 404), permitted (else 403), then the rest. The scope of
//! a re-enrollment comes from the stored node row, never from the request.

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use axum::routing::{get, post};
use uuid::Uuid;
use wb_domain::ids::{NodeId, OrganizationId, UserId, WorkspaceId};
use wb_domain::values::NodeKind;

use crate::api::dto::{CreateNodeEnrollmentRequest, NodeDto, NodeEnrollmentDto, NodePage};
use crate::api::error::ApiError;
use crate::api::extract::{ApiBody, IdPath, PageQuery, encode_uuid_cursor, json_response, rfc3339};
use crate::api::guard;
use crate::api::router::Mount;
use crate::api::routes::Method;
use crate::api::state::{AppState, Caller};
use crate::node_gateway::admin;
use crate::policy::{Decision, ScopeRoles, decide_enrollment};

/// The audit action of `createNodeEnrollment`, also on its refusal.
const TOKEN_CREATED: &str = "node.token_created";

pub fn mounts() -> Vec<Mount> {
    vec![
        Mount {
            method: Method::Post,
            path: "/api/v1/node-enrollments",
            handler: post(create_enrollment),
        },
        Mount {
            method: Method::Get,
            path: "/api/v1/nodes",
            handler: get(list_nodes),
        },
        Mount {
            method: Method::Get,
            path: "/api/v1/nodes/{nodeId}",
            handler: get(get_node),
        },
    ]
}

/// `node.enroll_personal` or `node.enroll_shared` with `scope.read`, both decided by
/// `policy::decide_enrollment`; `guard::check` is not used (it refuses `node.enroll_personal`).
async fn create_enrollment(
    State(state): State<AppState>,
    caller: Caller,
    body: ApiBody,
) -> Result<Response, ApiError> {
    let req: CreateNodeEnrollmentRequest = body.parse()?;
    let asked: NodeKind = req
        .kind
        .parse()
        .map_err(|_| ApiError::invalid(Some("kind"), "kind must be personal or shared"))?;
    let conn = state.db.client().await?;

    let node = match req.reenroll_node_id {
        None => None,
        Some(id) => Some(
            wb_store::nodes::get_node_visible(&conn, caller.user_id, id.as_uuid())
                .await?
                .ok_or_else(ApiError::not_found)?,
        ),
    };
    let (organization_id, workspace_id) = match &node {
        Some(n) => (n.organization_id, n.workspace_id),
        None => (
            req.organization_id.as_uuid(),
            req.workspace_id.map(|w| w.as_uuid()),
        ),
    };
    let scope = workspace_id.map_or(
        wb_store::projects::ScopeRef::Organization(organization_id),
        wb_store::projects::ScopeRef::Workspace,
    );
    let chain = wb_store::projects::scope_chain(&conn, caller.user_id, scope)
        .await?
        // A workspace of another organization is as invisible as one that does not exist.
        .filter(|c| c.organization_id == organization_id)
        .ok_or_else(ApiError::not_found)?;
    drop(conn);

    let kind = node.as_ref().map_or(asked, |n| n.kind);
    let reenroll = node.as_ref().map(|n| wb_store::nodes::ReenrollNode {
        kind: n.kind,
        owner_user_id: n.owner_user_id,
    });
    let roles = ScopeRoles {
        org: chain.org_role,
        workspace: chain.workspace_role,
        project: None,
    };
    match decide_enrollment(
        caller.user_id,
        caller.is_installation_admin,
        &roles,
        kind,
        reenroll.as_ref(),
    ) {
        Decision::Allow => {}
        Decision::Hidden => return Err(ApiError::not_found()),
        Decision::Deny => {
            let target = node.as_ref().map(|n| n.id);
            guard::append_denied_on(&state, &caller, Some(&chain), TOKEN_CREATED, target).await?;
            return Err(ApiError::forbidden());
        }
    }

    // A re-enrollment names the node; the rest of the request must not contradict it.
    if let Some(n) = &node {
        let mismatch = if req.workspace_id.is_some() {
            Some("workspaceId")
        } else if req.organization_id.as_uuid() != n.organization_id {
            Some("organizationId")
        } else if asked != n.kind {
            Some("kind")
        } else {
            None
        };
        if let Some(field) = mismatch {
            return Err(ApiError::invalid(
                Some(field),
                "does not go with reenrollNodeId",
            ));
        }
    }

    let gateway = state
        .node
        .as_deref()
        .ok_or_else(|| ApiError::internal_logged("the node gateway is not running"))?;
    let new = admin::Enrollment {
        organization_id,
        workspace_id,
        kind,
        // The owner of a personal node is the caller: for a re-enrollment only the owner got here.
        owner_user_id: (kind == NodeKind::Personal).then_some(caller.user_id),
        reenroll_node_id: node.as_ref().map(|n| n.id),
    };
    let (token, expires_at) = admin::create_token(gateway, &caller, &new).await?;
    Ok(json_response(
        StatusCode::CREATED,
        &NodeEnrollmentDto {
            token,
            kind,
            organization_id: OrganizationId::from_uuid(new.organization_id),
            workspace_id: new.workspace_id.map(WorkspaceId::from_uuid),
            reenroll_node_id: new.reenroll_node_id.map(NodeId::from_uuid),
            expires_at: rfc3339(expires_at)?,
        },
    ))
}

fn node_dto(r: &wb_store::nodes::NodeRow) -> Result<NodeDto, ApiError> {
    let count = |n: i32| u32::try_from(n).map_err(|_| ApiError::internal_logged("negative count"));
    Ok(NodeDto {
        id: NodeId::from_uuid(r.id),
        organization_id: OrganizationId::from_uuid(r.organization_id),
        workspace_id: r.workspace_id.map(WorkspaceId::from_uuid),
        name: r.name.clone(),
        kind: r.kind,
        owner_user_id: r.owner_user_id.map(UserId::from_uuid),
        status: r.status,
        pubkey_sha256: r.pubkey_sha256.clone(),
        daemon_version: r.daemon_version.clone(),
        os: r.os.clone(),
        arch: r.arch.clone(),
        capacity_total: count(r.capacity_total)?,
        capacity_used: count(r.capacity_used)?,
        last_heartbeat_at: r.last_heartbeat_at.map(rfc3339).transpose()?,
        enrolled_at: r.enrolled_at.map(rfc3339).transpose()?,
        disabled_automatically: r.disabled_automatically,
    })
}

/// `node.read`: the query filters by membership (and ownership), so the list is the rule.
async fn list_nodes(
    State(state): State<AppState>,
    caller: Caller,
    uri: Uri,
) -> Result<Response, ApiError> {
    let page = PageQuery::from_uri(&uri)?;
    let after: Option<Uuid> = page.uuid_cursor()?;
    let conn = state.db.client().await?;
    let rows =
        wb_store::nodes::list_nodes_visible(&conn, caller.user_id, after, page.limit).await?;
    let next_cursor = page.next_cursor(&rows, |r| encode_uuid_cursor(r.id));
    let items = rows.iter().map(node_dto).collect::<Result<Vec<_>, _>>()?;
    Ok(json_response(
        StatusCode::OK,
        &NodePage { items, next_cursor },
    ))
}

async fn get_node(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([node_id]): IdPath<1>,
) -> Result<Response, ApiError> {
    let conn = state.db.client().await?;
    let row = wb_store::nodes::get_node_visible(&conn, caller.user_id, node_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(json_response(StatusCode::OK, &node_dto(&row)?))
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::Body;
    use axum::extract::Request;
    use axum::middleware::{self, Next};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use tower::ServiceExt;

    use super::*;
    use crate::api::state::testing::{body_json, config, request};
    use crate::node_gateway::testing::{TestDb, gateway};

    async fn app_state(db: &TestDb) -> AppState {
        let store = wb_store::Db::connect(&db.app_url, 2).await.unwrap();
        AppState::new(store, config("http://127.0.0.1:3000", None), 3000)
            .with_node(gateway(db).await)
    }

    /// The three routes behind a layer that stands for the session layer.
    async fn send(
        state: &AppState,
        caller: &Caller,
        method: &str,
        uri: &str,
        body: Value,
    ) -> (u16, Value) {
        let mut router = Router::new();
        for m in mounts() {
            router = router.route(m.path, m.handler);
        }
        let caller = caller.clone();
        let app = router
            .layer(middleware::from_fn(move |mut req: Request, next: Next| {
                req.extensions_mut().insert(caller.clone());
                next.run(req)
            }))
            .with_state(state.clone());
        let req = request(method, uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        (res.status().as_u16(), body_json(res).await)
    }

    async fn token(state: &AppState, caller: &Caller, body: Value) -> (u16, Value) {
        send(state, caller, "POST", "/api/v1/node-enrollments", body).await
    }

    fn body(kind: &str, org: Uuid) -> Value {
        json!({ "kind": kind, "organizationId": org })
    }

    /// 8A-05, 8A-06: the scope is checked before the kind, also for the installation admin.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_token_needs_a_visible_scope_first_404_and_then_the_kind_403() {
        let db = TestDb::create().await;
        let state = app_state(&db).await;
        let (org, _) = db.org_and_user("admin", false).await;
        let (_, outsider_admin) = db.org_and_user("admin", true).await;
        let (_, viewer) = db.org_and_user("viewer", false).await;
        for kind in ["personal", "shared"] {
            let (status, got) = token(&state, &outsider_admin, body(kind, org)).await;
            assert_eq!(status, 404, "{kind}: {}", got["error"]);
        }
        db.run(&format!(
            "INSERT INTO membership (id, user_id, organization_id, role)
             VALUES ('{}', '{}', '{org}', 'admin')",
            Uuid::now_v7(),
            viewer.user_id
        ))
        .await;
        let (status, got) = token(&state, &viewer, body("shared", org)).await;
        assert_eq!(status, 403, "{}", got["error"]);
        assert_eq!(got["error"]["code"], "auth.forbidden");
        assert_eq!(db.count("SELECT count(*) FROM enrollment_token").await, 0);
        assert_eq!(
            db.count(
                "SELECT count(*) FROM audit_record
                 WHERE action = 'node.token_created' AND outcome = 'denied'"
            )
            .await,
            1
        );

        assert!(
            state
                .metrics
                .render()
                .contains("wb_authz_denied_total{action=\"node.token_created\"} 1\n")
        );

        let (status, got) = token(&state, &viewer, body("personal", org)).await;
        assert_eq!(status, 201, "{}", got["error"]);
        assert!(got["token"].as_str().unwrap().starts_with("wbenroll1."));
        assert_eq!(got["workspaceId"], Value::Null);
        // 8A-03, 8A-04: only the hash of the secret, and no part of it in the audit record.
        let secret = got["token"].as_str().unwrap().rsplit('.').next().unwrap();
        let row = db
            .sql()
            .await
            .query_one(
                "SELECT token_hash, owner_user_id, expires_at - created_at = interval '1 hour',
                        (SELECT string_agg(a.details::text, '') FROM audit_record a)
                 FROM enrollment_token",
                &[],
            )
            .await
            .unwrap();
        let hash: String = Sha256::digest(secret.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(row.get::<_, String>(0), hash);
        assert_eq!(row.get::<_, Uuid>(1), viewer.user_id);
        assert!(row.get::<_, bool>(2));
        assert!(!row.get::<_, String>(3).contains(secret));
        drop(state);
        db.drop_database().await;
    }

    /// 8A-07, 8A-25, 8A-26: a node is seen by its organization; its re-enrollment is for its owner
    /// only, and the owner needs `scope.read` on the scope stored in the node row.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn re_enrollment_and_reads_follow_the_stored_node() {
        let db = TestDb::create().await;
        let state = app_state(&db).await;
        let (org, owner) = db.org_and_user("viewer", false).await;
        let (other_org, stranger) = db.org_and_user("viewer", false).await;
        let (_, colleague) = db.org_and_user("admin", true).await;
        db.run(&format!(
            "INSERT INTO membership (id, user_id, organization_id, role)
             VALUES ('{}', '{}', '{org}', 'admin')",
            Uuid::now_v7(),
            colleague.user_id
        ))
        .await;
        let node = Uuid::now_v7();
        db.run(&format!(
            "INSERT INTO execution_node (id, organization_id, name, kind, owner_user_id)
             VALUES ('{node}', '{org}', 'mac', 'personal', '{}')",
            owner.user_id
        ))
        .await;
        let again = json!({ "kind": "personal", "organizationId": org, "reenrollNodeId": node });

        let (status, _) = token(&state, &stranger, again.clone()).await;
        assert_eq!(status, 404, "not visible");
        let (status, _) = token(&state, &colleague, again.clone()).await;
        assert_eq!(status, 403, "visible, not the owner");
        assert_eq!(
            db.count(&format!(
                "SELECT count(*) FROM audit_record
                 WHERE outcome = 'denied' AND target_type = 'execution_node' AND target_id = '{node}'"
            ))
            .await,
            1,
            "the refusal names the node"
        );
        // A body that contradicts the node says nothing to who may not act on it: still 404 and
        // 403. Only the owner learns which field is wrong.
        for (bad, field) in [
            (json!({ "workspaceId": Uuid::now_v7() }), "workspaceId"),
            (json!({ "organizationId": other_org }), "organizationId"),
            (json!({ "kind": "shared" }), "kind"),
        ] {
            let mut request = again.clone();
            for (k, v) in bad.as_object().unwrap() {
                request[k] = v.clone();
            }
            let (status, _) = token(&state, &stranger, request.clone()).await;
            assert_eq!(status, 404, "{field}");
            let (status, _) = token(&state, &colleague, request.clone()).await;
            assert_eq!(status, 403, "{field}");
            let (status, got) = token(&state, &owner, request).await;
            assert_eq!((status, got["error"]["field"].as_str()), (400, Some(field)));
        }
        let (status, got) = token(&state, &owner, again.clone()).await;
        assert_eq!(status, 201, "{}", got["error"]);
        assert_eq!(got["reenrollNodeId"], node.to_string());

        let one = format!("/api/v1/nodes/{node}");
        let (status, got) = send(&state, &colleague, "GET", &one, Value::Null).await;
        assert_eq!((status, got["name"].as_str()), (200, Some("mac")));
        assert!(got.get("certSerial").is_none() && got["disabledAutomatically"] == false);
        let (status, _) = send(&state, &stranger, "GET", &one, Value::Null).await;
        assert_eq!(status, 404);
        let (status, got) = send(&state, &stranger, "GET", "/api/v1/nodes", Value::Null).await;
        assert_eq!((status, got["items"].as_array().unwrap().len()), (200, 0));
        let (_, got) = send(
            &state,
            &colleague,
            "GET",
            "/api/v1/nodes?limit=1",
            Value::Null,
        )
        .await;
        assert_eq!(got["items"].as_array().unwrap().len(), 1);
        assert!(got["nextCursor"].is_string());

        // The owner leaves the organization: still sees their machine, and cannot renew its trust.
        db.run(&format!(
            "DELETE FROM membership WHERE user_id = '{}'",
            owner.user_id
        ))
        .await;
        let (status, _) = send(&state, &owner, "GET", &one, Value::Null).await;
        assert_eq!(status, 200);
        let (status, _) = token(&state, &owner, again).await;
        assert_eq!(status, 404);
        drop(state);
        db.drop_database().await;
    }
}
