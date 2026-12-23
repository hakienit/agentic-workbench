//! `Enroll` (docs/specs/WB-008-tasks.md 2.4, 2.7, 2.10): the only call without a client
//! certificate. One transaction marks the token used, rechecks its creator, makes or renews the
//! node, its stream and event, and writes the audit record last.

use std::net::{IpAddr, Ipv4Addr};
use std::time::Instant;

use serde_json::{Value, json};
use tonic::Status;
use uuid::Uuid;
use wb_domain::entity::{ActorType, AuditOutcome};
use wb_domain::event::{EventPayload, NodeRegisteredPayload};
use wb_domain::ids::UserId;
use wb_domain::values::NodeKind;
use wb_proto::pb;
use wb_store::StoreError;
use wb_store::audit::NewAudit;
use wb_store::db::Tx;

use crate::api::auth::throttle::Verdict;
use crate::node_gateway::pki::{self, NodeCert, NodeKey};
use crate::node_gateway::{Gateway, address_key};
use crate::policy::{Decision, ScopeRoles, decide_enrollment};

/// Longest `NodeInfo.hostname`, and longest of the other three strings, in bytes.
const MAX_HOSTNAME: usize = 255;
const MAX_INFO: usize = 64;
/// The throttle counts per address; its second dimension is one fixed key here.
const THROTTLE_KEY: &str = "enroll";

fn refused() -> Status {
    Status::permission_denied("token_refused")
}

/// A database or signing fault: the daemon retries. The cause goes to the log only.
fn unavailable(what: impl std::fmt::Display) -> Status {
    tracing::error!(kind = "enroll_failed", error = %what, "enroll failed");
    Status::unavailable("unavailable")
}

