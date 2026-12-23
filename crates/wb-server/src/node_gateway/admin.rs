//! The writes of the node HTTP routes (docs/specs/WB-008-tasks.md 2.4, 2.8). The handlers have
//! already checked visibility and permission; `Enroll` checks the permission again.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Serialize;
use serde_json::json;
use time::OffsetDateTime;
use uuid::Uuid;
use wb_domain::entity::{ActorType, AuditOutcome};
use wb_domain::values::NodeKind;
use wb_store::StoreError;
use wb_store::audit::NewAudit;

use crate::api::state::Caller;
use crate::node_gateway::Gateway;
use crate::node_gateway::pki;

/// Life of an enrollment token.
const TOKEN_TTL_SECONDS: i64 = 3600;

/// What the token is for, every field from the stored rows or checked against them.
pub struct Enrollment {
    pub organization_id: Uuid,
    pub workspace_id: Option<Uuid>,
    pub kind: NodeKind,
    /// The owner of a personal node; `None` for a shared one.
    pub owner_user_id: Option<Uuid>,
    pub reenroll_node_id: Option<Uuid>,
}

/// The readable part of a token. The order of the fields is part of the format (2.4).
#[derive(Serialize)]
struct Payload<'a> {
    url: &'a str,
    ca_sha256: &'a str,
    node_type: &'a str,
}

/// `wbenroll1.<P>.<S>` and the hash that is stored: SHA-256 of the ASCII bytes of `S`.
fn token(
    url: &str,
    ca_sha256: &str,
    kind: NodeKind,
    secret: &[u8; 32],
) -> Option<(String, String)> {
    let payload = serde_json::to_vec(&Payload {
        url,
        ca_sha256,
        node_type: kind.as_str(),
    })
    .ok()?;
    let secret = URL_SAFE_NO_PAD.encode(secret);
    let hash = pki::sha256_hex(secret.as_bytes());
    Some((
        format!("wbenroll1.{}.{secret}", URL_SAFE_NO_PAD.encode(payload)),
        hash,
    ))
}

/// Stores a new token (only the hash of its secret) and audits `node.token_created`, in one
/// transaction. Returns the token, shown once, and its expiry.
pub async fn create_token(
    gw: &Gateway,
    caller: &Caller,
    new: &Enrollment,
) -> Result<(String, OffsetDateTime), StoreError> {
    let secret = pki::random::<32>().map_err(|e| StoreError::Other(e.to_string()))?;
    let (text, hash) = token(
        &gw.config.gateway_url.url,
        gw.ca.fingerprint(),
        new.kind,
        &secret,
    )
    .ok_or_else(|| StoreError::Other("the token payload does not serialize".into()))?;
    let mut conn = gw.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    let row = wb_store::nodes::insert_enrollment_token(
        &tx,
        &wb_store::nodes::NewEnrollmentToken {
            organization_id: new.organization_id,
            token_hash: &hash,
            node_kind: new.kind,
            owner_user_id: new.owner_user_id,
            workspace_id: new.workspace_id,
            reenroll_node_id: new.reenroll_node_id,
            created_by: caller.user_id,
            ttl_seconds: TOKEN_TTL_SECONDS,
        },
    )
    .await?;
    wb_store::audit::append(
        &tx,
        &NewAudit {
            organization_id: Some(new.organization_id),
            actor_type: ActorType::User,
            actor_id: Some(caller.user_id),
            action: "node.token_created",
            target_type: "enrollment_token",
            target_id: Some(row.id.to_string()),
            outcome: AuditOutcome::Success,
            correlation_id: caller.request_id,
            details: json!({
                "kind": new.kind.as_str(),
                "workspaceId": new.workspace_id,
                "reenrollNodeId": new.reenroll_node_id,
            }),
            client_ip: caller.client_ip,
        },
    )
    .await?;
    wb_store::db::commit(tx).await?;
    Ok((text, row.expires_at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_byte_exact_and_only_the_hash_of_its_secret_text_is_stored() {
        let (token, hash) = token(
            "https://gw.example:8443",
            "ab12",
            NodeKind::Shared,
            &[0xff; 32],
        )
        .unwrap();
        let parts: Vec<&str> = token.split('.').collect();
        let [prefix, p, s] = parts.as_slice() else {
            panic!("three parts");
        };
        assert_eq!(*prefix, "wbenroll1");
        assert_eq!(
            URL_SAFE_NO_PAD.decode(p).unwrap(),
            br#"{"url":"https://gw.example:8443","ca_sha256":"ab12","node_type":"shared"}"#
        );
        assert_eq!(URL_SAFE_NO_PAD.decode(s).unwrap(), [0xff; 32]);
        assert_eq!(hash, pki::sha256_hex(s.as_bytes()));
        assert!(!token.contains('='), "no padding");
    }
}
