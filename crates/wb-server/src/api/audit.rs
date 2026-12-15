//! `GET /api/v1/audit-records` (docs/specs/WB-003-tasks.md 2.15). Newest first by `chain_seq`. The
//! read and its own `audit.read` record share one transaction (2.11), so a failed append answers
//! 500 and a read that was not recorded is never returned.

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use axum::routing::get;
use serde_json::json;
use time::format_description::well_known::Rfc3339;
use wb_domain::entity::{ActorType, AuditOutcome};
use wb_domain::ids::{AuditRecordId, OrganizationId};
use wb_store::audit::{AuditRow, NewAudit};

use crate::api::dto::{AuditRecordDto, AuditRecordPage};
use crate::api::error::ApiError;
use crate::api::extract::{PageQuery, encode_seq_cursor, json_response};
use crate::api::guard::{self, Target};
use crate::api::router::Mount;
use crate::api::routes::{Method, Permission};
use crate::api::state::{AppState, Caller};

pub fn mounts() -> Vec<Mount> {
    vec![Mount {
        method: Method::Get,
        path: "/api/v1/audit-records",
        handler: get(list_audit_records),
    }]
}

/// The stored record without its hashes (not exposed at M1). A value that cannot be shown (a
/// negative `chain_seq`, a time outside RFC 3339) is a stored-data fault: 500, not a wrong body.
fn audit_dto(r: &AuditRow) -> Result<AuditRecordDto, ApiError> {
    let fault = |what: &'static str| {
        tracing::error!(
            kind = "handler_error",
            what,
            "audit record not representable"
        );
        ApiError::internal()
    };
    Ok(AuditRecordDto {
        id: AuditRecordId::from_uuid(r.id),
        chain_seq: u64::try_from(r.chain_seq).map_err(|_| fault("chain_seq below 0"))?,
        organization_id: r.organization_id.map(OrganizationId::from_uuid),
        occurred_at: r
            .occurred_at
            .format(&Rfc3339)
            .map_err(|_| fault("occurred_at not formattable"))?,
        actor_type: r.actor_type,
        actor_id: r.actor_id,
        action: r.action.clone(),
        target_type: r.target_type.clone(),
        target_id: r.target_id.clone(),
        outcome: r.outcome,
        correlation_id: r.correlation_id,
        details: r.details.clone(),
        client_ip: r.client_ip.map(|a| a.to_string()),
    })
}

async fn list_audit_records(
    State(state): State<AppState>,
    caller: Caller,
    uri: Uri,
) -> Result<Response, ApiError> {
    // A read: a refusal is not audited (`deny_action` None).
    guard::check(
        &state,
        &caller,
        Permission::AuditRead,
        Target::Installation,
        None,
    )
    .await?;
    let page = PageQuery::from_uri(&uri)?;
    let before_seq = page.seq_cursor()?;
    let mut conn = state.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    let rows = wb_store::audit::list_audit(&tx, before_seq, page.limit).await?;
    // The last statement of the transaction (the audit lock is held until commit).
    wb_store::audit::append(
        &tx,
        &NewAudit {
            organization_id: None,
            actor_type: ActorType::User,
            actor_id: Some(caller.user_id),
            action: "audit.read",
            target_type: "audit_record",
            target_id: None,
            outcome: AuditOutcome::Success,
            correlation_id: caller.request_id,
            details: json!({ "limit": page.limit }),
            client_ip: caller.client_ip,
        },
    )
    .await?;
    wb_store::db::commit(tx).await?;
    let next_cursor = page.next_cursor(&rows, |r| encode_seq_cursor(r.chain_seq));
    let items = rows.iter().map(audit_dto).collect::<Result<Vec<_>, _>>()?;
    Ok(json_response(
        StatusCode::OK,
        &AuditRecordPage { items, next_cursor },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::routes::ROUTES;
    use crate::api::state::testing::{body_json, empty, request, state};
    use axum::Router;
    use axum::extract::Request;
    use axum::middleware::{self, Next};
    use time::OffsetDateTime;
    use tower::ServiceExt;
    use uuid::Uuid;

    fn row() -> AuditRow {
        AuditRow {
            id: Uuid::from_u128(1),
            chain_seq: 7,
            organization_id: None,
            occurred_at: OffsetDateTime::UNIX_EPOCH,
            actor_type: ActorType::User,
            actor_id: Some(Uuid::from_u128(2)),
            action: "user.created".into(),
            target_type: "app_user".into(),
            target_id: Some("t".into()),
            outcome: AuditOutcome::Success,
            correlation_id: None,
            details: json!({ "isInstallationAdmin": false }),
            client_ip: Some("127.0.0.1".parse().unwrap()),
            prev_hash: vec![1; 32],
            hash: vec![2; 32],
        }
    }

    #[test]
    fn dto_carries_the_record_and_no_hash() {
        let dto = audit_dto(&row()).unwrap();
        let v = serde_json::to_value(&dto).unwrap();
        assert_eq!(v["chainSeq"], 7);
        assert_eq!(v["occurredAt"], "1970-01-01T00:00:00Z");
        assert_eq!(v["action"], "user.created");
        assert_eq!(v["actorType"], "user");
        assert_eq!(v["outcome"], "success");
        assert_eq!(v["clientIp"], "127.0.0.1");
        assert_eq!(v["details"], json!({ "isInstallationAdmin": false }));
        let text = v.to_string();
        assert!(!text.contains("hash"), "{text}");
        // absent optionals are omitted, not null
        assert!(v.get("organizationId").is_none() && v.get("correlationId").is_none());
    }

    #[test]
    fn dto_refuses_a_negative_chain_seq() {
        let mut r = row();
        r.chain_seq = -1;
        assert_eq!(audit_dto(&r).unwrap_err().status.as_u16(), 500);
    }

    #[test]
    fn mount_is_the_audit_row_of_routes() {
        let m = mounts();
        assert_eq!(m.len(), 1);
        let row = ROUTES
            .iter()
            .find(|r| r.method == m[0].method && r.path == m[0].path)
            .expect("a ROUTES row");
        assert_eq!(row.permission, Permission::AuditRead);
    }

    async fn get_with(admin: bool, uri: &str) -> (u16, serde_json::Value) {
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
        let res = app.oneshot(empty(request("GET", uri))).await.unwrap();
        (res.status().as_u16(), body_json(res).await)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn non_admin_gets_403_before_the_query_is_read() {
        let (status, body) = get_with(false, "/api/v1/audit-records?limit=0").await;
        assert_eq!(status, 403);
        assert_eq!(body["error"]["code"], "auth.forbidden");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn admin_gets_400_with_the_field_of_a_bad_query() {
        for (uri, field) in [
            ("/api/v1/audit-records?limit=0", "limit"),
            ("/api/v1/audit-records?limit=201", "limit"),
            ("/api/v1/audit-records?cursor=AAAA", "cursor"),
            // a UUID-length cursor is not a `chain_seq` cursor
            (
                "/api/v1/audit-records?cursor=AAAAAAAAAAAAAAAAAAAAAA",
                "cursor",
            ),
            // a negative sequence number
            ("/api/v1/audit-records?cursor=__________8", "cursor"),
        ] {
            let (status, body) = get_with(true, uri).await;
            assert_eq!(status, 400, "{uri}");
            assert_eq!(body["error"]["field"], field, "{uri}");
        }
    }
}
