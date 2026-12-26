//! Node routes of WB-008 (docs/specs/WB-008-tasks.md 2.8): `createNodeEnrollment`, `listNodes`,
//! `getNode`, `activateNode`, `disableNode`, `enableNode`, `setNodeRootfulRuntime`. No SQL and no `tonic`: reads go to
//! `wb-store`, the writes to `node_gateway::admin`.
//!
//! The order of the checks is: visible (else 404), permitted (else 403), then the rest. The scope of
//! a re-enrollment comes from the stored node row, never from the request.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use uuid::Uuid;
use wb_domain::ids::{NodeId, OrganizationId, UserId, WorkspaceId};
use wb_domain::values::NodeKind;

use crate::api::dto::{
    ActivateNodeRequest, CreateNodeEnrollmentRequest, NodeDto, NodeEnrollmentDto, NodePage,
    SetNodeRootfulRuntimeRequest,
};
use crate::api::error::ApiError;
use crate::api::extract::{ApiBody, IdPath, PageQuery, encode_uuid_cursor, json_response, rfc3339};
use crate::api::guard;
use crate::api::router::Mount;
use crate::api::routes::{Method, Permission};
use crate::api::state::{AppState, Caller};
use crate::node_gateway::{Gateway, admin};
use crate::policy::{Decision, ScopeRoles, decide, decide_enrollment};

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
        Mount {
            method: Method::Post,
            path: "/api/v1/nodes/{nodeId}/activate",
            handler: post(activate_node),
        },
        Mount {
            method: Method::Post,
            path: "/api/v1/nodes/{nodeId}/disable",
            handler: post(disable_node),
        },
        Mount {
            method: Method::Post,
            path: "/api/v1/nodes/{nodeId}/enable",
            handler: post(enable_node),
        },
        Mount {
            method: Method::Put,
            path: "/api/v1/nodes/{nodeId}/rootful-runtime",
            handler: put(set_rootful_runtime),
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

    let gateway = gateway(&state)?;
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

fn gateway(state: &AppState) -> Result<&Arc<Gateway>, ApiError> {
    state
        .node
        .as_ref()
        .ok_or_else(|| ApiError::internal_logged("the node gateway is not running"))
}

/// A node the caller sees, and what they may do with it, from its stored row and scope.
struct Seen {
    node_id: Uuid,
    chain: Option<wb_store::projects::ScopeChain>,
    is_owner: bool,
    /// The caller holds `node.revoke` on the scope of the node.
    can_revoke: bool,
}

/// 404 for a node the caller cannot see. `guard::check` is not used: it answers 404 to the owner of
/// a personal node without a membership.
async fn seen_node(state: &AppState, caller: &Caller, node_id: Uuid) -> Result<Seen, ApiError> {
    let conn = state.db.client().await?;
    let node = wb_store::nodes::get_node_visible(&conn, caller.user_id, node_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let scope = node.workspace_id.map_or(
        wb_store::projects::ScopeRef::Organization(node.organization_id),
        wb_store::projects::ScopeRef::Workspace,
    );
    let chain = wb_store::projects::scope_chain(&conn, caller.user_id, scope).await?;
    let roles = chain.as_ref().map(|c| ScopeRoles {
        org: c.org_role,
        workspace: c.workspace_role,
        project: None,
    });
    let can_revoke = decide(
        Permission::NodeRevoke,
        caller.is_installation_admin,
        roles.as_ref(),
    ) == Decision::Allow;
    Ok(Seen {
        node_id,
        chain,
        is_owner: node.kind == NodeKind::Personal && node.owner_user_id == Some(caller.user_id),
        can_revoke,
    })
}

/// The 403 of a write on a node the caller sees, with its `denied` record.
async fn denied(state: &AppState, caller: &Caller, seen: &Seen, action: &'static str) -> ApiError {
    let chain = seen.chain.as_ref();
    match guard::append_denied_on(state, caller, chain, action, Some(seen.node_id)).await {
        Ok(()) => ApiError::forbidden(),
        Err(e) => e,
    }
}

/// `node.enroll_shared` (an installation permission). The body is read after it.
async fn activate_node(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([node_id]): IdPath<1>,
    body: ApiBody,
) -> Result<Response, ApiError> {
    let seen = seen_node(&state, &caller, node_id).await?;
    let may = decide(
        Permission::NodeEnrollShared,
        caller.is_installation_admin,
        None,
    );
    if may != Decision::Allow {
        return Err(denied(&state, &caller, &seen, "node.activated").await);
    }
    let req: ActivateNodeRequest = body.parse()?;
    let hash = req.pubkey_sha256;
    if hash.len() != 64 || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(ApiError::invalid(
            Some("pubkeySha256"),
            "pubkeySha256 must be 64 lower-case hex characters",
        ));
    }
    match admin::activate(gateway(&state)?, &caller, node_id, &hash).await? {
        admin::ActivateOutcome::Activated(node) => {
            Ok(json_response(StatusCode::OK, &node_dto(&node)?))
        }
        admin::ActivateOutcome::Conflict => Err(ApiError::node_conflict()),
        admin::ActivateOutcome::NotPermitted => {
            Err(denied(&state, &caller, &seen, "node.activated").await)
        }
    }
}

/// The owner of a personal node, or `node.revoke`.
async fn disable_node(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([node_id]): IdPath<1>,
) -> Result<Response, ApiError> {
    let seen = seen_node(&state, &caller, node_id).await?;
    if !(seen.is_owner || seen.can_revoke) {
        return Err(denied(&state, &caller, &seen, "node.disabled").await);
    }
    let gw = gateway(&state)?.clone();
    let node = admin::disable(gw, caller, node_id, seen.can_revoke)
        .await?
        .ok_or_else(ApiError::node_conflict)?;
    Ok(json_response(StatusCode::OK, &node_dto(&node)?))
}

/// `node.revoke`, or the owner of a node they disabled themselves: the store decides the second part
/// again on the locked row.
async fn enable_node(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([node_id]): IdPath<1>,
) -> Result<Response, ApiError> {
    let seen = seen_node(&state, &caller, node_id).await?;
    if !(seen.is_owner || seen.can_revoke) {
        return Err(denied(&state, &caller, &seen, "node.enabled").await);
    }
    match admin::enable(gateway(&state)?, &caller, node_id).await? {
        wb_store::nodes::EnableOutcome::Enabled(node) => {
            Ok(json_response(StatusCode::OK, &node_dto(&node)?))
        }
        wb_store::nodes::EnableOutcome::NotDisabled => Err(ApiError::node_conflict()),
        wb_store::nodes::EnableOutcome::ReenrollRequired => Err(ApiError::reenroll_required()),
        wb_store::nodes::EnableOutcome::NotPermitted => {
            Err(denied(&state, &caller, &seen, "node.enabled").await)
        }
    }
}

/// The audit action of every refusal of `setNodeRootfulRuntime`. The permission is decided before the
/// body is read, so the server does not know yet which of the two names was asked (08 section 12).
const ROOTFUL_REFUSED: &str = "node.rootful_runtime_accepted";

/// `node.enroll_shared` (an installation permission), for a `shared` or a `personal` node. Order:
/// not visible 404, not permitted 403 with its `denied` record, then the body. Setting needs the
/// stored capability `isolation/container` with `rootless = false` (else 409); removing never does.
async fn set_rootful_runtime(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([node_id]): IdPath<1>,
    body: ApiBody,
) -> Result<Response, ApiError> {
    let seen = seen_node(&state, &caller, node_id).await?;
    let may = decide(
        Permission::NodeEnrollShared,
        caller.is_installation_admin,
        None,
    );
    if may != Decision::Allow {
        return Err(denied(&state, &caller, &seen, ROOTFUL_REFUSED).await);
    }
    let req: SetNodeRootfulRuntimeRequest = body.parse()?;
    match admin::set_rootful(gateway(&state)?, &caller, node_id, req.accepted).await? {
        admin::RootfulOutcome::Changed | admin::RootfulOutcome::Unchanged => {
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        admin::RootfulOutcome::Conflict => Err(ApiError::node_conflict()),
        admin::RootfulOutcome::NotPermitted => {
            Err(denied(&state, &caller, &seen, ROOTFUL_REFUSED).await)
        }
    }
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
        let status = res.status().as_u16();
        // A 204 has no body.
        if status == 204 {
            return (status, Value::Null);
        }
        (status, body_json(res).await)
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

    /// A node of `org` with its stream, as an enrollment leaves it.
    async fn node_row(db: &TestDb, org: Uuid, kind: &str, owner: Option<Uuid>) -> Uuid {
        let node = Uuid::now_v7();
        let owner = owner.map_or_else(|| "NULL".to_owned(), |o| format!("'{o}'"));
        let status = if kind == "shared" {
            "pending"
        } else {
            "online"
        };
        db.run(&format!(
            "INSERT INTO execution_node
               (id, organization_id, name, kind, owner_user_id, status, pubkey_sha256, enrolled_at)
             VALUES ('{node}', '{org}', 'n', '{kind}', {owner}, '{status}', '{KEY}', now())"
        ))
        .await;
        db.run(&format!(
            "INSERT INTO event_stream (stream_id, kind, organization_id, node_id)
             VALUES ('{node}', 'node', '{org}', '{node}')"
        ))
        .await;
        node
    }

    async fn join(db: &TestDb, user: &Caller, org: Uuid, role: &str) {
        db.run(&format!(
            "INSERT INTO membership (id, user_id, organization_id, role)
             VALUES ('{}', '{}', '{org}', '{role}')",
            Uuid::now_v7(),
            user.user_id
        ))
        .await;
    }

    const KEY: &str = "ab00000000000000000000000000000000000000000000000000000000000000";

    async fn post_node(
        state: &AppState,
        caller: &Caller,
        node: Uuid,
        action: &str,
        body: Value,
    ) -> (u16, Value) {
        let uri = format!("/api/v1/nodes/{node}/{action}");
        send(state, caller, "POST", &uri, body).await
    }

    /// The events of the stream of `node`, and its audit records with their outcome, oldest first.
    async fn history(db: &TestDb, node: Uuid) -> (String, String) {
        let row = db
            .sql()
            .await
            .query_one(
                "SELECT
                   (SELECT coalesce(string_agg(event_type || coalesce(' ' || (payload->>'reason'), ''),
                                               ',' ORDER BY seq), '')
                      FROM platform_event WHERE stream_id = $1),
                   (SELECT coalesce(string_agg(action || ' ' || outcome, ',' ORDER BY chain_seq), '')
                      FROM audit_record WHERE target_id = $1::text)",
                &[&node],
            )
            .await
            .unwrap();
        (row.get(0), row.get(1))
    }

    fn code(answer: &(u16, Value)) -> (u16, &str) {
        (answer.0, answer.1["error"]["code"].as_str().unwrap_or(""))
    }

    /// 8C-01 to 8C-05.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn activate_needs_the_installation_admin_and_the_compared_key() {
        let db = TestDb::create().await;
        let state = app_state(&db).await;
        let (org, viewer) = db.org_and_user("viewer", false).await;
        let (_, admin) = db.org_and_user("viewer", true).await;
        join(&db, &admin, org, "viewer").await;
        let (_, stranger) = db.org_and_user("admin", false).await;
        let node = node_row(&db, org, "shared", None).await;
        let right = json!({ "pubkeySha256": KEY });
        let activate = async |who: &Caller, body: &Value| {
            post_node(&state, who, node, "activate", body.clone()).await
        };

        assert_eq!(activate(&stranger, &right).await.0, 404);
        // The permission comes before the body.
        assert_eq!(activate(&viewer, &json!({})).await.0, 403);
        for bad in [json!({}), json!({ "pubkeySha256": KEY.to_uppercase() })] {
            assert_eq!(activate(&admin, &bad).await.0, 400, "{bad}");
        }
        let (status, got) = activate(&admin, &json!({ "pubkeySha256": "ab" })).await;
        assert_eq!(
            (status, got["error"]["field"].as_str()),
            (400, Some("pubkeySha256"))
        );
        let other = json!({ "pubkeySha256": KEY.replace('a', "c") });
        assert_eq!(
            code(&activate(&admin, &other).await),
            (409, "conflict.concurrent_change")
        );
        let (status, got) = activate(&admin, &right).await;
        assert_eq!((status, got["status"].as_str()), (200, Some("online")));
        assert_eq!(activate(&admin, &right).await.0, 409, "twice");
        assert_eq!(
            history(&db, node).await,
            (
                String::new(),
                "node.activated denied,node.activated success".to_owned()
            )
        );
        drop(state);
        db.drop_database().await;
    }

    /// 8C-04, 8C-05, 8C-07, 8C-10, 8C-11 and 8C-27, 8C-28.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn disable_and_enable_follow_the_owner_node_revoke_and_who_disabled() {
        let db = TestDb::create().await;
        let state = app_state(&db).await;
        let (org, owner) = db.org_and_user("viewer", false).await;
        let (_, admin) = db.org_and_user("viewer", false).await;
        join(&db, &admin, org, "admin").await;
        let (_, viewer) = db.org_and_user("viewer", false).await;
        join(&db, &viewer, org, "viewer").await;
        let (_, stranger) = db.org_and_user("admin", true).await;
        let node = node_row(&db, org, "personal", Some(owner.user_id)).await;
        let call = async |who: &Caller, node: Uuid, action: &str| {
            post_node(&state, who, node, action, Value::Null).await
        };

        for action in ["disable", "enable"] {
            assert_eq!(call(&stranger, node, action).await.0, 404, "{action}");
            assert_eq!(call(&viewer, node, action).await.0, 403, "{action}");
        }
        assert_eq!(
            code(&call(&admin, node, "enable").await),
            (409, "conflict.concurrent_change")
        );
        // The owner, also without a membership.
        db.run(&format!(
            "DELETE FROM membership WHERE user_id = '{}'",
            owner.user_id
        ))
        .await;
        let (status, got) = call(&owner, node, "disable").await;
        assert_eq!(
            (
                status,
                got["status"].as_str(),
                got["disabledAutomatically"].as_bool()
            ),
            (200, Some("disabled"), Some(false))
        );
        assert_eq!(call(&owner, node, "disable").await.0, 409);
        let (status, got) = call(&owner, node, "enable").await;
        assert_eq!((status, got["status"].as_str()), (200, Some("online")));
        // T-15: the administrator takes the disable of the owner over, without a second event.
        assert_eq!(call(&owner, node, "disable").await.0, 200);
        assert_eq!(call(&admin, node, "disable").await.0, 200);
        assert_eq!(call(&admin, node, "disable").await.0, 409);
        assert_eq!(call(&owner, node, "enable").await.0, 403);
        assert_eq!(call(&admin, node, "enable").await.0, 200);
        let (events, records) = history(&db, node).await;
        assert_eq!(
            events,
            "NODE_UNAVAILABLE disabled,NODE_AVAILABLE,NODE_UNAVAILABLE disabled,NODE_AVAILABLE"
        );
        assert_eq!(
            records,
            "node.disabled denied,node.enabled denied,node.disabled success,node.enabled success,\
             node.disabled success,node.disabled success,node.enabled denied,node.enabled success"
        );

        // Disabled by the system: not before a new enrollment.
        db.run(&format!(
            "UPDATE execution_node SET status = 'disabled', disabled_at = now() WHERE id = '{node}'"
        ))
        .await;
        assert_eq!(call(&owner, node, "enable").await.0, 403);
        assert_eq!(call(&owner, node, "disable").await.0, 409);
        let (status, got) = call(&admin, node, "enable").await;
        assert_eq!(
            (status, got["error"]["code"].as_str()),
            (409, Some("conflict.reenroll_required"))
        );
        db.run(&format!(
            "UPDATE execution_node SET enrolled_at = now() + interval '1 second' WHERE id = '{node}'"
        ))
        .await;
        assert_eq!(call(&admin, node, "enable").await.0, 200);

        // A shared node waits for its activation again, and its stream says nothing.
        let shared = node_row(&db, org, "shared", None).await;
        assert_eq!(call(&admin, shared, "disable").await.0, 200);
        let (status, got) = call(&admin, shared, "enable").await;
        assert_eq!((status, got["status"].as_str()), (200, Some("pending")));
        assert_eq!(history(&db, shared).await.0, "NODE_UNAVAILABLE disabled");
        drop(state);
        db.drop_database().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_disable_requests_at_once_write_one_event() {
        let db = TestDb::create().await;
        let state = app_state(&db).await;
        let (org, admin) = db.org_and_user("admin", false).await;
        let node = node_row(&db, org, "shared", None).await;
        let call = || post_node(&state, &admin, node, "disable", Value::Null);
        let (one, two) = tokio::join!(call(), call());
        let mut statuses = [one.0, two.0];
        statuses.sort_unstable();
        assert_eq!(statuses, [200, 409]);
        let (events, records) = history(&db, node).await;
        assert_eq!(events, "NODE_UNAVAILABLE disabled");
        assert_eq!(records, "node.disabled success");
        drop(state);
        db.drop_database().await;
    }

    const ACCEPTED: &str = "node.rootful_runtime_accepted";
    const REVOKED: &str = "node.rootful_runtime_revoked";

    async fn put_rootful(state: &AppState, who: &Caller, node: Uuid, body: Value) -> (u16, Value) {
        let uri = format!("/api/v1/nodes/{node}/rootful-runtime");
        send(state, who, "PUT", &uri, body).await
    }

    /// Whether `rootful_accepted_at` and `rootful_accepted_by` are set, and the second one.
    async fn rootful_columns(db: &TestDb, node: Uuid) -> (bool, Option<Uuid>) {
        let row = db
            .sql()
            .await
            .query_one(
                "SELECT rootful_accepted_at IS NOT NULL, rootful_accepted_by
                 FROM execution_node WHERE id = $1",
                &[&node],
            )
            .await
            .unwrap();
        (row.get(0), row.get(1))
    }

    async fn capability(db: &TestDb, node: Uuid, key: &str, value: Value) {
        db.sql()
            .await
            .execute(
                "INSERT INTO node_capability (node_id, key, value) VALUES ($1, $2, $3)
                 ON CONFLICT (node_id, key) DO UPDATE SET value = EXCLUDED.value",
                &[&node, &key, &value],
            )
            .await
            .unwrap();
    }

    /// 12B-04, 12B-05, 12B-22: not visible 404, not permitted 403 with a `denied` record, and only
    /// then the body. Every refusal carries the name of the accept action, whatever was asked.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn rootful_runtime_is_404_when_not_visible_403_when_not_permitted_and_only_then_the_body()
    {
        let db = TestDb::create().await;
        let state = app_state(&db).await;
        let (org, _) = db.org_and_user("viewer", false).await;
        let (_, admin) = db.org_and_user("viewer", true).await;
        join(&db, &admin, org, "viewer").await;
        let (_, stranger) = db.org_and_user("admin", false).await;
        // An installation admin who is no member of the organization does not see the node either.
        let (_, outsider_admin) = db.org_and_user("viewer", true).await;

        for (kind, personal) in [("shared", false), ("personal", true)] {
            // A 403 is audited once per (caller, action) window (08 section 2, D-2), so each kind gets callers of its own: one record each.
            let (_, viewer) = db.org_and_user("viewer", false).await;
            join(&db, &viewer, org, "viewer").await;
            let (_, org_admin) = db.org_and_user("admin", false).await;
            join(&db, &org_admin, org, "admin").await;
            let (_, owner) = db.org_and_user("viewer", false).await;
            join(&db, &owner, org, "viewer").await;
            let node = node_row(&db, org, kind, personal.then_some(owner.user_id)).await;
            capability(
                &db,
                node,
                "isolation/container",
                json!({ "rootless": false }),
            )
            .await;
            let on = json!({ "accepted": true });
            for who in [&stranger, &outsider_admin] {
                for body in [on.clone(), json!({}), json!("not an object")] {
                    let got = put_rootful(&state, who, node, body).await;
                    assert_eq!(got.0, 404, "{kind}: not visible");
                }
            }
            assert_eq!(
                history(&db, node).await.1,
                "",
                "{kind}: a 404 leaves no record"
            );
            // Visible, without the installation right: 403 before the body is read. Also the owner
            // of a personal node, and an organization admin.
            for (i, caller) in [&viewer, &org_admin, &owner].into_iter().enumerate() {
                for body in [on.clone(), json!({}), json!({ "accepted": false })] {
                    let got = put_rootful(&state, caller, node, body).await;
                    assert_eq!(code(&got), (403, "auth.forbidden"), "{kind} caller {i}");
                }
            }
            let denied = format!("{ACCEPTED} denied");
            assert_eq!(
                history(&db, node).await.1,
                [denied.as_str(); 3].join(","),
                "{kind}: one record per caller, named for the accept action whatever was asked"
            );
            assert_eq!(rootful_columns(&db, node).await, (false, None), "{kind}");

            // The administrator gets to the body: 400 for each bad one, nothing stored.
            for bad in [
                json!({}),
                json!({ "accepted": "yes" }),
                json!({ "accepted": null }),
                json!({ "accepted": true, "extra": 1 }),
                // Not an object: serde alone would read `[true]` as the struct.
                json!([true]),
                json!(true),
                json!(1),
                json!("accepted"),
                json!(null),
            ] {
                let got = put_rootful(&state, &admin, node, bad.clone()).await;
                assert_eq!(got.0, 400, "{kind}: {bad}");
            }
            assert_eq!(rootful_columns(&db, node).await, (false, None), "{kind}");
            assert_eq!(
                history(&db, node).await.1.matches("denied").count(),
                3,
                "{kind}: no new record for a bad body"
            );
        }
        // Every 403 counts, also the ones inside the window of the record: 3 callers, 3 bodies,
        // 2 nodes.
        assert!(state.metrics.render().contains(&format!(
            "wb_authz_denied_total{{action=\"{ACCEPTED}\"}} 18\n"
        )));
        drop(state);
        db.drop_database().await;
    }

    /// 12B-03, 12B-20: accepting needs the stored capability with `rootless = false`; removing never
    /// does; a repeat is a 204 that writes nothing; each change has one record that names the node
    /// and the administrator.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn rootful_runtime_is_accepted_only_with_the_capability_and_a_repeat_writes_nothing() {
        let db = TestDb::create().await;
        let state = app_state(&db).await;
        let (org, admin) = db.org_and_user("viewer", true).await;
        let (_, other_admin) = db.org_and_user("viewer", true).await;
        // `admin` is a member of `org` already; the second one joins it, so both see the node.
        join(&db, &other_admin, org, "viewer").await;
        let (_, owner) = db.org_and_user("viewer", false).await;
        let on = json!({ "accepted": true });
        let off = json!({ "accepted": false });

        for (kind, owner_id) in [("shared", None), ("personal", Some(owner.user_id))] {
            let node = node_row(&db, org, kind, owner_id).await;
            let who = &admin;
            let records = async || history(&db, node).await.1;

            // No capability at all, another key, another value, no `rootless` key: 409 each time.
            assert_eq!(
                code(&put_rootful(&state, who, node, on.clone()).await),
                (409, "conflict.concurrent_change"),
                "{kind}"
            );
            for (key, value) in [
                ("isolation/process", json!({ "rootless": false })),
                ("isolation/container", json!({ "rootless": true })),
                ("isolation/container", json!({ "runtime": "docker" })),
                ("isolation/container", json!({ "rootless": "false" })),
            ] {
                capability(&db, node, key, value.clone()).await;
                let got = put_rootful(&state, who, node, on.clone()).await;
                assert_eq!(got.0, 409, "{kind}: {key} {value}");
                assert_eq!(rootful_columns(&db, node).await, (false, None), "{kind}");
            }
            assert_eq!(records().await, "", "{kind}: a 409 stores nothing");
            // Removing what is not set: allowed, nothing written.
            assert_eq!(
                put_rootful(&state, who, node, off.clone()).await.0,
                204,
                "{kind}"
            );
            assert_eq!(records().await, "", "{kind}");

            capability(
                &db,
                node,
                "isolation/container",
                json!({ "rootless": false, "runtime": "docker" }),
            )
            .await;
            assert_eq!(
                put_rootful(&state, who, node, on.clone()).await.0,
                204,
                "{kind}"
            );
            assert_eq!(
                rootful_columns(&db, node).await,
                (true, Some(who.user_id)),
                "{kind}"
            );
            assert_eq!(records().await, format!("{ACCEPTED} success"), "{kind}");
            let record = db
                .sql()
                .await
                .query_one(
                    "SELECT actor_type, actor_id, target_type, target_id, details->>'kind'
                     FROM audit_record WHERE action = $1 AND target_id = $2",
                    &[&ACCEPTED, &node.to_string()],
                )
                .await
                .unwrap();
            assert_eq!(record.get::<_, String>(0), "user");
            assert_eq!(record.get::<_, Uuid>(1), who.user_id);
            assert_eq!(
                (record.get::<_, String>(2), record.get::<_, String>(3)),
                ("execution_node".to_owned(), node.to_string())
            );
            assert_eq!(record.get::<_, String>(4), kind);

            // The same request again, also from another administrator: nothing is written, the
            // first acceptance stays as it was.
            let before = db
                .sql()
                .await
                .query_one(
                    "SELECT rootful_accepted_at FROM execution_node WHERE id = $1",
                    &[&node],
                )
                .await
                .unwrap()
                .get::<_, time::OffsetDateTime>(0);
            for caller in [who, &other_admin] {
                assert_eq!(
                    put_rootful(&state, caller, node, on.clone()).await.0,
                    204,
                    "{kind}"
                );
            }
            let after = db
                .sql()
                .await
                .query_one(
                    "SELECT rootful_accepted_at FROM execution_node WHERE id = $1",
                    &[&node],
                )
                .await
                .unwrap()
                .get::<_, time::OffsetDateTime>(0);
            assert_eq!(before, after, "{kind}");
            assert_eq!(
                rootful_columns(&db, node).await,
                (true, Some(who.user_id)),
                "{kind}"
            );
            assert_eq!(
                records().await,
                format!("{ACCEPTED} success"),
                "{kind}: no second record"
            );

            // The capability is gone (or says rootless): a new accept is a 409, a removal is allowed.
            db.run(&format!(
                "DELETE FROM node_capability WHERE node_id = '{node}'"
            ))
            .await;
            assert_eq!(
                put_rootful(&state, who, node, on.clone()).await.0,
                409,
                "{kind}"
            );
            assert_eq!(
                rootful_columns(&db, node).await,
                (true, Some(who.user_id)),
                "{kind}"
            );
            assert_eq!(
                put_rootful(&state, &other_admin, node, off.clone()).await.0,
                204,
                "{kind}"
            );
            assert_eq!(rootful_columns(&db, node).await, (false, None), "{kind}");
            let revoked = format!("{ACCEPTED} success,{REVOKED} success");
            assert_eq!(records().await, revoked, "{kind}");
            assert_eq!(
                put_rootful(&state, who, node, off.clone()).await.0,
                204,
                "{kind}"
            );
            assert_eq!(records().await, revoked, "{kind}: no second record");
            assert_eq!(history(&db, node).await.0, "", "{kind}: no event");
        }
        drop(state);
        db.drop_database().await;
    }
}
