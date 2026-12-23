//! Node store (WB-008 task A-01): CA load or create, enrollment tokens and the creator recheck,
//! enroll and re-enroll, the enable condition, node lists filtered by membership, the node stream.
//! Criteria 8A-02, 8A-14, 8A-15, 8A-16, 8A-25, 8A-26, 8A-32, 8C-27, 8C-28 at the store level.
//!
//! Needs the throwaway cluster of `scripts/pg-test-cluster.sh` and FAILS without it. Each test has
//! its own database. Every store call runs as the `wb_app` role through `Db`; fixtures run as the
//! owner. A test that needs two transactions to meet waits on the lock they queue on (read from
//! `pg_stat_activity`), never on a sleep that guesses.

#[expect(
    dead_code,
    reason = "shared helper module; each test file uses a part of it"
)]
mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Session, TestDb, seed_node, seed_org, seed_user, seed_workspace};
use time::OffsetDateTime;
use uuid::Uuid;
use wb_domain::entity::{MemberRole, NodeStatus};
use wb_domain::values::NodeKind;
use wb_store::db::{begin, commit};
use wb_store::events::{
    NewPlatformEvent, get_stream_last_seq, insert_node_stream, insert_platform_event,
    update_stream_last_seq,
};
use wb_store::nodes::{
    AcceptVerdict, DisableOutcome, EnableOutcome, NewEnrollmentToken, NewNode, NewPkiCa,
    NodeAccept, NodeHello, RenewedCert, TokenGrant, TokenUse, count_nodes_by_status, get_active_ca,
    get_database_time, get_node_accept, get_node_status, get_node_visible, insert_ca_if_absent,
    insert_enrollment_token, insert_node, list_nodes_silent, list_nodes_visible,
    update_enrollment_token_node, update_enrollment_token_used, update_node_activated,
    update_node_capabilities, update_node_disabled, update_node_enabled, update_node_first_use,
    update_node_heartbeat, update_node_hello, update_node_online, update_node_reenrolled,
    update_node_renewed, update_node_unreachable,
};
use wb_store::{Db, migrate};

async fn setup() -> (TestDb, Arc<Db>) {
    let t = TestDb::create().await;
    migrate(&t.owner_url).await.expect("migrate");
    let db = Arc::new(Db::connect(&t.app_url, 8).await.expect("connect"));
    (t, db)
}

/// Stands for the policy function of `wb-server` (`policy::decide`): the creator must still read
/// the scope (a role at the organization or at the workspace of the token) and still hold what the
/// kind needs. The store only supplies the facts; these tests prove it supplies them fresh.
fn policy(g: &TokenGrant<'_>) -> bool {
    let reads_scope = g.org_role.is_some() || g.workspace_role.is_some();
    let kind_ok = match (&g.reenroll_node, g.token.node_kind) {
        (Some(n), _) => match n.kind {
            NodeKind::Personal => n.owner_user_id == Some(g.token.created_by),
            NodeKind::Shared => g.is_installation_admin,
        },
        (None, NodeKind::Personal) => true,
        (None, NodeKind::Shared) => g.is_installation_admin,
    };
    reads_scope && kind_ok
}

async fn member(owner: &Session, user: Uuid, org: Uuid, ws: Option<Uuid>, role: &str) {
    owner
        .execute(
            "INSERT INTO membership (id, user_id, organization_id, workspace_id, role)
             VALUES (gen_random_uuid(), $1, $2, $3, $4)",
            &[&user, &org, &ws, &role],
        )
        .await
        .expect("seed membership");
}

fn hash(n: u64) -> String {
    format!("{n:064x}")
}

struct Token<'a> {
    org: Uuid,
    ws: Option<Uuid>,
    kind: NodeKind,
    owner: Option<Uuid>,
    reenroll: Option<Uuid>,
    by: Uuid,
    hash: &'a str,
}

async fn make_token(db: &Db, t: &Token<'_>) {
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    insert_enrollment_token(
        &tx,
        &NewEnrollmentToken {
            organization_id: t.org,
            token_hash: t.hash,
            node_kind: t.kind,
            owner_user_id: t.owner,
            workspace_id: t.ws,
            reenroll_node_id: t.reenroll,
            created_by: t.by,
            ttl_seconds: 3600,
        },
    )
    .await
    .expect("insert token");
    commit(tx).await.unwrap();
}

/// One `update_enrollment_token_used` in its own transaction, committed.
async fn use_token(db: &Db, token_hash: &str) -> TokenUse {
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let out = update_enrollment_token_used(&tx, token_hash, policy)
        .await
        .expect("use token");
    commit(tx).await.unwrap();
    out
}

async fn used_at_is_null(owner: &Session, token_hash: &str) -> bool {
    owner
        .query_one(
            "SELECT used_at IS NULL FROM enrollment_token WHERE token_hash = $1",
            &[&token_hash],
        )
        .await
        .unwrap()
        .get(0)
}

/// Returns when a statement of the test database waits for a lock. The caller started it, so this
/// is the observable proof that the second transaction is queued behind the first.
async fn wait_for_a_blocked_statement(sup: &Session, database: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let waiting: i64 = sup
            .query_one(
                "SELECT count(*) FROM pg_stat_activity
                 WHERE datname = $1 AND wait_event_type = 'Lock'",
                &[&database],
            )
            .await
            .unwrap()
            .get(0);
        if waiting > 0 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "no statement ever waited for a lock"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn ca(id: Uuid, mark: u8) -> NewPkiCa<'static> {
    // The store keeps bytes it is given; sealing is the node gateway's job (ADR-0026).
    let ciphertext: &'static [u8] = Box::leak(vec![mark; 60].into_boxed_slice());
    NewPkiCa {
        id,
        cert_pem: "-----BEGIN CERTIFICATE-----\nAA==\n-----END CERTIFICATE-----\n",
        fingerprint_sha256: "0000000000000000000000000000000000000000000000000000000000000000",
        key_ciphertext: ciphertext,
        wrapped_dek: ciphertext,
        key_id: "0123456789abcdef",
        not_after: OffsetDateTime::now_utc() + time::Duration::days(3650),
    }
}

