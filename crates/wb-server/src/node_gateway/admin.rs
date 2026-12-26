//! The writes of the node HTTP routes (docs/specs/WB-008-tasks.md 2.4, 2.8). The handlers have
//! already checked visibility and permission; `Enroll` checks the permission again.

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Serialize;
use serde_json::json;
use time::OffsetDateTime;
use uuid::Uuid;
use wb_domain::entity::{ActorType, AuditOutcome, UserStatus};
use wb_domain::event::{
    EventPayload, NodeAvailablePayload, NodeUnavailablePayload, NodeUnavailableReason,
};
use wb_domain::values::NodeKind;
use wb_store::StoreError;
use wb_store::audit::NewAudit;
use wb_store::db::Tx;

use crate::api::routes::Permission;
use crate::api::state::Caller;
use crate::node_gateway::{Gateway, append_node_event, pki};
use crate::policy::{Decision, ScopeRoles, decide};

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

/// The audit record of a write on one node, the last statement of its transaction (08 section 12).
async fn append_node_audit(
    tx: &Tx<'_>,
    caller: &Caller,
    node: &wb_store::nodes::NodeRow,
    action: &'static str,
) -> Result<(), StoreError> {
    let mut details = json!({ "kind": node.kind.as_str() });
    if action == "node.activated" {
        // The key the administrator compared (2.8).
        details["pubkeySha256"] = json!(node.pubkey_sha256);
    }
    wb_store::audit::append(
        tx,
        &NewAudit {
            organization_id: Some(node.organization_id),
            actor_type: ActorType::User,
            actor_id: Some(caller.user_id),
            action,
            target_type: "execution_node",
            target_id: Some(node.id.to_string()),
            outcome: AuditOutcome::Success,
            correlation_id: caller.request_id,
            details,
            client_ip: caller.client_ip,
        },
    )
    .await?;
    Ok(())
}

/// Locks the node row and then decides `permission` again on what is stored now: a role, the admin
/// flag or the status of the caller that changed while this waited for the row counts. `None`: the
/// caller is no longer active, or there is no such node.
async fn lock_and_decide(
    tx: &Tx<'_>,
    caller: &Caller,
    node_id: Uuid,
    permission: Permission,
) -> Result<Option<bool>, StoreError> {
    let Some((organization_id, workspace_id)) = wb_store::nodes::lock_node(tx, node_id).await?
    else {
        return Ok(None);
    };
    // Separate statements after the lock: each sees what was committed while this waited.
    let Some(user) = wb_store::auth::get_user(tx, caller.user_id)
        .await?
        .filter(|u| u.status == UserStatus::Active)
    else {
        return Ok(None);
    };
    let admin = user.is_installation_admin;
    let scope = workspace_id.map_or(
        wb_store::projects::ScopeRef::Organization(organization_id),
        wb_store::projects::ScopeRef::Workspace,
    );
    let roles = wb_store::projects::scope_chain(tx, caller.user_id, scope)
        .await?
        .map(|c| ScopeRoles {
            org: c.org_role,
            workspace: c.workspace_role,
            project: None,
        });
    Ok(Some(
        decide(permission, admin, roles.as_ref()) == Decision::Allow,
    ))
}

#[derive(Debug)]
pub enum ActivateOutcome {
    Activated(Box<wb_store::nodes::NodeRow>),
    /// The node is not in the state for that: 409.
    Conflict,
    /// The caller may not any more: 403.
    NotPermitted,
}

/// Activates a shared node whose key is `pubkey_sha256`. No event (2.8).
pub async fn activate(
    gw: &Gateway,
    caller: &Caller,
    node_id: Uuid,
    pubkey_sha256: &str,
) -> Result<ActivateOutcome, StoreError> {
    let mut conn = gw.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    let permission = Permission::NodeEnrollShared;
    if lock_and_decide(&tx, caller, node_id, permission).await? != Some(true) {
        return Ok(ActivateOutcome::NotPermitted);
    }
    let Some(node) =
        wb_store::nodes::update_node_activated(&tx, node_id, caller.user_id, pubkey_sha256).await?
    else {
        return Ok(ActivateOutcome::Conflict);
    };
    append_node_audit(&tx, caller, &node, "node.activated").await?;
    wb_store::db::commit(tx).await?;
    Ok(ActivateOutcome::Activated(Box::new(node)))
}