/// A refusal record: `system`, no target.
fn refusal_record(action: &'static str, reason: &str, ip: Option<IpAddr>) -> NewAudit<'static> {
    NewAudit {
        organization_id: None,
        actor_type: ActorType::System,
        actor_id: None,
        action,
        target_type: "execution_node",
        target_id: None,
        outcome: AuditOutcome::Denied,
        correlation_id: None,
        details: json!({ "reason": reason }),
        client_ip: ip,
    }
}

fn info_ok(info: &pb::NodeInfo) -> bool {
    let ok = |s: &str, max: usize| s.len() <= max && !s.chars().any(char::is_control);
    !info.hostname.is_empty()
        && ok(&info.hostname, MAX_HOSTNAME)
        && [&info.os, &info.arch, &info.daemon_version]
            .iter()
            .all(|s| ok(s, MAX_INFO))
}

/// The recheck of the creator (8A-32): the rule of `POST /node-enrollments`, on what is stored now.
fn still_allowed(grant: &wb_store::nodes::TokenGrant<'_>) -> bool {
    let roles = ScopeRoles {
        org: grant.org_role,
        workspace: grant.workspace_role,
        project: None,
    };
    decide_enrollment(
        grant.token.created_by,
        grant.is_installation_admin,
        &roles,
        grant.token.node_kind,
        grant.reenroll_node.as_ref(),
    ) == Decision::Allow
}

pub async fn enroll(
    gw: &Gateway,
    peer: Option<IpAddr>,
    req: pb::EnrollRequest,
) -> Result<pb::EnrollResponse, Status> {
    let db = |e: StoreError| unavailable(e);

    // The limit comes before the token, which stays unused (T-6).
    let addr = peer.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    if gw.throttle.check(THROTTLE_KEY, addr, Instant::now()) != Verdict::Allow {
        gw.metrics.node_enroll_throttled();
        let rec = refusal_record("node.enroll_throttled", "rate_limited", peer);
        gw.note_refusal(address_key(peer), "node.enroll_throttled", &rec)
            .await;
        return Err(Status::resource_exhausted("rate_limited"));
    }
    gw.throttle.record_success(THROTTLE_KEY);

    let mut conn = gw.db.client().await.map_err(db)?;
    let tx = wb_store::db::begin(&mut conn).await.map_err(db)?;
    let hash = pki::sha256_hex(req.token_secret.as_bytes());
    let token = match wb_store::nodes::update_enrollment_token_used(&tx, &hash, still_allowed)
        .await
        .map_err(db)?
    {
        wb_store::nodes::TokenUse::Used(token) => token,
        wb_store::nodes::TokenUse::Refused => {
            let rec = refusal_record("node.enroll_refused", "token_refused", peer);
            gw.commit_refusal(tx, address_key(peer), "node.enroll_refused", &rec)
                .await
                .map_err(db)?;
            return Err(refused());
        }
    };

    // From here a bad request commits the token use alone (8A-18).
    let checked = req
        .node_info
        .filter(info_ok)
        .zip(pki::node_key(&req.csr_der));
    let Some((info, key)) = checked else {
        let rec = refusal_record("node.enroll_refused", "bad_request", peer);
        gw.commit_refusal(tx, address_key(peer), "node.enroll_refused", &rec)
            .await
            .map_err(db)?;
        return Err(Status::invalid_argument("bad_request"));
    };

    let node_id = token.reenroll_node_id.unwrap_or_else(Uuid::now_v7);
    let cert = gw
        .ca
        .issue_node(node_id, &key, gw.cert_ttl)
        .map_err(unavailable)?;
    let action = if token.reenroll_node_id.is_some() {
        if reenroll(&tx, node_id, &cert, &key)
            .await
            .map_err(db)?
            .is_none()
        {
            // Dropping `tx` rolls the token use back; the refusal is recorded on its own.
            drop(tx);
            drop(conn);
            let rec = refusal_record("node.enroll_refused", "token_refused", peer);
            gw.record_refusal(address_key(peer), "node.enroll_refused", &rec)
                .await
                .map_err(db)?;
            return Err(refused());
        }
        "node.reenrolled"
    } else {
        register(&tx, &token, node_id, &info, &cert, &key)
            .await
            .map_err(db)?;
        "node.enrolled"
    };
    wb_store::nodes::update_enrollment_token_node(&tx, token.id, node_id)
        .await
        .map_err(db)?;
    wb_store::audit::append(
        &tx,
        &NewAudit {
            organization_id: Some(token.organization_id),
            actor_type: ActorType::Node,
            actor_id: Some(node_id),
            action,
            target_type: "execution_node",
            target_id: Some(node_id.to_string()),
            outcome: AuditOutcome::Success,
            correlation_id: None,
            details: json!({ "kind": token.node_kind.as_str(), "certSerial": cert.serial }),
            client_ip: peer,
        },
    )
    .await
    .map_err(db)?;
    wb_store::db::commit(tx).await.map_err(db)?;

    let mut response = pb::EnrollResponse {
        node_id: node_id.to_string(),
        client_certificate_pem: cert.pem,
        ca_certificate_pem: gw.ca.pem().to_owned(),
        cert_serial: cert.serial,
        not_after: Some(Default::default()),
    };
    if let Some(t) = response.not_after.as_mut() {
        t.seconds = cert.not_after.unix_timestamp();
    }
    Ok(response)
}

async fn reenroll(
    tx: &Tx<'_>,
    node_id: Uuid,
    cert: &NodeCert,
    key: &NodeKey,
) -> Result<Option<wb_store::nodes::NodeRow>, StoreError> {
    wb_store::nodes::update_node_reenrolled(
        tx,
        node_id,
        &cert.serial,
        cert.not_after,
        &key.pubkey_sha256,
    )
    .await
}

/// A new node: its row, its `node` stream and `NODE_REGISTERED` as event 1. Kind, owner and scope
/// come from the token row, never from the request; a shared node has no owner.
async fn register(
    tx: &Tx<'_>,
    token: &wb_store::nodes::EnrollmentTokenRow,
    node_id: Uuid,
    info: &pb::NodeInfo,
    cert: &NodeCert,
    key: &NodeKey,
) -> Result<(), StoreError> {
    let owner = token
        .owner_user_id
        .filter(|_| token.node_kind == NodeKind::Personal);
    let node = wb_store::nodes::insert_node(
        tx,
        &wb_store::nodes::NewNode {
            id: node_id,
            organization_id: token.organization_id,
            workspace_id: token.workspace_id,
            name: &info.hostname,
            kind: token.node_kind,
            owner_user_id: owner,
            cert_serial: &cert.serial,
            cert_expires_at: cert.not_after,
            pubkey_sha256: &key.pubkey_sha256,
            daemon_version: &info.daemon_version,
            os: &info.os,
            arch: &info.arch,
        },
    )
    .await?;
    let missing = || StoreError::Other("the new node has no stream or time".into());
    wb_store::events::insert_node_stream(tx, node_id, token.organization_id).await?;
    let seq = wb_store::events::update_stream_last_seq(tx, node_id)
        .await?
        .ok_or_else(missing)?;
    let payload: Value =
        wb_proto::convert::payload_to_json(&EventPayload::NodeRegistered(NodeRegisteredPayload {
            kind: token.node_kind,
            owner_user_id: owner.map(UserId::from_uuid),
            cert_serial: cert.serial.clone(),
        }));
    wb_store::events::insert_platform_event(
        tx,
        &wb_store::events::NewPlatformEvent {
            stream_id: node_id,
            seq,
            event_id: Uuid::now_v7(),
            event_type: "NODE_REGISTERED",
            schema_version: 1,
            organization_id: token.organization_id,
            workspace_id: None,
            node_id: Some(node_id),
            source_type: "platform",
            source_id: "wb-server",
            correlation_id: node_id,
            causation_id: None,
            // Database time, as every time of the node channel.
            occurred_at: node.enrolled_at.ok_or_else(missing)?,
            payload: &payload,
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_info_is_bounded_and_without_control_characters() {
        let info = |hostname: &str, os: &str| pb::NodeInfo {
            hostname: hostname.to_owned(),
            os: os.to_owned(),
            arch: "arm64".to_owned(),
            daemon_version: "0.1.0".to_owned(),
        };
        assert!(info_ok(&info(&"h".repeat(255), &"o".repeat(64))));
        assert!(!info_ok(&info(&"h".repeat(256), "linux")));
        assert!(!info_ok(&info("h", &"o".repeat(65))));
        assert!(!info_ok(&info("", "linux")));
        for bad in ["a\nb", "a\0", "a\u{7f}", "a\u{9b}"] {
            assert!(!info_ok(&info(bad, "linux")), "{bad:?}");
            assert!(!info_ok(&info("h", bad)), "{bad:?}");
        }
        let mut long_version = info("h", "linux");
        long_version.daemon_version = "v".repeat(65);
        assert!(!info_ok(&long_version));
        let mut bad_arch = info("h", "linux");
        bad_arch.arch = "a\tb".to_owned();
        assert!(!info_ok(&bad_arch));
    }
}
