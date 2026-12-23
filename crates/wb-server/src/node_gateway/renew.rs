//! `RenewCertificate` (docs/specs/WB-008-tasks.md 2.10, 2.17): a certificate for the fresh key of
//! the CSR, in one transaction under the node lock and the row lock. The order of the rules is what
//! keeps the holder of a copied certificate from taking the node over (2.10 step 3).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::json;
use time::OffsetDateTime;
use tonic::Status;
use wb_domain::entity::{ActorType, AuditOutcome};
use wb_proto::pb;
use wb_store::StoreError;
use wb_store::audit::NewAudit;

use crate::node_gateway::pki::{self, NodeIdentity};
use crate::node_gateway::session::{NodeState, commit_disable, disables, held_back};
use crate::node_gateway::{Gateway, NodeConnInfo};

type Answer = Result<pb::RenewCertificateResponse, Status>;

/// Budget and a place, then, in a task of its own, the node lock and the transaction, so that a
/// client that cancels cannot part the disable from the closing of the other sessions.
pub async fn renew(
    gw: Arc<Gateway>,
    node: NodeIdentity,
    conn: NodeConnInfo,
    csr_der: Vec<u8>,
) -> Answer {
    gw.within_budget(&node, &conn)?;
    // Never waits: none free is a refusal.
    let Ok(place) = gw.live.places.clone().try_acquire_owned() else {
        return Err(gw.refuse_unavailable(node.node_id, "busy", ""));
    };
    tokio::spawn(async move {
        let _place = place;
        let lock = gw.live.node_lock(node.node_id);
        // Never waits either: this task holds a place (2.17 rule (a)).
        let Ok(mut held) = lock.try_lock() else {
            return Err(unsettled(&gw, &node));
        };
        let work = renew_in_tx(&gw, &node, &conn, &csr_der, &mut held);
        match gw.live.within_limit(work).await {
            None => Err(gw.past_limit(node.node_id)),
            Some(Ok(answer)) => answer,
            Some(Err(e)) => Err(gw.refuse_unavailable(node.node_id, "database", &e.to_string())),
        }
    })
    .await
    // Only a panic of the task.
    .unwrap_or_else(|_| Err(Status::unavailable("unavailable")))
}

/// The connection stays open and the daemon asks again.
fn unsettled(gw: &Gateway, node: &NodeIdentity) -> Status {
    gw.log_refused(node.node_id, "session_unsettled", "", "");
    Status::unavailable("session_unsettled")
}

/// Nothing is stored.
fn bad_request(gw: &Gateway, node: &NodeIdentity) -> Status {
    gw.log_refused(node.node_id, "bad_request", "", "");
    Status::invalid_argument("bad_request")
}

/// The outer error is a failure of the database; a refusal is an answer.
async fn renew_in_tx(
    gw: &Arc<Gateway>,
    node: &NodeIdentity,
    conn: &NodeConnInfo,
    csr_der: &[u8],
    held: &mut NodeState,
) -> Result<Answer, StoreError> {
    let mut db = gw.db.client().await?;
    let tx = wb_store::db::begin(&mut db).await?;
    let accept =
        wb_store::nodes::get_node_accept(&tx, node.node_id, &node.serial, node.not_after, true)
            .await?;
    // Step 2 of 2.10, before the unsettled check: reuse disables also then. The exception of
    // 2.17 rule (d) takes the boot id of the accepted `Hello` of this connection.
    let late_release = held_back(
        conn.session().map(|(_, boot_id)| boot_id),
        accept.last_boot_id,
        conn.accepted,
        held.first_used_on,
    );
    if let Some(action) = disables(accept.verdict, false, late_release) {
        commit_disable(tx, node, conn, action).await?;
        drop(db);
        return Ok(Err(gw.disabled_by_server(node.node_id, conn, action)));
    }
    if accept.verdict != wb_store::nodes::AcceptVerdict::Accepted {
        drop(tx);
        drop(db);
        let status = match accept.verdict {
            wb_store::nodes::AcceptVerdict::SupersededAfterUse => {
                gw.refuse_previous(node, accept.organization_id, conn).await
            }
            _ => gw.refuse(node, accept, conn).await,
        };
        return Ok(Err(status));
    }
    conn.certified.store(true, Ordering::Relaxed);
    // Step 3: only a connection with a session of its own renews, while no other process of the
    // node is known.
    let open = conn
        .session()
        .is_some_and(|(id, _)| gw.live.holds(node.node_id, id));
    if !open || gw.live.unsettled(node.node_id) {
        return Ok(Err(unsettled(gw, node)));
    }
    let now = OffsetDateTime::now_utc();
    if now < node.not_before + (node.not_after - node.not_before) / 2 {
        return Ok(Err(bad_request(gw, node)));
    }
    // The previous certificate while the current one is new: the daemon that asked for that one
    // may be about to use it. Its time of issue is its end less the one life of all of them.
    let interval = Duration::from_millis(gw.config.heartbeat_ms);
    if accept.previous
        && accept
            .cert_expires_at
            .is_some_and(|end| now - (end - gw.cert_ttl) < interval)
    {
        return Ok(Err(unsettled(gw, node)));
    }
    // Step 4.
    let Some(key) = pki::node_key(csr_der) else {
        return Ok(Err(bad_request(gw, node)));
    };
    let cert = match gw.ca.issue_node(node.node_id, &key, gw.cert_ttl) {
        Ok(cert) => cert,
        Err(e) => {
            return Ok(Err(gw.refuse_unavailable(
                node.node_id,
                "pki",
                &e.to_string(),
            )));
        }
    };
    wb_store::nodes::update_node_renewed(
        &tx,
        node.node_id,
        &node.serial,
        &wb_store::nodes::RenewedCert {
            serial: &cert.serial,
            expires_at: cert.not_after,
            pubkey_sha256: &key.pubkey_sha256,
        },
    )
    .await?;
    let rec = NewAudit {
        organization_id: accept.organization_id,
        actor_type: ActorType::Node,
        actor_id: Some(node.node_id),
        action: "node.cert_renewed",
        target_type: "execution_node",
        target_id: Some(node.node_id.to_string()),
        outcome: AuditOutcome::Success,
        correlation_id: None,
        details: json!({ "certSerial": cert.serial, "prevCertSerial": node.serial }),
        client_ip: conn.peer.map(|a| a.ip()),
    };
    wb_store::audit::append(&tx, &rec).await?;
    // Nobody has used the new one. Before the commit: an unknown result then counts as doubt.
    held.first_used_on = None;
    wb_store::db::commit(tx).await?;
    let mut answer = pb::RenewCertificateResponse {
        client_certificate_pem: cert.pem,
        cert_serial: cert.serial,
        not_after: Some(Default::default()),
    };
    if let Some(t) = answer.not_after.as_mut() {
        t.seconds = cert.not_after.unix_timestamp();
    }
    Ok(Ok(answer))
}