// ---------------------------------------------------------------------------------------------
// CA (8A-02)
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn store_8a02_two_servers_on_an_empty_database_end_with_one_active_ca() {
    let (t, db) = setup().await;
    let owner = t.owner().await;
    let sup = t.superuser().await;
    let (first_id, second_id) = (Uuid::now_v7(), Uuid::now_v7());
    let reader = db.client().await.unwrap();
    assert_eq!(get_active_ca(&reader).await.unwrap(), None);

    // Server one inserts and has not committed. Server two reads nothing, tries to insert, and
    // waits on the unique index (`pki_ca_one_active_key`).
    let mut conn1 = db.client().await.unwrap();
    let tx1 = begin(&mut conn1).await.unwrap();
    let (row1, created1) = insert_ca_if_absent(&tx1, &ca(first_id, 1)).await.unwrap();
    assert!(created1);
    assert_eq!(row1.id, first_id);

    let db2 = db.clone();
    let second = tokio::spawn(async move {
        let mut conn = db2.client().await.unwrap();
        let tx = begin(&mut conn).await.unwrap();
        let out = insert_ca_if_absent(&tx, &ca(second_id, 2)).await.unwrap();
        commit(tx).await.unwrap();
        out
    });
    wait_for_a_blocked_statement(&sup, &t.name).await;
    commit(tx1).await.unwrap();

    // The loser opens the winner's row: same id, same sealed bytes, `created` false.
    let (row2, created2) = second.await.unwrap();
    assert!(!created2);
    assert_eq!(row2.id, first_id);
    assert_eq!(row2.key_ciphertext, vec![1u8; 60]);
    let active: i64 = owner
        .query_one("SELECT count(*) FROM pki_ca WHERE retired_at IS NULL", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(active, 1, "exactly one active CA");
    let total: i64 = owner
        .query_one("SELECT count(*) FROM pki_ca", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(total, 1, "the loser made no row");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn store_8a02_a_later_start_opens_the_existing_ca_and_never_replaces_it() {
    let (t, db) = setup().await;
    let first = Uuid::now_v7();
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    assert!(insert_ca_if_absent(&tx, &ca(first, 1)).await.unwrap().1);
    commit(tx).await.unwrap();

    let tx = begin(&mut conn).await.unwrap();
    let (row, created) = insert_ca_if_absent(&tx, &ca(Uuid::now_v7(), 9))
        .await
        .unwrap();
    commit(tx).await.unwrap();
    assert!(!created);
    assert_eq!(row.id, first);
    assert_eq!(row.key_ciphertext, vec![1u8; 60]);

    // A retired CA is not active: the next start may make one (ADR-0026, a lost master key).
    t.owner()
        .await
        .execute("UPDATE pki_ca SET retired_at = now()", &[])
        .await
        .unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let (row, created) = insert_ca_if_absent(&tx, &ca(Uuid::now_v7(), 2))
        .await
        .unwrap();
    commit(tx).await.unwrap();
    assert!(created);
    assert_ne!(row.id, first);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_ca_row_never_prints_its_sealed_bytes() {
    let (_t, db) = setup().await;
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let (row, _) = insert_ca_if_absent(&tx, &ca(Uuid::now_v7(), 7))
        .await
        .unwrap();
    commit(tx).await.unwrap();
    let shown = format!("{row:?} {row:#?}");
    assert!(shown.contains("<sealed>"), "{shown}");
    assert!(!shown.contains("[7, 7"), "{shown}");
}

// ---------------------------------------------------------------------------------------------
// Tokens (8A-14, 8A-15, 8A-16, 8A-32)
// ---------------------------------------------------------------------------------------------

struct World {
    db: Arc<Db>,
    owner: Session,
    org: Uuid,
    ws: Uuid,
    /// A member of the organization with a role at the organization.
    creator: Uuid,
    /// Last: fields drop in order, and the database goes after the pool and the session.
    t: TestDb,
}

async fn world() -> World {
    let (t, db) = setup().await;
    let owner = t.owner().await;
    let org = seed_org(&owner, "acme").await;
    let ws = seed_workspace(&owner, org, "w1").await;
    let creator = seed_user(&owner, "creator@example.test").await;
    member(&owner, creator, org, None, "admin").await;
    World {
        db,
        owner,
        org,
        ws,
        creator,
        t,
    }
}

impl World {
    fn token(&self, hash: &'static str) -> Token<'static> {
        Token {
            org: self.org,
            ws: None,
            kind: NodeKind::Personal,
            owner: Some(self.creator),
            reenroll: None,
            by: self.creator,
            hash,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn store_8a14_an_unknown_used_or_expired_token_gives_nothing() {
    let w = world().await;
    let (live, expired) = (hash(1), hash(2));
    make_token(&w.db, &w.token(Box::leak(live.clone().into_boxed_str()))).await;
    make_token(&w.db, &w.token(Box::leak(expired.clone().into_boxed_str()))).await;
    w.owner
        .execute(
            "UPDATE enrollment_token SET expires_at = now() - interval '1 second' WHERE token_hash = $1",
            &[&expired],
        )
        .await
        .unwrap();

    // The closure is not called for a token the UPDATE does not return.
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    for h in [hash(99), expired.clone()] {
        let out =
            update_enrollment_token_used(&tx, &h, |_| panic!("policy ran for a refused token"))
                .await
                .unwrap();
        assert_eq!(out, TokenUse::Refused, "{h}");
    }
    commit(tx).await.unwrap();
    assert!(
        used_at_is_null(&w.owner, &expired).await,
        "an expired token is not stamped"
    );

    assert!(matches!(use_token(&w.db, &live).await, TokenUse::Used(_)));
    // Used once: the same secret is refused now, whoever asks.
    assert_eq!(use_token(&w.db, &live).await, TokenUse::Refused);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn store_8a15_two_callers_with_one_token_exactly_one_wins_while_the_other_waits() {
    let w = world().await;
    let h = hash(3);
    make_token(&w.db, &w.token(Box::leak(h.clone().into_boxed_str()))).await;
    let sup = w.t.superuser().await;

    let mut conn1 = w.db.client().await.unwrap();
    let tx1 = begin(&mut conn1).await.unwrap();
    let first = update_enrollment_token_used(&tx1, &h, policy)
        .await
        .unwrap();
    assert!(matches!(first, TokenUse::Used(_)));

    let (db2, h2) = (w.db.clone(), h.clone());
    let second = tokio::spawn(async move { use_token(&db2, &h2).await });
    wait_for_a_blocked_statement(&sup, &w.t.name).await;
    commit(tx1).await.unwrap();
    assert_eq!(second.await.unwrap(), TokenUse::Refused);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn store_8a15_eight_callers_at_once_get_exactly_one_certificate_worth_of_token() {
    let w = world().await;
    let h = hash(4);
    make_token(&w.db, &w.token(Box::leak(h.clone().into_boxed_str()))).await;
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let (db, h) = (w.db.clone(), h.clone());
            tokio::spawn(async move { use_token(&db, &h).await })
        })
        .collect();
    let mut used = 0;
    for task in tasks {
        if matches!(task.await.unwrap(), TokenUse::Used(_)) {
            used += 1;
        }
    }
    assert_eq!(used, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn store_8a16_a_creator_disabled_since_the_token_was_made_is_refused_and_the_token_stays_unused()
 {
    let w = world().await;
    let h = hash(5);
    make_token(&w.db, &w.token(Box::leak(h.clone().into_boxed_str()))).await;
    w.owner
        .execute(
            "UPDATE app_user SET status = 'disabled' WHERE id = $1",
            &[&w.creator],
        )
        .await
        .unwrap();
    assert_eq!(use_token(&w.db, &h).await, TokenUse::Refused);
    assert!(used_at_is_null(&w.owner, &h).await);
}

/// The recheck alone, without the help of the UPDATE predicate: the creator is active when the
/// UPDATE reads them and is disabled by a transaction that commits while the recheck waits for the
/// row lock. A recheck that only read a snapshot would let the token through.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn store_8a16_a_creator_disabled_during_the_use_is_caught_by_the_recheck_lock() {
    let w = world().await;
    let h = hash(6);
    make_token(&w.db, &w.token(Box::leak(h.clone().into_boxed_str()))).await;
    let sup = w.t.superuser().await;
    let owner2 = w.t.owner().await;

    owner2.batch_execute("BEGIN").await.unwrap();
    owner2
        .execute(
            "UPDATE app_user SET status = 'disabled' WHERE id = $1",
            &[&w.creator],
        )
        .await
        .unwrap();
    let (db2, h2) = (w.db.clone(), h.clone());
    let racing = tokio::spawn(async move { use_token(&db2, &h2).await });
    wait_for_a_blocked_statement(&sup, &w.t.name).await;
    owner2.batch_execute("COMMIT").await.unwrap();

    assert_eq!(racing.await.unwrap(), TokenUse::Refused);
    assert!(used_at_is_null(&w.owner, &h).await, "the use was undone");
}

/// 8A-32 the same, for a membership removed during the use.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn store_8a32_a_membership_removed_during_the_use_is_caught_by_the_recheck_lock() {
    let w = world().await;
    let h = hash(7);
    make_token(&w.db, &w.token(Box::leak(h.clone().into_boxed_str()))).await;
    let sup = w.t.superuser().await;
    let owner2 = w.t.owner().await;

    owner2.batch_execute("BEGIN").await.unwrap();
    owner2
        .execute("DELETE FROM membership WHERE user_id = $1", &[&w.creator])
        .await
        .unwrap();
    let (db2, h2) = (w.db.clone(), h.clone());
    let racing = tokio::spawn(async move { use_token(&db2, &h2).await });
    wait_for_a_blocked_statement(&sup, &w.t.name).await;
    owner2.batch_execute("COMMIT").await.unwrap();

    assert_eq!(racing.await.unwrap(), TokenUse::Refused);
    assert!(used_at_is_null(&w.owner, &h).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn store_8a32_a_creator_who_lost_the_permission_or_the_scope_is_refused_per_case() {
    // (case, kind, token scoped to the workspace, what happens to the world after the token was
    // made). `{creator}`, `{org}` and `{ws}` are replaced by the ids.
    let cases: [(&str, NodeKind, bool, &str); 5] = [
        (
            "organization membership removed",
            NodeKind::Personal,
            false,
            "DELETE FROM membership WHERE user_id = '{creator}'",
        ),
        (
            "shared token, installation admin flag removed",
            NodeKind::Shared,
            false,
            "UPDATE app_user SET is_installation_admin = false WHERE id = '{creator}'",
        ),
        (
            "organization archived",
            NodeKind::Personal,
            false,
            "UPDATE organization SET archived_at = now() WHERE id = '{org}'",
        ),
        (
            "workspace archived",
            NodeKind::Personal,
            true,
            "UPDATE workspace SET archived_at = now() WHERE id = '{ws}'",
        ),
        (
            "workspace membership removed, no organization role",
            NodeKind::Personal,
            true,
            "DELETE FROM membership WHERE user_id = '{creator}'",
        ),
    ];
    for (n, (case, kind, scoped, change)) in cases.into_iter().enumerate() {
        let w = world().await;
        w.owner
            .execute(
                "UPDATE app_user SET is_installation_admin = true WHERE id = $1",
                &[&w.creator],
            )
            .await
            .unwrap();
        let h: &'static str = Box::leak(hash(100 + n as u64).into_boxed_str());
        let ws = scoped.then_some(w.ws);
        if scoped {
            // The creator's only role is at the workspace.
            w.owner
                .execute("DELETE FROM membership WHERE user_id = $1", &[&w.creator])
                .await
                .unwrap();
            member(&w.owner, w.creator, w.org, ws, "maintainer").await;
        }
        make_token(
            &w.db,
            &Token {
                kind,
                owner: (kind == NodeKind::Personal).then_some(w.creator),
                ws,
                ..w.token(h)
            },
        )
        .await;
        // Before the change the token is good: a control for each case.
        {
            let mut conn = w.db.client().await.unwrap();
            let tx = begin(&mut conn).await.unwrap();
            let ok = update_enrollment_token_used(&tx, h, policy).await.unwrap();
            assert!(matches!(ok, TokenUse::Used(_)), "{case}: control");
            // dropped: rolled back, the token is unused again
        }
        assert!(
            used_at_is_null(&w.owner, h).await,
            "{case}: control rolled back"
        );

        w.owner
            .batch_execute(
                &change
                    .replace("{creator}", &w.creator.to_string())
                    .replace("{org}", &w.org.to_string())
                    .replace("{ws}", &w.ws.to_string()),
            )
            .await
            .unwrap();
        assert_eq!(use_token(&w.db, h).await, TokenUse::Refused, "{case}");
        assert!(
            used_at_is_null(&w.owner, h).await,
            "{case}: the token stays unused"
        );
        let nodes: i64 = w
            .owner
            .query_one("SELECT count(*) FROM execution_node", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(nodes, 0, "{case}");
    }
}

async fn reenroll_for_test(
    tx: &wb_store::db::Tx<'_>,
    node: Uuid,
    serial: &str,
) -> Result<bool, wb_store::StoreError> {
    let expires = OffsetDateTime::now_utc() + time::Duration::days(7);
    let key = "aa00000000000000000000000000000000000000000000000000000000000000";
    Ok(update_node_reenrolled(tx, node, serial, expires, key)
        .await?
        .is_some())
}

/// Two re-enrollment tokens of one node used at the same time. The recheck locks the node, and the
/// same transaction updates it next. With a share lock both transactions pass the recheck and then
/// wait for each other (deadlock, `40P01`); with `FOR NO KEY UPDATE` the second waits at the
/// recheck, then runs after the first has committed: the node ends with the second serial.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn store_8a15_two_reenrollments_of_one_node_do_not_deadlock_and_run_in_order() {
    let w = world().await;
    let sup = w.t.superuser().await;
    let node = Uuid::now_v7();
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    insert_node(
        &tx,
        &new_node(node, w.org, NodeKind::Personal, Some(w.creator), SERIAL_1),
    )
    .await
    .unwrap();
    commit(tx).await.unwrap();
    let (h1, h2): (&'static str, &'static str) = (
        Box::leak(hash(20).into_boxed_str()),
        Box::leak(hash(21).into_boxed_str()),
    );
    for h in [h1, h2] {
        make_token(
            &w.db,
            &Token {
                reenroll: Some(node),
                ..w.token(h)
            },
        )
        .await;
    }
    let mut conn1 = w.db.client().await.unwrap();
    let tx1 = begin(&mut conn1).await.unwrap();
    assert!(matches!(
        update_enrollment_token_used(&tx1, h1, policy)
            .await
            .unwrap(),
        TokenUse::Used(_)
    ));
    let db2 = w.db.clone();
    let second = tokio::spawn(async move {
        let mut conn = db2.client().await.unwrap();
        let tx = begin(&mut conn).await.unwrap();
        let used = update_enrollment_token_used(&tx, h2, policy).await?;
        let done =
            matches!(used, TokenUse::Used(_)) && reenroll_for_test(&tx, node, SERIAL_2).await?;
        commit(tx).await?;
        Ok::<_, wb_store::StoreError>(done)
    });
    wait_for_a_blocked_statement(&sup, &w.t.name).await;
    assert!(
        reenroll_for_test(&tx1, node, "03cccccccccccccccccccccccccccccc")
            .await
            .unwrap()
    );
    commit(tx1).await.unwrap();

    assert!(
        second
            .await
            .unwrap()
            .expect("no database error, no deadlock")
    );
    let serial: String = w
        .owner
        .query_one(
            "SELECT cert_serial FROM execution_node WHERE id = $1",
            &[&node],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(serial, SERIAL_2, "the second re-enrollment ran last");
}

/// Only a personal node has an owner. A shared node whose `owner_user_id` is set (never made by the
/// code, but the column allows it) gives that user no right: not to see it, not to enable it, and
/// the policy function is not told they own it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn store_8a26_a_shared_node_with_an_owner_column_gives_the_owner_no_right() {
    let w = world().await;
    let stray = seed_user(&w.owner, "stray@example.test").await;
    let node = disabled_node(&w, NodeKind::Shared, None, Some(stray), -60).await;
    w.owner
        .execute(
            "UPDATE execution_node SET owner_user_id = $2 WHERE id = $1",
            &[&node, &stray],
        )
        .await
        .unwrap();
    let conn = w.db.client().await.unwrap();
    assert!(
        get_node_visible(&conn, stray, node)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        list_nodes_visible(&conn, stray, None, 10)
            .await
            .unwrap()
            .is_empty()
    );
    // The same user disabled it, so the owner rule would lift it if it counted for a shared node.
    assert_eq!(
        enable(&w.db, node, stray, false).await,
        EnableOutcome::NotPermitted
    );
    assert_eq!(node_state(&w.owner, node).await.0, "disabled");

    // A membership still shows it (the control: the node is visible to those who may read it).
    assert!(
        get_node_visible(&conn, w.creator, node)
            .await
            .unwrap()
            .is_some()
    );

    // The re-enrollment recheck hands the policy function no owner for a shared node.
    let h: &'static str = Box::leak(hash(22).into_boxed_str());
    make_token(
        &w.db,
        &Token {
            kind: NodeKind::Shared,
            owner: None,
            reenroll: Some(node),
            ..w.token(h)
        },
    )
    .await;
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let seen = std::cell::RefCell::new(None);
    update_enrollment_token_used(&tx, h, |g| {
        *seen.borrow_mut() = g.reenroll_node.as_ref().map(|n| (n.kind, n.owner_user_id));
        false
    })
    .await
    .unwrap();
    assert_eq!(seen.into_inner(), Some((NodeKind::Shared, None)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn store_8a32_a_reenrollment_token_is_rechecked_against_the_node_owner() {
    let w = world().await;
    let other = seed_user(&w.owner, "other@example.test").await;
    member(&w.owner, other, w.org, None, "viewer").await;
    let node = seed_node(&w.owner, w.org).await;
    w.owner
        .execute(
            "UPDATE execution_node SET kind = 'personal', owner_user_id = $2 WHERE id = $1",
            &[&node, &w.creator],
        )
        .await
        .unwrap();
    let h: &'static str = Box::leak(hash(8).into_boxed_str());
    make_token(
        &w.db,
        &Token {
            reenroll: Some(node),
            ..w.token(h)
        },
    )
    .await;
    // The node changes hands before the token is used: the creator is no longer its owner.
    w.owner
        .execute(
            "UPDATE execution_node SET owner_user_id = $2 WHERE id = $1",
            &[&node, &other],
        )
        .await
        .unwrap();
    assert_eq!(use_token(&w.db, h).await, TokenUse::Refused);
    assert!(used_at_is_null(&w.owner, h).await);
}

/// The refusal by the policy function is a savepoint: the caller's transaction goes on and can
/// still commit (for the audit record of the refusal).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_policy_refusal_leaves_the_transaction_usable_and_a_yes_keeps_the_use() {
    let w = world().await;
    let (no, yes) = (hash(9), hash(10));
    make_token(&w.db, &w.token(Box::leak(no.clone().into_boxed_str()))).await;
    make_token(&w.db, &w.token(Box::leak(yes.clone().into_boxed_str()))).await;
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    assert_eq!(
        update_enrollment_token_used(&tx, &no, |_| false)
            .await
            .unwrap(),
        TokenUse::Refused
    );
    let used = update_enrollment_token_used(&tx, &yes, |_| true)
        .await
        .unwrap();
    let TokenUse::Used(row) = used else {
        panic!("a yes keeps the use")
    };
    assert_eq!((row.created_by, row.organization_id), (w.creator, w.org));
    assert_eq!(row.node_kind, NodeKind::Personal);
    commit(tx).await.unwrap();
    assert!(used_at_is_null(&w.owner, &no).await);
    assert!(!used_at_is_null(&w.owner, &yes).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_grant_carries_the_roles_at_the_organization_and_the_workspace() {
    let w = world().await;
    member(&w.owner, w.creator, w.org, Some(w.ws), "viewer").await;
    let h: &'static str = Box::leak(hash(11).into_boxed_str());
    make_token(
        &w.db,
        &Token {
            ws: Some(w.ws),
            ..w.token(h)
        },
    )
    .await;
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let seen = std::cell::RefCell::new(None);
    update_enrollment_token_used(&tx, h, |g| {
        *seen.borrow_mut() = Some((g.org_role, g.workspace_role, g.is_installation_admin));
        true
    })
    .await
    .unwrap();
    assert_eq!(
        seen.into_inner(),
        Some((Some(MemberRole::Admin), Some(MemberRole::Viewer), false))
    );
}

// ---------------------------------------------------------------------------------------------
// Enroll and re-enroll
// ---------------------------------------------------------------------------------------------

fn new_node<'a>(
    id: Uuid,
    org: Uuid,
    kind: NodeKind,
    owner: Option<Uuid>,
    serial: &'a str,
) -> NewNode<'a> {
    NewNode {
        id,
        organization_id: org,
        workspace_id: None,
        name: "build-host",
        kind,
        owner_user_id: owner,
        cert_serial: serial,
        cert_expires_at: OffsetDateTime::now_utc() + time::Duration::days(7),
        pubkey_sha256: "ab00000000000000000000000000000000000000000000000000000000000000",
        daemon_version: "0.1.0",
        os: "linux",
        arch: "x86_64",
    }
}

const SERIAL_1: &str = "01aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SERIAL_2: &str = "02bbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enroll_makes_a_personal_node_online_and_a_shared_node_pending() {
    let w = world().await;
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let (p, s) = (Uuid::now_v7(), Uuid::now_v7());
    let personal = insert_node(
        &tx,
        &new_node(p, w.org, NodeKind::Personal, Some(w.creator), SERIAL_1),
    )
    .await
    .unwrap();
    let shared = insert_node(&tx, &new_node(s, w.org, NodeKind::Shared, None, SERIAL_2))
        .await
        .unwrap();
    assert!(insert_node_stream(&tx, p, w.org).await.unwrap());
    commit(tx).await.unwrap();
    assert_eq!(personal.status, NodeStatus::Online);
    assert_eq!(shared.status, NodeStatus::Pending);
    assert!(personal.enrolled_at.is_some() && shared.enrolled_at.is_some());
    assert_eq!(personal.owner_user_id, Some(w.creator));
    assert_eq!(shared.owner_user_id, None);
    assert!(!personal.disabled_automatically);
    assert_eq!(personal.pubkey_sha256.as_deref().map(str::len), Some(64));
    let serial: String = w
        .owner
        .query_one(
            "SELECT cert_serial FROM execution_node WHERE id = $1",
            &[&p],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(serial, SERIAL_1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_token_records_the_node_it_made() {
    let w = world().await;
    let h: &'static str = Box::leak(hash(12).into_boxed_str());
    make_token(&w.db, &w.token(h)).await;
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let TokenUse::Used(token) = update_enrollment_token_used(&tx, h, policy).await.unwrap() else {
        panic!("a live token")
    };
    let id = Uuid::now_v7();
    insert_node(
        &tx,
        &new_node(id, w.org, token.node_kind, token.owner_user_id, SERIAL_1),
    )
    .await
    .unwrap();
    update_enrollment_token_node(&tx, token.id, id)
        .await
        .unwrap();
    commit(tx).await.unwrap();
    let by: Option<Uuid> = w
        .owner
        .query_one(
            "SELECT used_by_node_id FROM enrollment_token WHERE token_hash = $1",
            &[&h],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(by, Some(id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reenroll_sets_the_new_serial_clears_activation_and_never_lifts_disabled() {
    let w = world().await;
    let id = Uuid::now_v7();
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    insert_node(&tx, &new_node(id, w.org, NodeKind::Shared, None, SERIAL_1))
        .await
        .unwrap();
    commit(tx).await.unwrap();
    w.owner
        .execute(
            "UPDATE execution_node SET status = 'online', activated_at = now(), activated_by = $2,
                    prev_cert_serial = '07cccccccccccccccccccccccccccccc', cert_first_used_at = now()
             WHERE id = $1",
            &[&id, &w.creator],
        )
        .await
        .unwrap();
    let expires = OffsetDateTime::now_utc() + time::Duration::days(7);
    let new_hash = "cd00000000000000000000000000000000000000000000000000000000000000";
    let tx = begin(&mut conn).await.unwrap();
    let row = update_node_reenrolled(&tx, id, SERIAL_2, expires, new_hash)
        .await
        .unwrap()
        .expect("the node");
    commit(tx).await.unwrap();
    assert_eq!(
        row.status,
        NodeStatus::Pending,
        "a shared node goes back to pending"
    );
    assert_eq!(row.pubkey_sha256.as_deref(), Some(new_hash));
    let stored = w
        .owner
        .query_one(
            "SELECT cert_serial, prev_cert_serial, cert_first_used_at, activated_at, activated_by
             FROM execution_node WHERE id = $1",
            &[&id],
        )
        .await
        .unwrap();
    assert_eq!(stored.get::<_, String>(0), SERIAL_2);
    assert_eq!(
        stored.get::<_, Option<String>>(1),
        None,
        "the previous serial is cleared"
    );
    assert!(stored.get::<_, Option<OffsetDateTime>>(2).is_none());
    assert!(stored.get::<_, Option<OffsetDateTime>>(3).is_none());
    assert!(stored.get::<_, Option<Uuid>>(4).is_none());

    // Never lifts disabled.
    w.owner
        .execute("UPDATE execution_node SET status = 'disabled', disabled_by = $2, disabled_at = now() WHERE id = $1", &[&id, &w.creator])
        .await
        .unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let row = update_node_reenrolled(&tx, id, SERIAL_1, expires, new_hash)
        .await
        .unwrap()
        .unwrap();
    commit(tx).await.unwrap();
    assert_eq!(row.status, NodeStatus::Disabled);

    let tx = begin(&mut conn).await.unwrap();
    assert_eq!(
        update_node_reenrolled(&tx, Uuid::now_v7(), SERIAL_1, expires, new_hash)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reenroll_puts_a_personal_node_back_online() {
    let w = world().await;
    let id = Uuid::now_v7();
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    insert_node(
        &tx,
        &new_node(id, w.org, NodeKind::Personal, Some(w.creator), SERIAL_1),
    )
    .await
    .unwrap();
    commit(tx).await.unwrap();
    w.owner
        .execute(
            "UPDATE execution_node SET status = 'unreachable' WHERE id = $1",
            &[&id],
        )
        .await
        .unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let row = update_node_reenrolled(
        &tx,
        id,
        SERIAL_2,
        OffsetDateTime::now_utc() + time::Duration::days(7),
        "ef00000000000000000000000000000000000000000000000000000000000000",
    )
    .await
    .unwrap()
    .unwrap();
    commit(tx).await.unwrap();
    assert_eq!(row.status, NodeStatus::Online);
}

// ---------------------------------------------------------------------------------------------
// Enable (8C-27, 8C-28; the condition of 08 section 10)
// ---------------------------------------------------------------------------------------------

async fn enable(db: &Db, node: Uuid, actor: Uuid, can_revoke: bool) -> EnableOutcome {
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let out = update_node_enabled(&tx, node, actor, can_revoke)
        .await
        .unwrap();
    commit(tx).await.unwrap();
    out
}

async fn node_state(owner: &Session, node: Uuid) -> (String, Option<Uuid>, bool) {
    let r = owner
        .query_one(
            "SELECT status, disabled_by, disabled_at IS NULL FROM execution_node WHERE id = $1",
            &[&node],
        )
        .await
        .unwrap();
    (r.get(0), r.get(1), r.get(2))
}

/// A disabled node. `by`: `Some(user)` a person, `None` the system. `enrolled_gap_seconds` is
/// `enrolled_at - disabled_at`: negative means the node was enrolled before it was disabled.
async fn disabled_node(
    w: &World,
    kind: NodeKind,
    owner: Option<Uuid>,
    by: Option<Uuid>,
    enrolled_gap_seconds: i64,
) -> Uuid {
    let id = Uuid::now_v7();
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    insert_node(&tx, &new_node(id, w.org, kind, owner, SERIAL_1))
        .await
        .unwrap();
    commit(tx).await.unwrap();
    w.owner
        .execute(
            "UPDATE execution_node SET status = 'disabled', disabled_by = $2,
                    disabled_at = now(), enrolled_at = now() + $3::bigint * interval '1 second',
                    activated_at = now(), activated_by = $4
             WHERE id = $1",
            &[&id, &by, &enrolled_gap_seconds, &w.creator],
        )
        .await
        .unwrap();
    id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_that_is_not_disabled_answers_not_disabled() {
    let w = world().await;
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let id = Uuid::now_v7();
    insert_node(
        &tx,
        &new_node(id, w.org, NodeKind::Personal, Some(w.creator), SERIAL_1),
    )
    .await
    .unwrap();
    commit(tx).await.unwrap();
    assert_eq!(
        enable(&w.db, id, w.creator, true).await,
        EnableOutcome::NotDisabled
    );
    assert_eq!(
        enable(&w.db, Uuid::now_v7(), w.creator, true).await,
        EnableOutcome::NotDisabled
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_manual_disable_is_lifted_by_a_revoke_holder_and_clears_the_activation() {
    let w = world().await;
    let admin = w.creator;
    for (kind, owner, want) in [
        (NodeKind::Shared, None, NodeStatus::Pending),
        (NodeKind::Personal, Some(admin), NodeStatus::Online),
    ] {
        // Enrolled before it was disabled: still lifted, because a person disabled it.
        let id = disabled_node(&w, kind, owner, Some(admin), -60).await;
        let EnableOutcome::Enabled(row) = enable(&w.db, id, admin, true).await else {
            panic!("a revoke holder lifts a manual disable");
        };
        assert_eq!(row.status, want, "{kind:?}");
        assert!(!row.disabled_automatically);
        let (_, by, disabled_at_null) = node_state(&w.owner, id).await;
        assert!(by.is_none() && disabled_at_null, "disable fields cleared");
        let activated: Option<OffsetDateTime> = w
            .owner
            .query_one(
                "SELECT activated_at FROM execution_node WHERE id = $1",
                &[&id],
            )
            .await
            .unwrap()
            .get(0);
        assert!(
            activated.is_none(),
            "T-23: a shared node must be activated again"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_lifts_only_their_own_disable() {
    let w = world().await;
    let owner_user = seed_user(&w.owner, "node-owner@example.test").await;
    let stranger = seed_user(&w.owner, "stranger@example.test").await;
    let own = disabled_node(
        &w,
        NodeKind::Personal,
        Some(owner_user),
        Some(owner_user),
        -60,
    )
    .await;
    let by_admin = disabled_node(
        &w,
        NodeKind::Personal,
        Some(owner_user),
        Some(w.creator),
        -60,
    )
    .await;
    let automatic = disabled_node(&w, NodeKind::Personal, Some(owner_user), None, 60).await;

    assert_eq!(
        enable(&w.db, own, stranger, false).await,
        EnableOutcome::NotPermitted
    );
    assert!(matches!(
        enable(&w.db, own, owner_user, false).await,
        EnableOutcome::Enabled(_)
    ));
    // An administrator's disable and an automatic one are beyond the owner, enrolled again or not.
    assert_eq!(
        enable(&w.db, by_admin, owner_user, false).await,
        EnableOutcome::NotPermitted
    );
    assert_eq!(
        enable(&w.db, automatic, owner_user, false).await,
        EnableOutcome::NotPermitted
    );
    assert_eq!(node_state(&w.owner, by_admin).await.0, "disabled");
    assert_eq!(node_state(&w.owner, automatic).await.0, "disabled");
}

/// 8C-27 and 8C-28 at the store level: the enable condition. A disable by the system leaves
/// `disabled_by` empty; it is lifted only once the node was enrolled again (`enrolled_at >
/// disabled_at`), because its key may have been copied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn store_8c27_an_automatic_disable_is_not_lifted_until_the_node_is_enrolled_again() {
    let w = world().await;
    for kind in [NodeKind::Personal, NodeKind::Shared] {
        let owner = (kind == NodeKind::Personal).then_some(w.creator);
        // Enrolled 60 s before it was disabled (the normal case): refused, nothing changes.
        let id = disabled_node(&w, kind, owner, None, -60).await;
        assert_eq!(
            enable(&w.db, id, w.creator, true).await,
            EnableOutcome::ReenrollRequired,
            "{kind:?}"
        );
        assert_eq!(
            node_state(&w.owner, id).await,
            ("disabled".to_owned(), None, false)
        );
        // Enrolled again: `update_node_reenrolled` stamps `enrolled_at = now()` in a later
        // transaction, and keeps it disabled.
        let mut conn = w.db.client().await.unwrap();
        let tx = begin(&mut conn).await.unwrap();
        let row = update_node_reenrolled(
            &tx,
            id,
            SERIAL_2,
            OffsetDateTime::now_utc() + time::Duration::days(7),
            "aa00000000000000000000000000000000000000000000000000000000000000",
        )
        .await
        .unwrap()
        .unwrap();
        commit(tx).await.unwrap();
        assert_eq!(
            row.status,
            NodeStatus::Disabled,
            "enrolling again never lifts disabled"
        );
        assert!(row.disabled_automatically);
        let EnableOutcome::Enabled(row) = enable(&w.db, id, w.creator, true).await else {
            panic!("{kind:?}: enrolled again, then lifted");
        };
        assert!(!row.disabled_automatically);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automatic_disable_with_no_enrollment_time_is_never_lifted() {
    let w = world().await;
    let id = disabled_node(&w, NodeKind::Personal, Some(w.creator), None, 60).await;
    w.owner
        .execute(
            "UPDATE execution_node SET enrolled_at = NULL WHERE id = $1",
            &[&id],
        )
        .await
        .unwrap();
    assert_eq!(
        enable(&w.db, id, w.creator, true).await,
        EnableOutcome::ReenrollRequired
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_disable_that_changed_hands_during_the_call_answers_not_permitted() {
    // The caller read `disabled_by = owner`, then an administrator replaced it before the UPDATE:
    // the recheck on the stored row refuses the owner (T-15).
    let w = world().await;
    let owner_user = seed_user(&w.owner, "owner2@example.test").await;
    let id = disabled_node(
        &w,
        NodeKind::Personal,
        Some(owner_user),
        Some(w.creator),
        -60,
    )
    .await;
    assert_eq!(
        enable(&w.db, id, owner_user, false).await,
        EnableOutcome::NotPermitted
    );
}

// ---------------------------------------------------------------------------------------------
// Lists and reads filtered by membership (8A-25, 8A-26)
// ---------------------------------------------------------------------------------------------

struct Fleet {
    w: World,
    org_node: Uuid,
    ws_node: Uuid,
    personal: Uuid,
    other_org_node: Uuid,
    ws_member: Uuid,
    org_member: Uuid,
    node_owner: Uuid,
    outsider: Uuid,
}

async fn fleet() -> Fleet {
    let w = world().await;
    let other_org = seed_org(&w.owner, "beta").await;
    let ws_member = seed_user(&w.owner, "wsm@example.test").await;
    let org_member = seed_user(&w.owner, "orgm@example.test").await;
    let node_owner = seed_user(&w.owner, "nodeowner@example.test").await;
    let outsider = seed_user(&w.owner, "out@example.test").await;
    member(&w.owner, ws_member, w.org, Some(w.ws), "viewer").await;
    member(&w.owner, org_member, w.org, None, "viewer").await;
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let org_node = Uuid::now_v7();
    insert_node(
        &tx,
        &new_node(org_node, w.org, NodeKind::Shared, None, SERIAL_1),
    )
    .await
    .unwrap();
    let ws_node = Uuid::now_v7();
    insert_node(
        &tx,
        &NewNode {
            workspace_id: Some(w.ws),
            ..new_node(ws_node, w.org, NodeKind::Shared, None, SERIAL_2)
        },
    )
    .await
    .unwrap();
    let personal = Uuid::now_v7();
    insert_node(
        &tx,
        &new_node(
            personal,
            w.org,
            NodeKind::Personal,
            Some(node_owner),
            "03dddddddddddddddddddddddddddddd",
        ),
    )
    .await
    .unwrap();
    let other_org_node = Uuid::now_v7();
    insert_node(
        &tx,
        &new_node(
            other_org_node,
            other_org,
            NodeKind::Shared,
            None,
            "04eeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
        ),
    )
    .await
    .unwrap();
    commit(tx).await.unwrap();
    Fleet {
        w,
        org_node,
        ws_node,
        personal,
        other_org_node,
        ws_member,
        org_member,
        node_owner,
        outsider,
    }
}

async fn ids_for(db: &Db, user: Uuid) -> Vec<Uuid> {
    let conn = db.client().await.unwrap();
    let mut ids: Vec<Uuid> = list_nodes_visible(&conn, user, None, 100)
        .await
        .unwrap()
        .iter()
        .map(|n| n.id)
        .collect();
    ids.sort();
    ids
}

fn sorted(mut v: Vec<Uuid>) -> Vec<Uuid> {
    v.sort();
    v
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn store_8a25_a_list_holds_only_the_nodes_of_the_callers_scopes() {
    let f = fleet().await;
    let db = &f.w.db;
    // An organization member: every node of the organization, none of another.
    assert_eq!(
        ids_for(db, f.org_member).await,
        sorted(vec![f.org_node, f.ws_node, f.personal])
    );
    // The creator is an organization admin: the same.
    assert_eq!(
        ids_for(db, f.w.creator).await,
        sorted(vec![f.org_node, f.ws_node, f.personal])
    );
    // A workspace member: the nodes of that workspace only (an organization-wide node and a
    // personal node without workspace are outside the scope chain of their role).
    assert_eq!(ids_for(db, f.ws_member).await, vec![f.ws_node]);
    // The owner of a personal node sees it, and only it, with no membership.
    assert_eq!(ids_for(db, f.node_owner).await, vec![f.personal]);
    // A user with no membership anywhere sees nothing, and nobody sees the other organization.
    assert!(ids_for(db, f.outsider).await.is_empty());
    for user in [
        f.org_member,
        f.w.creator,
        f.ws_member,
        f.node_owner,
        f.outsider,
    ] {
        assert!(!ids_for(db, user).await.contains(&f.other_org_node));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn store_8a26_a_node_the_caller_cannot_see_reads_as_missing() {
    let f = fleet().await;
    let conn = f.w.db.client().await.unwrap();
    let get = |user, node| {
        let conn = &conn;
        async move { get_node_visible(conn, user, node).await.unwrap() }
    };
    assert_eq!(get(f.org_member, f.org_node).await.unwrap().id, f.org_node);
    assert!(get(f.outsider, f.org_node).await.is_none());
    assert!(get(f.ws_member, f.org_node).await.is_none());
    assert!(get(f.org_member, f.other_org_node).await.is_none());
    // Missing and invisible are the same answer.
    assert!(get(f.org_member, Uuid::now_v7()).await.is_none());
    assert_eq!(get(f.node_owner, f.personal).await.unwrap().id, f.personal);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archived_organization_or_workspace_hides_its_nodes() {
    let f = fleet().await;
    f.w.owner
        .execute(
            "UPDATE workspace SET archived_at = now() WHERE id = $1",
            &[&f.w.ws],
        )
        .await
        .unwrap();
    assert!(ids_for(&f.w.db, f.ws_member).await.is_empty());
    assert_eq!(
        ids_for(&f.w.db, f.org_member).await,
        sorted(vec![f.org_node, f.personal]),
        "the node of an archived workspace is hidden from everyone"
    );
    f.w.owner
        .execute(
            "UPDATE organization SET archived_at = now() WHERE id = $1",
            &[&f.w.org],
        )
        .await
        .unwrap();
    for user in [f.org_member, f.w.creator, f.node_owner] {
        assert!(ids_for(&f.w.db, user).await.is_empty());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_row_holds_no_certificate_or_key_material() {
    let f = fleet().await;
    f.w.owner
        .execute(
            "UPDATE execution_node SET prev_cert_serial = '09ffffffffffffffffffffffffffffff' WHERE id = $1",
            &[&f.org_node],
        )
        .await
        .unwrap();
    let conn = f.w.db.client().await.unwrap();
    let row = get_node_visible(&conn, f.org_member, f.org_node)
        .await
        .unwrap()
        .unwrap();
    let shown = format!("{row:?}");
    for serial in [SERIAL_1, "09ffffffffffffffffffffffffffffff"] {
        assert!(!shown.contains(serial), "{shown}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_pages_by_id_and_a_page_after_the_last_is_empty() {
    let w = world().await;
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let mut made = Vec::new();
    for i in 0..5u8 {
        let id = Uuid::now_v7();
        let serial = format!("{i:02x}{}", "a".repeat(30));
        insert_node(&tx, &new_node(id, w.org, NodeKind::Shared, None, &serial))
            .await
            .unwrap();
        made.push(id);
    }
    commit(tx).await.unwrap();
    made.sort();
    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let page = list_nodes_visible(&conn, w.creator, after, 2)
            .await
            .unwrap();
        if page.is_empty() {
            break;
        }
        assert!(page.len() <= 2);
        after = page.last().map(|n| n.id);
        seen.extend(page.into_iter().map(|n| n.id));
    }
    assert_eq!(seen, made, "every node once, id ascending");
}

// ---------------------------------------------------------------------------------------------
// Node stream
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_node_stream_is_made_once_under_the_node_id_and_its_numbers_never_repeat() {
    let w = world().await;
    let sup = w.t.superuser().await;
    let node = Uuid::now_v7();
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    insert_node(
        &tx,
        &new_node(node, w.org, NodeKind::Shared, None, SERIAL_1),
    )
    .await
    .unwrap();
    assert!(insert_node_stream(&tx, node, w.org).await.unwrap());
    assert!(
        !insert_node_stream(&tx, node, w.org).await.unwrap(),
        "a second call does nothing"
    );
    commit(tx).await.unwrap();
    let kind: (String, Option<Uuid>) = {
        let r = w
            .owner
            .query_one(
                "SELECT kind, node_id FROM event_stream WHERE stream_id = $1",
                &[&node],
            )
            .await
            .unwrap();
        (r.get(0), r.get(1))
    };
    assert_eq!(kind, ("node".to_owned(), Some(node)));
    assert_eq!(get_stream_last_seq(&conn, node).await.unwrap(), Some(0));

    // Two writers: the second waits for the row lock of the first and gets the next number.
    let mut conn1 = w.db.client().await.unwrap();
    let tx1 = begin(&mut conn1).await.unwrap();
    assert_eq!(update_stream_last_seq(&tx1, node).await.unwrap(), Some(1));
    let db2 = w.db.clone();
    let second = tokio::spawn(async move {
        let mut conn = db2.client().await.unwrap();
        let tx = begin(&mut conn).await.unwrap();
        let n = update_stream_last_seq(&tx, node).await.unwrap();
        commit(tx).await.unwrap();
        n
    });
    wait_for_a_blocked_statement(&sup, &w.t.name).await;
    commit(tx1).await.unwrap();
    assert_eq!(second.await.unwrap(), Some(2));
    assert_eq!(get_stream_last_seq(&conn, node).await.unwrap(), Some(2));

    // A rolled-back writer gives its number back: no gap.
    let tx = begin(&mut conn1).await.unwrap();
    assert_eq!(update_stream_last_seq(&tx, node).await.unwrap(), Some(3));
    drop(tx);
    assert_eq!(get_stream_last_seq(&conn, node).await.unwrap(), Some(2));
    assert_eq!(
        update_stream_last_seq(&begin(&mut conn1).await.unwrap(), Uuid::now_v7())
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        get_stream_last_seq(&conn, Uuid::now_v7()).await.unwrap(),
        None
    );
}

/// 8A-10 at the store level: enroll writes the node, its stream and `NODE_REGISTERED` as event 1,
/// in one transaction; the number comes from the stream counter, so a second event is number 2 and
/// a repeated number or event id is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn store_8a10_node_registered_is_event_1_of_the_node_stream() {
    let w = world().await;
    let node = Uuid::now_v7();
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    insert_node(
        &tx,
        &new_node(node, w.org, NodeKind::Personal, Some(w.creator), SERIAL_1),
    )
    .await
    .unwrap();
    assert!(insert_node_stream(&tx, node, w.org).await.unwrap());
    let payload =
        serde_json::json!({"kind": "personal", "ownerUserId": w.creator, "certSerial": SERIAL_1});
    let event = |seq: i64, event_id: Uuid| NewPlatformEvent {
        stream_id: node,
        seq,
        event_id,
        event_type: "NODE_REGISTERED",
        schema_version: 1,
        organization_id: w.org,
        workspace_id: None,
        node_id: Some(node),
        source_type: "platform",
        source_id: "control-plane",
        correlation_id: node,
        causation_id: None,
        occurred_at: OffsetDateTime::now_utc(),
        payload: &payload,
    };
    let seq = update_stream_last_seq(&tx, node).await.unwrap().unwrap();
    assert_eq!(seq, 1);
    insert_platform_event(&tx, &event(seq, Uuid::now_v7()))
        .await
        .unwrap();
    commit(tx).await.unwrap();

    let rows = w
        .owner
        .query(
            "SELECT seq, event_type, node_id, payload->>'kind', disposition
             FROM platform_event WHERE stream_id = $1 ORDER BY seq",
            &[&node],
        )
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<_, i64>(0), 1);
    assert_eq!(rows[0].get::<_, String>(1), "NODE_REGISTERED");
    assert_eq!(rows[0].get::<_, Option<Uuid>>(2), Some(node));
    assert_eq!(rows[0].get::<_, String>(3), "personal");
    assert_eq!(rows[0].get::<_, String>(4), "accepted");

    // The same number twice, and the same event id twice, are both refused.
    let tx = begin(&mut conn).await.unwrap();
    let err = insert_platform_event(&tx, &event(1, Uuid::now_v7()))
        .await
        .unwrap_err();
    assert!(
        matches!(err, wb_store::StoreError::UniqueViolation { .. }),
        "{err:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_stream_needs_its_node() {
    let w = world().await;
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let err = insert_node_stream(&tx, Uuid::now_v7(), w.org)
        .await
        .unwrap_err();
    assert!(
        matches!(err, wb_store::StoreError::ForeignKey { .. }),
        "{err:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_app_role_cannot_see_the_token_hash_it_never_selects() {
    // The row type has no hash field: a hash cannot reach a log through it.
    let w = world().await;
    let h: &'static str = Box::leak(hash(13).into_boxed_str());
    make_token(&w.db, &w.token(h)).await;
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let TokenUse::Used(row) = update_enrollment_token_used(&tx, h, policy).await.unwrap() else {
        panic!("live")
    };
    assert!(!format!("{row:?}").contains(h));
}

// ---- sessions (WB-008 2.10, part B) ----

const SERIAL_A: &str = "0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a";
const SERIAL_B: &str = "0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b";

/// An organization with one personal node that was enrolled an hour ago and never sent anything.
async fn session_node(t: &TestDb) -> (Session, Uuid, Uuid) {
    let owner = t.owner().await;
    let org = seed_org(&owner, "sessions").await;
    let user = seed_user(&owner, "sessions@example.com").await;
    let node = seed_node(&owner, org).await;
    owner
        .execute(
            "UPDATE execution_node SET kind = 'personal', owner_user_id = $3, status = 'online',
               cert_serial = $2, cert_expires_at = now() + interval '1 day',
               enrolled_at = now() - interval '1 hour'
             WHERE id = $1",
            &[&node, &SERIAL_A, &user],
        )
        .await
        .expect("certificate columns");
    (owner, org, node)
}

async fn verdict(db: &Db, node: Uuid, serial: &str, days: i64) -> AcceptVerdict {
    let conn = db.client().await.unwrap();
    let not_after = OffsetDateTime::now_utc() + time::Duration::days(days);
    get_node_accept(&conn, node, serial, not_after, false)
        .await
        .expect("accept check")
        .verdict
}

/// The order of the decision, and a NULL that never accepts.
#[tokio::test(flavor = "multi_thread")]
async fn the_accept_check_refuses_in_its_order_and_on_a_null() {
    use AcceptVerdict::*;
    let (t, db) = setup().await;
    let (owner, org, node) = session_node(&t).await;
    let set = async |sql: &str| {
        owner
            .execute(
                &format!("UPDATE execution_node SET {sql} WHERE id = $1"),
                &[&node],
            )
            .await
            .expect("set");
    };
    let conn = db.client().await.unwrap();
    let later = OffsetDateTime::now_utc() + time::Duration::days(1);
    let accepted = get_node_accept(&conn, node, SERIAL_A, later, false)
        .await
        .unwrap();
    assert_eq!(
        (accepted.organization_id, accepted.verdict),
        (Some(org), Accepted)
    );
    let unknown = get_node_accept(&conn, Uuid::now_v7(), SERIAL_A, later, false)
        .await
        .unwrap();
    assert_eq!(
        (unknown.organization_id, unknown.verdict),
        (None, UnknownNode)
    );
    drop(conn);

    assert_eq!(verdict(&db, node, SERIAL_B, 1).await, OtherSerial);
    // The certificate of the connection has ended, the stored one has not.
    assert_eq!(verdict(&db, node, SERIAL_A, -1).await, Expired);
    set("cert_serial = '0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b', prev_cert_serial = '0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a'").await;
    assert_eq!(
        verdict(&db, node, SERIAL_A, 1).await,
        Accepted,
        "previous, unused"
    );
    set("cert_first_used_at = now()").await;
    assert_eq!(verdict(&db, node, SERIAL_A, 1).await, SupersededAfterUse);
    assert_eq!(verdict(&db, node, SERIAL_B, 1).await, Accepted);
    set("cert_expires_at = now() - interval '1 second'").await;
    assert_eq!(
        verdict(&db, node, SERIAL_A, 1).await,
        Expired,
        "before the serial"
    );
    set("status = 'disabled'").await;
    assert_eq!(
        verdict(&db, node, SERIAL_B, -1).await,
        Disabled,
        "before all"
    );
    set("status = 'online', cert_expires_at = NULL").await;
    for days in [1, -1] {
        assert_eq!(
            verdict(&db, node, SERIAL_B, days).await,
            OtherSerial,
            "{days}"
        );
    }
    set("cert_expires_at = now() + interval '1 day', cert_serial = NULL").await;
    for serial in [SERIAL_A, SERIAL_B, ""] {
        assert_eq!(
            verdict(&db, node, serial, 1).await,
            OtherSerial,
            "{serial:?}"
        );
    }
    assert_eq!(verdict(&db, node, SERIAL_B, -1).await, OtherSerial);
}

/// `WB_HEARTBEAT_MS * WB_LEASE_HEARTBEATS` of the tests below.
const LEASE_MS: i64 = 3_000;

fn past() -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH
}

/// A heartbeat that holds the row first wins against the sweeper; a sweep that holds it first is
/// followed by exactly one return. Two connections each time.
#[tokio::test(flavor = "multi_thread")]
async fn a_heartbeat_and_a_sweep_change_the_status_once() {
    let (t, db) = setup().await;
    let (_owner, _org, node) = session_node(&t).await;
    let sup = t.superuser().await;
    let not_after = OffsetDateTime::now_utc() + time::Duration::days(1);

    // The heartbeat first: the sweeper waits for it and then finds a live node.
    let mut beat = db.client().await.unwrap();
    let tx = begin(&mut beat).await.unwrap();
    get_node_accept(&tx, node, SERIAL_A, not_after, true)
        .await
        .unwrap();
    update_node_heartbeat(&tx, node, None).await.unwrap();
    let sweep = tokio::spawn(sweep_one(db.clone(), node));
    wait_for_a_blocked_statement(&sup, &t.name).await;
    commit(tx).await.unwrap();
    assert!(!sweep.await.unwrap(), "the heartbeat won");

    // Two sweeps: the second waits for the first and then changes nothing.
    let owner = t.owner().await;
    owner
        .execute(
            "UPDATE execution_node SET last_heartbeat_at = now() - interval '1 minute'",
            &[],
        )
        .await
        .unwrap();
    let mut first = db.client().await.unwrap();
    let tx = begin(&mut first).await.unwrap();
    assert!(
        update_node_unreachable(&tx, node, LEASE_MS, past(), past())
            .await
            .unwrap()
            .is_some()
    );
    let second = tokio::spawn(sweep_one(db.clone(), node));
    wait_for_a_blocked_statement(&sup, &t.name).await;
    commit(tx).await.unwrap();
    assert!(!second.await.unwrap(), "already unreachable");

    // Two returns: one of them makes the change.
    let mut first = db.client().await.unwrap();
    let tx = begin(&mut first).await.unwrap();
    assert!(update_node_online(&tx, node).await.unwrap().is_some());
    let other = db.clone();
    let second = tokio::spawn(async move {
        let mut conn = other.client().await.unwrap();
        let tx = begin(&mut conn).await.unwrap();
        let changed = update_node_online(&tx, node).await.unwrap().is_some();
        commit(tx).await.unwrap();
        changed
    });
    wait_for_a_blocked_statement(&sup, &t.name).await;
    commit(tx).await.unwrap();
    assert!(!second.await.unwrap(), "already online");
}

async fn sweep_one(db: Arc<Db>, node: Uuid) -> bool {
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let changed = update_node_unreachable(&tx, node, LEASE_MS, past(), past())
        .await
        .unwrap()
        .is_some();
    commit(tx).await.unwrap();
    changed
}

/// ADR-0018 point 2: until the grace ends, a node without a heartbeat since it started is left.
#[tokio::test(flavor = "multi_thread")]
async fn the_grace_skips_a_node_that_has_not_been_heard_since() {
    let (t, db) = setup().await;
    let (owner, org, node) = session_node(&t).await;
    let conn = db.client().await.unwrap();
    let now = get_database_time(&conn).await.unwrap();
    let ahead = now + time::Duration::hours(1);
    let sweep = async |until, from| {
        let mut conn = db.client().await.unwrap();
        let tx = begin(&mut conn).await.unwrap();
        // Rolled back: each case starts from `online`.
        update_node_unreachable(&tx, node, LEASE_MS, until, from)
            .await
            .unwrap()
            .map(|(organization, _)| organization)
    };
    assert_eq!(list_nodes_silent(&conn, LEASE_MS).await.unwrap(), [node]);
    assert_eq!(sweep(ahead, now).await, None, "never heard, in the grace");
    assert_eq!(sweep(past(), now).await, Some(org), "the grace is over");
    owner
        .execute(
            "UPDATE execution_node SET last_heartbeat_at = now() - interval '10 seconds'",
            &[],
        )
        .await
        .unwrap();
    let before = now - time::Duration::minutes(1);
    assert_eq!(
        sweep(ahead, before).await,
        Some(org),
        "heard since the start"
    );
    assert_eq!(sweep(ahead, now).await, None, "not heard since the start");
    // A lease that is not over, and a status other than `online`.
    owner
        .execute("UPDATE execution_node SET last_heartbeat_at = now()", &[])
        .await
        .unwrap();
    assert_eq!(sweep(past(), past()).await, None);
    assert!(list_nodes_silent(&conn, LEASE_MS).await.unwrap().is_empty());
    owner
        .execute(
            "UPDATE execution_node SET status = 'pending', last_heartbeat_at = NULL",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(sweep(past(), past()).await, None, "never a pending node");
    assert_eq!(
        count_nodes_by_status(&conn).await.unwrap(),
        [(NodeStatus::Pending, 1)]
    );
    assert_eq!(
        get_node_status(&conn, node).await.unwrap(),
        Some(NodeStatus::Pending)
    );
}

/// The `Hello`, the heartbeat and the capability set, as the session stores them.
#[tokio::test(flavor = "multi_thread")]
async fn a_hello_a_heartbeat_and_a_report_replace_what_was_stored() {
    let (t, db) = setup().await;
    let (owner, _org, node) = session_node(&t).await;
    let boot = Uuid::now_v7();
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let hello = NodeHello {
        boot_id: boot,
        daemon_version: "0.1.0",
        protocol_version: "1",
        capacity_total: 3,
        capacity_used: 1,
    };
    update_node_hello(&tx, node, &hello).await.unwrap();
    // Another serial than the current one does not mark it used.
    update_node_first_use(&tx, node, SERIAL_B).await.unwrap();
    let report = [
        ("host/os".to_owned(), serde_json::json!("linux")),
        ("x".to_owned(), serde_json::json!({ "n": [1, null] })),
    ];
    update_node_capabilities(&tx, node, &report).await.unwrap();
    commit(tx).await.unwrap();
    let row = owner
        .query_one(
            "SELECT last_boot_id, cert_first_used_at IS NULL, capacity_total, capacity_used,
                    (SELECT jsonb_object_agg(key, value)::text FROM node_capability)
             FROM execution_node",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, Uuid>(0), boot);
    assert!(row.get::<_, bool>(1));
    assert_eq!((row.get::<_, i32>(2), row.get::<_, i32>(3)), (3, 1));
    let stored: serde_json::Value = serde_json::from_str(row.get(4)).unwrap();
    assert_eq!(
        stored,
        serde_json::json!({ "host/os": "linux", "x": { "n": [1, null] } })
    );

    let tx = begin(&mut conn).await.unwrap();
    update_node_first_use(&tx, node, SERIAL_A).await.unwrap();
    update_node_heartbeat(&tx, node, None).await.unwrap();
    update_node_capabilities(&tx, node, &[]).await.unwrap();
    commit(tx).await.unwrap();
    let row = owner
        .query_one(
            "SELECT cert_first_used_at IS NOT NULL, capacity_total, capacity_used,
                    (SELECT count(*) FROM node_capability)
             FROM execution_node",
            &[],
        )
        .await
        .unwrap();
    assert!(row.get::<_, bool>(0));
    assert_eq!((row.get::<_, i32>(1), row.get::<_, i32>(2)), (3, 1));
    assert_eq!(row.get::<_, i64>(3), 0);
}

// ---- activate and disable (WB-008 2.10, part C) ----

const KEY_HASH: &str = "ab00000000000000000000000000000000000000000000000000000000000000";

async fn inserted(w: &World, kind: NodeKind, owner: Option<Uuid>) -> Uuid {
    let id = Uuid::now_v7();
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    insert_node(&tx, &new_node(id, w.org, kind, owner, SERIAL_1))
        .await
        .unwrap();
    commit(tx).await.unwrap();
    id
}

async fn disable(db: &Db, node: Uuid, actor: Option<Uuid>, can_revoke: bool) -> DisableOutcome {
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let out = update_node_disabled(&tx, node, actor, can_revoke)
        .await
        .unwrap();
    commit(tx).await.unwrap();
    out
}

async fn activate(db: &Db, node: Uuid, actor: Uuid, hash: &str) -> bool {
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let out = update_node_activated(&tx, node, actor, hash).await.unwrap();
    commit(tx).await.unwrap();
    out.is_some()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn activate_takes_only_a_pending_shared_node_that_has_the_compared_key() {
    let w = world().await;
    let shared = inserted(&w, NodeKind::Shared, None).await;
    let other = "cd00000000000000000000000000000000000000000000000000000000000000";
    assert!(
        !activate(&w.db, shared, w.creator, other).await,
        "another key"
    );
    let set = async |node: Uuid, sql: &str| {
        w.owner
            .execute(
                &format!("UPDATE execution_node SET {sql} WHERE id = $1"),
                &[&node],
            )
            .await
            .unwrap();
    };
    for (change, back) in [
        ("status = 'disabled'", "status = 'pending'"),
        ("enrolled_at = NULL", "enrolled_at = now()"),
        ("activated_at = now()", "activated_at = NULL"),
    ] {
        set(shared, change).await;
        assert!(
            !activate(&w.db, shared, w.creator, KEY_HASH).await,
            "{change}"
        );
        set(shared, back).await;
    }
    let personal = inserted(&w, NodeKind::Personal, Some(w.creator)).await;
    set(personal, "status = 'pending'").await;
    assert!(!activate(&w.db, personal, w.creator, KEY_HASH).await);

    assert!(activate(&w.db, shared, w.creator, KEY_HASH).await);
    let row = w
        .owner
        .query_one(
            "SELECT status, activated_by, activated_at IS NOT NULL FROM execution_node WHERE id = $1",
            &[&shared],
        )
        .await
        .unwrap();
    assert_eq!(
        (
            row.get::<_, String>(0),
            row.get::<_, Uuid>(1),
            row.get::<_, bool>(2)
        ),
        ("online".to_owned(), w.creator, true)
    );
    assert!(!activate(&w.db, shared, w.creator, KEY_HASH).await, "twice");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_disables_only_their_own_node_without_node_revoke() {
    let w = world().await;
    let other = seed_user(&w.owner, "other@example.test").await;
    let personal = inserted(&w, NodeKind::Personal, Some(w.creator)).await;
    let shared = inserted(&w, NodeKind::Shared, None).await;
    for node in [personal, shared] {
        assert_eq!(
            disable(&w.db, node, Some(other), false).await,
            DisableOutcome::NotChanged
        );
        assert_ne!(node_state(&w.owner, node).await.0, "disabled");
    }
    let DisableOutcome::Disabled { node, at } =
        disable(&w.db, personal, Some(w.creator), false).await
    else {
        panic!("the owner disables their node");
    };
    assert_eq!(node.status, NodeStatus::Disabled);
    assert!(!node.disabled_automatically);
    let stored: OffsetDateTime = w
        .owner
        .query_one(
            "SELECT disabled_at FROM execution_node WHERE id = $1",
            &[&personal],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(at, stored);
    assert_eq!(node_state(&w.owner, personal).await.1, Some(w.creator));
    assert!(matches!(
        disable(&w.db, shared, Some(other), true).await,
        DisableOutcome::Disabled { .. }
    ));
}

/// T-15, and an automatic disable that no person can turn into a manual one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_disable_of_the_owner_is_taken_over_and_only_once() {
    let w = world().await;
    let admin = seed_user(&w.owner, "admin2@example.test").await;
    let own = inserted(&w, NodeKind::Personal, Some(w.creator)).await;
    disable(&w.db, own, Some(w.creator), false).await;
    // Neither the owner, even with `node.revoke`, nor somebody without it.
    for (actor, can_revoke) in [(w.creator, true), (w.creator, false), (admin, false)] {
        assert_eq!(
            disable(&w.db, own, Some(actor), can_revoke).await,
            DisableOutcome::NotChanged
        );
    }
    assert!(matches!(
        disable(&w.db, own, Some(admin), true).await,
        DisableOutcome::TakenOver(_)
    ));
    assert_eq!(
        node_state(&w.owner, own).await,
        ("disabled".to_owned(), Some(admin), false)
    );
    assert_eq!(
        disable(&w.db, own, Some(admin), true).await,
        DisableOutcome::NotChanged
    );
    assert_eq!(
        enable(&w.db, own, w.creator, false).await,
        EnableOutcome::NotPermitted
    );

    let system = inserted(&w, NodeKind::Personal, Some(w.creator)).await;
    let DisableOutcome::Disabled { node, .. } = disable(&w.db, system, None, false).await else {
        panic!("the system disables");
    };
    assert!(node.disabled_automatically);
    assert_eq!(
        disable(&w.db, system, Some(admin), true).await,
        DisableOutcome::NotChanged
    );
    assert_eq!(node_state(&w.owner, system).await.1, None);
}

/// The disable waits for the row first, so it sees the enable and disables the node again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_disable_behind_an_enable_of_the_owner_disables_again() {
    let w = world().await;
    let admin = seed_user(&w.owner, "admin2@example.test").await;
    let sup = w.t.superuser().await;
    let node = inserted(&w, NodeKind::Personal, Some(w.creator)).await;
    disable(&w.db, node, Some(w.creator), false).await;
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let one = update_node_enabled(&tx, node, w.creator, false)
        .await
        .unwrap();
    assert!(matches!(one, EnableOutcome::Enabled(_)), "{one:?}");
    let db = w.db.clone();
    let two = tokio::spawn(async move { disable(&db, node, Some(admin), true).await });
    wait_for_a_blocked_statement(&sup, &w.t.name).await;
    commit(tx).await.unwrap();
    let two = two.await.unwrap();
    assert!(matches!(two, DisableOutcome::Disabled { .. }), "{two:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_disables_at_once_give_one_disable() {
    let w = world().await;
    let admin = seed_user(&w.owner, "admin2@example.test").await;
    let sup = w.t.superuser().await;
    for (first, second_is_taken_over) in [(admin, false), (w.creator, true)] {
        let node = inserted(&w, NodeKind::Personal, Some(w.creator)).await;
        let mut conn = w.db.client().await.unwrap();
        let tx = begin(&mut conn).await.unwrap();
        let one = update_node_disabled(&tx, node, Some(first), first == admin)
            .await
            .unwrap();
        assert!(matches!(one, DisableOutcome::Disabled { .. }));
        let db = w.db.clone();
        let two = tokio::spawn(async move { disable(&db, node, Some(admin), true).await });
        wait_for_a_blocked_statement(&sup, &w.t.name).await;
        commit(tx).await.unwrap();
        let two = two.await.unwrap();
        if second_is_taken_over {
            assert!(matches!(two, DisableOutcome::TakenOver(_)), "{two:?}");
        } else {
            assert_eq!(two, DisableOutcome::NotChanged);
        }
    }
}

/// The heartbeat locks the row by its accept check, so one of the two sees the other's result.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_disable_and_a_heartbeat_wait_for_each_other() {
    let w = world().await;
    let sup = w.t.superuser().await;
    let later = OffsetDateTime::now_utc() + time::Duration::days(1);

    let node = inserted(&w, NodeKind::Personal, Some(w.creator)).await;
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let seen = get_node_accept(&tx, node, SERIAL_1, later, true)
        .await
        .unwrap();
    assert_eq!(seen.verdict, AcceptVerdict::Accepted);
    update_node_heartbeat(&tx, node, None).await.unwrap();
    let (db, creator) = (w.db.clone(), w.creator);
    let after = tokio::spawn(async move { disable(&db, node, Some(creator), false).await });
    wait_for_a_blocked_statement(&sup, &w.t.name).await;
    commit(tx).await.unwrap();
    assert!(matches!(
        after.await.unwrap(),
        DisableOutcome::Disabled { .. }
    ));

    let node = inserted(&w, NodeKind::Personal, Some(w.creator)).await;
    let tx = begin(&mut conn).await.unwrap();
    update_node_disabled(&tx, node, Some(creator), false)
        .await
        .unwrap();
    let db = w.db.clone();
    let heartbeat = tokio::spawn(async move {
        let mut conn = db.client().await.unwrap();
        let tx = begin(&mut conn).await.unwrap();
        get_node_accept(&tx, node, SERIAL_1, later, true)
            .await
            .unwrap()
            .verdict
    });
    wait_for_a_blocked_statement(&sup, &w.t.name).await;
    commit(tx).await.unwrap();
    assert_eq!(heartbeat.await.unwrap(), AcceptVerdict::Disabled);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_disable_and_a_re_enrollment_leave_the_node_disabled() {
    let w = world().await;
    let sup = w.t.superuser().await;
    let end = OffsetDateTime::now_utc() + time::Duration::days(1);

    // The re-enrollment first.
    let node = inserted(&w, NodeKind::Personal, Some(w.creator)).await;
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    update_node_reenrolled(&tx, node, SERIAL_2, end, KEY_HASH)
        .await
        .unwrap();
    let (db, creator) = (w.db.clone(), w.creator);
    let after = tokio::spawn(async move { disable(&db, node, Some(creator), false).await });
    wait_for_a_blocked_statement(&sup, &w.t.name).await;
    commit(tx).await.unwrap();
    assert!(matches!(
        after.await.unwrap(),
        DisableOutcome::Disabled { .. }
    ));
    assert_eq!(node_state(&w.owner, node).await.0, "disabled");

    // The disable first.
    let node = inserted(&w, NodeKind::Personal, Some(w.creator)).await;
    let tx = begin(&mut conn).await.unwrap();
    update_node_disabled(&tx, node, Some(creator), false)
        .await
        .unwrap();
    let db = w.db.clone();
    let again = tokio::spawn(async move {
        let mut conn = db.client().await.unwrap();
        let tx = begin(&mut conn).await.unwrap();
        let row = update_node_reenrolled(&tx, node, SERIAL_2, end, KEY_HASH)
            .await
            .unwrap()
            .expect("the node");
        commit(tx).await.unwrap();
        row.status
    });
    wait_for_a_blocked_statement(&sup, &w.t.name).await;
    commit(tx).await.unwrap();
    assert_eq!(again.await.unwrap(), NodeStatus::Disabled);
    assert_eq!(
        node_state(&w.owner, node).await,
        ("disabled".to_owned(), Some(creator), false)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_renewal_keeps_the_used_certificate_until_the_new_one_is_used() {
    let w = world().await;
    let node = inserted(&w, NodeKind::Personal, Some(w.creator)).await;
    let end = OffsetDateTime::now_utc() + time::Duration::days(3);
    let later = OffsetDateTime::now_utc() + time::Duration::days(1);
    let check = async |serial: &str| -> NodeAccept {
        let conn = w.db.client().await.unwrap();
        get_node_accept(&conn, node, serial, later, false)
            .await
            .unwrap()
    };
    let renew = async |used: &str, new: &str| {
        let mut conn = w.db.client().await.unwrap();
        let tx = begin(&mut conn).await.unwrap();
        let cert = RenewedCert {
            serial: new,
            expires_at: end,
            pubkey_sha256: KEY_HASH,
        };
        update_node_renewed(&tx, node, used, &cert).await.unwrap();
        commit(tx).await.unwrap();
    };
    let (third, boot) = ("33333333333333333333333333333333", Uuid::now_v7());
    w.owner
        .execute(
            "UPDATE execution_node SET cert_first_used_at = now(), last_boot_id = $2 WHERE id = $1",
            &[&node, &boot],
        )
        .await
        .unwrap();

    renew(SERIAL_1, SERIAL_2).await;
    // The answer was lost: the previous certificate renews again (8C-22).
    renew(SERIAL_1, third).await;
    let previous = check(SERIAL_1).await;
    assert_eq!(previous.verdict, AcceptVerdict::Accepted);
    assert!(previous.previous);
    assert!(previous.current_unused);
    assert_eq!(previous.last_boot_id, Some(boot));
    // To the microsecond of Postgres.
    let stored = previous.cert_expires_at.expect("an end");
    assert!((stored - end).abs() < time::Duration::milliseconds(1));
    assert_eq!(check(SERIAL_2).await.verdict, AcceptVerdict::OtherSerial);
    let current = check(third).await;
    assert_eq!(
        (current.verdict, current.previous),
        (AcceptVerdict::Accepted, false)
    );

    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    update_node_first_use(&tx, node, third).await.unwrap();
    commit(tx).await.unwrap();
    assert_eq!(
        check(SERIAL_1).await.verdict,
        AcceptVerdict::SupersededAfterUse
    );
    assert!(!check(third).await.current_unused, "used now");
    let conn = w.db.client().await.unwrap();
    let unknown = get_node_accept(&conn, Uuid::now_v7(), third, later, false)
        .await
        .unwrap();
    assert_eq!(
        (
            unknown.cert_expires_at,
            unknown.last_boot_id,
            unknown.previous,
            unknown.current_unused
        ),
        (None, None, false, false)
    );
}