#[derive(Debug)]
pub enum RootfulOutcome {
    /// Stored, and the record written.
    Changed,
    /// The node already was as asked: no write, no record.
    Unchanged,
    /// `accepted: true` for a node that does not report `rootless = false`: 409.
    Conflict,
    /// The caller may not any more: 403.
    NotPermitted,
}

/// Sets or clears the acceptance of the rootful runtime of a node (docs/specs/WB-012-tasks.md 3.4).
/// The permission is decided again on the locked row, as in `activate`; the capability is read in
/// the same transaction by the store. One audit record per change, the last statement.
pub async fn set_rootful(
    gw: &Gateway,
    caller: &Caller,
    node_id: Uuid,
    accepted: bool,
) -> Result<RootfulOutcome, StoreError> {
    let mut conn = gw.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    if lock_and_decide(&tx, caller, node_id, Permission::NodeEnrollShared).await? != Some(true) {
        return Ok(RootfulOutcome::NotPermitted);
    }
    let action = if accepted {
        "node.rootful_runtime_accepted"
    } else {
        "node.rootful_runtime_revoked"
    };
    match wb_store::nodes::update_node_rootful_accepted(&tx, node_id, caller.user_id, accepted)
        .await?
    {
        wb_store::nodes::RootfulOutcome::NoCapability => Ok(RootfulOutcome::Conflict),
        wb_store::nodes::RootfulOutcome::Unchanged => Ok(RootfulOutcome::Unchanged),
        wb_store::nodes::RootfulOutcome::Changed(node) => {
            append_node_audit(&tx, caller, &node, action).await?;
            wb_store::db::commit(tx).await?;
            Ok(RootfulOutcome::Changed)
        }
    }
}

/// Disables a node; `None`: it already is. In a task of its own, so a client that hangs up cannot
/// cut it, and within the limit of the tasks. Past it the answer is an error: the transaction rolls
/// back, unless its `COMMIT` was already sent.
pub async fn disable(
    gw: Arc<Gateway>,
    caller: Caller,
    node_id: Uuid,
    can_revoke: bool,
) -> Result<Option<wb_store::nodes::NodeRow>, StoreError> {
    tokio::spawn(async move {
        let work = disable_in_tx(&gw, &caller, node_id, can_revoke);
        let done = gw.live.within_limit(work).await;
        // The connection is given back; a needless signal does no harm (2.17 rule (b)).
        gw.recheck(node_id);
        done.unwrap_or_else(|| Err(StoreError::Unavailable("time limit".into())))
    })
    .await
    // Only a panic of the task.
    .unwrap_or_else(|_| Err(StoreError::Other("the disable task failed".into())))
}

async fn disable_in_tx(
    gw: &Gateway,
    caller: &Caller,
    node_id: Uuid,
    can_revoke: bool,
) -> Result<Option<wb_store::nodes::NodeRow>, StoreError> {
    let mut conn = gw.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    let outcome =
        wb_store::nodes::update_node_disabled(&tx, node_id, Some(caller.user_id), can_revoke)
            .await?;
    let node = match outcome {
        wb_store::nodes::DisableOutcome::Disabled { node, at } => {
            let payload = EventPayload::NodeUnavailable(NodeUnavailablePayload {
                reason: NodeUnavailableReason::Disabled,
            });
            append_node_event(&tx, node_id, node.organization_id, &payload, at).await?;
            node
        }
        wb_store::nodes::DisableOutcome::TakenOver(node) => node,
        wb_store::nodes::DisableOutcome::NotChanged => return Ok(None),
    };
    append_node_audit(&tx, caller, &node, "node.disabled").await?;
    wb_store::db::commit(tx).await?;
    Ok(Some(*node))
}

/// Lifts a disable; every outcome but `Enabled` changes nothing. A personal node is `online` again
/// and says so in its stream; a shared one waits for its activation.
pub async fn enable(
    gw: &Gateway,
    caller: &Caller,
    node_id: Uuid,
) -> Result<wb_store::nodes::EnableOutcome, StoreError> {
    let mut conn = gw.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    // Whether the caller holds `node.revoke` now; the store decides the part of the owner.
    let permission = Permission::NodeRevoke;
    let Some(can_revoke) = lock_and_decide(&tx, caller, node_id, permission).await? else {
        return Ok(wb_store::nodes::EnableOutcome::NotPermitted);
    };
    let outcome =
        wb_store::nodes::update_node_enabled(&tx, node_id, caller.user_id, can_revoke).await?;
    if let wb_store::nodes::EnableOutcome::Enabled(node) = &outcome {
        if node.kind == NodeKind::Personal {
            let at = wb_store::nodes::get_database_time(&tx).await?;
            let payload = EventPayload::NodeAvailable(NodeAvailablePayload {});
            append_node_event(&tx, node_id, node.organization_id, &payload, at).await?;
        }
        append_node_audit(&tx, caller, node, "node.enabled").await?;
        wb_store::db::commit(tx).await?;
    }
    Ok(outcome)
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

    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use crate::node_gateway::testing::{TestDb, gateway};

    /// A personal node with its stream, and its owner.
    async fn owned_node(db: &TestDb) -> (Caller, Uuid) {
        let (org, caller) = db.org_and_user("viewer", false).await;
        let node = Uuid::now_v7();
        db.run(&format!(
            "INSERT INTO execution_node (id, organization_id, name, kind, owner_user_id, status)
             VALUES ('{node}', '{org}', 'mac', 'personal', '{}', 'online')",
            caller.user_id
        ))
        .await;
        db.run(&format!(
            "INSERT INTO event_stream (stream_id, kind, organization_id, node_id)
             VALUES ('{node}', 'node', '{org}', '{node}')"
        ))
        .await;
        (caller, node)
    }

    async fn until(db: &TestDb, sql: &str, want: i64) {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while db.count(sql).await != want {
            assert!(std::time::Instant::now() < deadline, "{sql}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Statements of this database that wait for a lock; a row lock does not name its database.
    const WAITING: &str = "SELECT count(*) FROM pg_locks l JOIN pg_stat_activity a USING (pid)
        WHERE NOT l.granted AND a.datname = current_database()";
    const DISABLED: &str = "SELECT count(*) FROM execution_node WHERE status = 'disabled'";
    const RECORDS: &str = "SELECT (SELECT count(*) FROM platform_event)
        + (SELECT count(*) FROM audit_record)";

    /// A client that hangs up drops the wait, not the disable.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_disable_whose_caller_goes_away_still_completes() {
        let db = TestDb::create().await;
        let gw = gateway(&db).await;
        let (caller, node) = owned_node(&db).await;
        let lock = db.sql().await;
        lock.batch_execute("BEGIN; LOCK TABLE audit_record IN ACCESS EXCLUSIVE MODE")
            .await
            .expect("lock");
        let call = tokio::spawn(disable(gw.clone(), caller, node, false));
        until(&db, WAITING, 1).await;
        call.abort();
        assert!(call.await.expect_err("aborted").is_cancelled());
        lock.batch_execute("ROLLBACK").await.expect("unlock");
        // The node, its event and its record.
        until(&db, RECORDS, 2).await;
        assert_eq!(db.count(DISABLED).await, 1);
        drop(gw);
        db.drop_database().await;
    }

    /// Runs `call` while the node row is held, applies `change` and commits it, then lets `call` go.
    async fn behind_the_row_lock<T: Send + 'static>(
        db: &TestDb,
        change: &str,
        call: impl Future<Output = T> + Send + 'static,
    ) -> T {
        // Not from `sql`: that pool has two, and `count` needs one.
        let holder = db.app.client().await.expect("pool");
        holder
            .batch_execute("BEGIN; SELECT 1 FROM execution_node FOR UPDATE")
            .await
            .expect("lock");
        let call = tokio::spawn(call);
        until(db, WAITING, 1).await;
        db.run(change).await;
        holder.batch_execute("COMMIT").await.expect("unlock");
        call.await.expect("the call")
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_permission_removed_while_the_row_is_held_is_refused() {
        let db = TestDb::create().await;
        let gw = gateway(&db).await;
        let (org, caller) = db.org_and_user("admin", true).await;
        let (node, user, key) = (Uuid::now_v7(), caller.user_id, "ab".repeat(32));
        db.run(&format!(
            "INSERT INTO execution_node
               (id, organization_id, name, kind, status, pubkey_sha256, enrolled_at)
             VALUES ('{node}', '{org}', 'lab', 'shared', 'pending', '{key}', now())"
        ))
        .await;
        let demote =
            format!("UPDATE app_user SET is_installation_admin = false WHERE id = '{user}'");
        let call = {
            let (gw, caller, key) = (gw.clone(), caller.clone(), key.clone());
            async move { activate(&gw, &caller, node, &key).await }
        };
        // The row must not be changed by the change itself, or the holder would block it.
        let answer = behind_the_row_lock(&db, &demote, call).await;
        assert!(
            matches!(answer, Ok(ActivateOutcome::NotPermitted)),
            "{answer:?}"
        );
        let activated = "SELECT count(*) FROM audit_record WHERE action = 'node.activated'";
        assert_eq!(db.count(activated).await, 0);

        db.run(&format!(
            "UPDATE app_user SET is_installation_admin = true WHERE id = '{user}'"
        ))
        .await;
        let answer = activate(&gw, &caller, node, &key).await;
        assert!(
            matches!(answer, Ok(ActivateOutcome::Activated(_))),
            "{answer:?}"
        );
        // 2.8: the record names the compared key.
        let named = format!("{activated} AND details->>'pubkeySha256' = '{key}'");
        assert_eq!(db.count(&named).await, 1);

        // `enable`: the role that held `node.revoke` goes while the call waits.
        db.run(&format!(
            "UPDATE execution_node SET status = 'disabled', disabled_by = '{user}',
               disabled_at = now()"
        ))
        .await;
        db.run(&format!(
            "UPDATE app_user SET is_installation_admin = false WHERE id = '{user}'"
        ))
        .await;
        let leave = format!("DELETE FROM membership WHERE user_id = '{user}'");
        let call = {
            let (gw, caller) = (gw.clone(), caller.clone());
            async move { enable(&gw, &caller, node).await }
        };
        let answer = behind_the_row_lock(&db, &leave, call).await;
        assert!(
            matches!(answer, Ok(wb_store::nodes::EnableOutcome::NotPermitted)),
            "{answer:?}"
        );
        assert_eq!(db.count(DISABLED).await, 1);
        drop(gw);
        db.drop_database().await;
    }

    /// An automatic disable asks for a new enrollment; one that commits while `enable` waits counts.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_enable_behind_a_re_enrollment_succeeds() {
        let db = TestDb::create().await;
        let gw = gateway(&db).await;
        let (caller, node) = owned_node(&db).await;
        // Org admin: holds `node.revoke`, which an automatic disable needs.
        db.run(&format!(
            "UPDATE membership SET role = 'admin' WHERE user_id = '{}'",
            caller.user_id
        ))
        .await;
        db.run(
            "UPDATE execution_node SET status = 'disabled', disabled_at = now() - interval '1 minute',
               enrolled_at = now() - interval '1 hour'",
        )
        .await;
        let holder = db.app.client().await.expect("pool");
        holder
            .batch_execute("BEGIN; UPDATE execution_node SET enrolled_at = now()")
            .await
            .expect("an open re-enrollment");
        let call = {
            let gw = gw.clone();
            tokio::spawn(async move { enable(&gw, &caller, node).await })
        };
        until(&db, WAITING, 1).await;
        holder.batch_execute("COMMIT").await.expect("commit");
        let answer = call.await.expect("the call");
        assert!(
            matches!(answer, Ok(wb_store::nodes::EnableOutcome::Enabled(_))),
            "{answer:?}"
        );
        drop(gw);
        db.drop_database().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_disable_past_its_limit_answers_an_error_and_changes_nothing() {
        let db = TestDb::create().await;
        let gw = gateway(&db).await;
        let (caller, node) = owned_node(&db).await;
        gw.live.task_limit_ms.store(500, Ordering::Relaxed);
        let lock = db.sql().await;
        lock.batch_execute("BEGIN; SELECT 1 FROM execution_node FOR UPDATE")
            .await
            .expect("lock");
        let answer = tokio::time::timeout(
            Duration::from_secs(15),
            disable(gw.clone(), caller, node, false),
        )
        .await
        .expect("answered at the limit");
        assert!(
            matches!(answer, Err(StoreError::Unavailable(_))),
            "{answer:?}"
        );
        lock.batch_execute("ROLLBACK").await.expect("unlock");
        // The dropped statement ends on the server before its rollback.
        until(&db, WAITING, 0).await;
        assert_eq!(db.count(DISABLED).await, 0);
        assert_eq!(db.count(RECORDS).await, 0);
        drop(gw);
        db.drop_database().await;
    }

    /// A shared node that reports a rootful runtime, with its stream, and an installation admin.
    async fn rootful_node(db: &TestDb) -> (Caller, Uuid) {
        let (org, caller) = db.org_and_user("viewer", true).await;
        let node = Uuid::now_v7();
        db.run(&format!(
            "INSERT INTO execution_node (id, organization_id, name, kind, status)
             VALUES ('{node}', '{org}', 'lab', 'shared', 'online')"
        ))
        .await;
        db.run(&format!(
            "INSERT INTO event_stream (stream_id, kind, organization_id, node_id)
             VALUES ('{node}', 'node', '{org}', '{node}')"
        ))
        .await;
        db.run(&format!(
            "INSERT INTO node_capability (node_id, key, value)
             VALUES ('{node}', 'isolation/container', '{{\"rootless\": false}}')"
        ))
        .await;
        (caller, node)
    }

    const FLAGGED: &str =
        "SELECT count(*) FROM execution_node WHERE rootful_accepted_at IS NOT NULL";
    const ROOTFUL_RECORDS: &str =
        "SELECT count(*) FROM audit_record WHERE action LIKE 'node.rootful_runtime_%'";

    /// The permission and the capability are read again once the row is locked: a right that goes,
    /// or a capability that goes, while the request waits for the row.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_rootful_acceptance_decides_again_on_the_locked_row() {
        let db = TestDb::create().await;
        let gw = gateway(&db).await;
        let (caller, node) = rootful_node(&db).await;
        let user = caller.user_id;
        let call = |accepted: bool| {
            let (gw, caller) = (gw.clone(), caller.clone());
            async move { set_rootful(&gw, &caller, node, accepted).await }
        };

        // The administrator flag goes while the call waits: 403, nothing stored.
        let demote =
            format!("UPDATE app_user SET is_installation_admin = false WHERE id = '{user}'");
        let answer = behind_the_row_lock(&db, &demote, call(true)).await;
        assert!(
            matches!(answer, Ok(RootfulOutcome::NotPermitted)),
            "{answer:?}"
        );
        assert_eq!(db.count(FLAGGED).await, 0);
        assert_eq!(db.count(ROOTFUL_RECORDS).await, 0);
        // A removal needs the right as well: the right is back, and goes again.
        let promote =
            format!("UPDATE app_user SET is_installation_admin = true WHERE id = '{user}'");
        db.run(&promote).await;
        let answer = behind_the_row_lock(&db, &demote, call(false)).await;
        assert!(
            matches!(answer, Ok(RootfulOutcome::NotPermitted)),
            "{answer:?}"
        );
        db.run(&promote).await;

        // The capability goes while the call waits: 409, nothing stored.
        let gone = format!("DELETE FROM node_capability WHERE node_id = '{node}'");
        let answer = behind_the_row_lock(&db, &gone, call(true)).await;
        assert!(matches!(answer, Ok(RootfulOutcome::Conflict)), "{answer:?}");
        assert_eq!(db.count(FLAGGED).await, 0);
        assert_eq!(db.count(ROOTFUL_RECORDS).await, 0);

        // The same call with the capability back: stored, one record. Then a removal behind the
        // row lock where the capability goes meanwhile: allowed, and one more record.
        db.run(&format!(
            "INSERT INTO node_capability (node_id, key, value)
             VALUES ('{node}', 'isolation/container', '{{\"rootless\": false}}')"
        ))
        .await;
        let answer = call(true).await;
        assert!(matches!(answer, Ok(RootfulOutcome::Changed)), "{answer:?}");
        assert_eq!(db.count(FLAGGED).await, 1);
        let answer = behind_the_row_lock(&db, &gone, call(false)).await;
        assert!(matches!(answer, Ok(RootfulOutcome::Changed)), "{answer:?}");
        assert_eq!(db.count(FLAGGED).await, 0);
        assert_eq!(db.count(ROOTFUL_RECORDS).await, 2);
        drop(gw);
        db.drop_database().await;
    }

    /// 12B-21a: one `UPDATE` of the re-enrollment clears the two columns with the activation, and
    /// the table refuses a row with one of the two.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_re_enrollment_clears_both_rootful_columns_with_the_activation() {
        let db = TestDb::create().await;
        let gw = gateway(&db).await;
        let (caller, node) = rootful_node(&db).await;
        let user = caller.user_id;

        let one = db.sql().await;
        for half in [
            "rootful_accepted_at = now()",
            &format!("rootful_accepted_by = '{user}'"),
        ] {
            let err = one
                .execute(&format!("UPDATE execution_node SET {half}"), &[])
                .await
                .expect_err("only one of the two");
            let state = err.as_db_error().map(|e| e.code().code().to_owned());
            assert_eq!(state.as_deref(), Some("23514"), "{half}");
        }
        db.run(&format!(
            "UPDATE execution_node SET status = 'online', activated_at = now(), activated_by = '{user}',
               enrolled_at = now() - interval '1 hour', rootful_accepted_at = now(),
               rootful_accepted_by = '{user}', cert_serial = '{}'",
            "ab".repeat(16)
        ))
        .await;
        assert_eq!(db.count(FLAGGED).await, 1);

        let mut conn = gw.db.client().await.expect("connection");
        let tx = wb_store::db::begin(&mut conn).await.expect("begin");
        let row = wb_store::nodes::update_node_reenrolled(
            &tx,
            node,
            &"cd".repeat(16),
            OffsetDateTime::now_utc() + time::Duration::days(1),
            &"ef".repeat(32),
        )
        .await
        .expect("update")
        .expect("the node");
        wb_store::db::commit(tx).await.expect("commit");
        assert_eq!(row.status, wb_domain::entity::NodeStatus::Pending);
        let cleared = "SELECT count(*) FROM execution_node
            WHERE rootful_accepted_at IS NULL AND rootful_accepted_by IS NULL
              AND activated_at IS NULL AND activated_by IS NULL";
        assert_eq!(db.count(cleared).await, 1);
        drop((conn, gw));
        db.drop_database().await;
    }
}
