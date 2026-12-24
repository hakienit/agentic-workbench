//! Store core (WB-003 task B-04): pool, users, sessions, scope reads, schema status.
//!
//! Needs the throwaway cluster of `scripts/pg-test-cluster.sh` and FAILS without it. Each test has
//! its own database (`common::TestDb`), dropped by its `Drop`. Every store call below runs as the
//! `wb_app` role through `Db`; fixtures and clock changes run as the owner.

#[expect(
    dead_code,
    reason = "shared helper module; each test file uses a part of it"
)]
mod common;

use std::sync::Arc;

use common::{TestDb, seed_tenancy, seed_user};
use uuid::Uuid;
use wb_domain::entity::{MemberRole, UserStatus};
use wb_store::auth;
use wb_store::db::{begin, commit};
use wb_store::migrate::{SchemaStatus, schema_status};
use wb_store::projects::{ScopeRef, scope_chain};
use wb_store::{Db, StoreError, migrate};

const HASH: &str =
    "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHRzYWx0$aGFzaGhhc2hoYXNoaGFzaGhhc2hoYXNoaGFzaGhhc2g";

// Every test is `multi_thread`: see the note in `store_audit.rs`.
/// A migrated database and a pool on the app role. Locals drop in reverse order: the pool first.
async fn setup() -> (TestDb, Db) {
    let t = TestDb::create().await;
    migrate(&t.owner_url).await.expect("migrate");
    let db = Db::connect(&t.app_url, 8).await.expect("connect");
    (t, db)
}

fn password_of(url: &str) -> String {
    let cfg: tokio_postgres::Config = url.parse().unwrap();
    String::from_utf8(cfg.get_password().unwrap().to_vec()).unwrap()
}

// ---------------------------------------------------------------------------------------------
// Db::connect (T-11)
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_refuses_require_and_verify_full_and_leaks_nothing() {
    let t = TestDb::create().await;
    let pw = password_of(&t.app_url);
    for (suffix, text) in [
        (
            "sslmode=require",
            "sslmode=require is refused: no TLS to Postgres at M1",
        ),
        (
            "sslmode=verify-full",
            "database URL does not parse; sslmode, if set, must be disable or prefer",
        ),
    ] {
        let url = format!("{}?{suffix}", t.app_url);
        let Err(err) = Db::connect(&url, 2).await else {
            panic!("{suffix} must be refused")
        };
        assert_eq!(err, StoreError::Config(text), "{suffix}");
        let shown = format!("{err} {err:?}");
        assert!(
            !shown.contains(&pw) && !shown.contains(&t.app_url),
            "{suffix}: {shown}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_accepts_no_sslmode_and_prefer_and_target_has_no_credentials() {
    let t = TestDb::create().await;
    let pw = password_of(&t.app_url);
    for url in [t.app_url.clone(), format!("{}?sslmode=prefer", t.app_url)] {
        let db = Db::connect(&url, 2).await.expect("connect");
        db.ping().await.expect("ping");
        assert!(
            db.target().ends_with(&format!("/{}", t.name)),
            "{}",
            db.target()
        );
        assert!(db.target().starts_with("127.0.0.1:"), "{}", db.target());
        assert!(!db.target().contains(&pw) && !db.target().contains("wb_app"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_failure_text_has_no_password() {
    let t = TestDb::create().await;
    // Right host and database, wrong password: the server answers 28P01 with the user name in its message.
    let bad = t.app_url.replace(&password_of(&t.app_url), "wrongpassword");
    let Err(err) = Db::connect(&bad, 2).await else {
        panic!("a wrong password must fail")
    };
    let shown = format!("{err} {err:?}");
    assert!(
        !shown.contains("wrongpassword") && !shown.contains("wb_app"),
        "{shown}"
    );
    assert!(
        shown.contains("28P01"),
        "the SQLSTATE is the only detail: {shown}"
    );
}

// ---------------------------------------------------------------------------------------------
// Users
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn user_roundtrip_by_pooled_connection_and_transaction() {
    let (_t, db) = setup().await;
    let mut conn = db.client().await.unwrap();
    assert_eq!(auth::count_users(&conn).await.unwrap(), 0);

    let tx = begin(&mut conn).await.unwrap();
    let u = auth::insert_user(&tx, "Alice@Example.test", "Alice", HASH, true)
        .await
        .unwrap();
    // A read inside the transaction sees the uncommitted row.
    assert_eq!(auth::count_users(&tx).await.unwrap(), 1);
    commit(tx).await.unwrap();

    assert_eq!(u.email, "Alice@Example.test");
    assert!(u.is_installation_admin && u.status == UserStatus::Active && u.last_login_at.is_none());
    // `&conn` is the call form outside a transaction.
    let by_email = auth::get_user_by_email(&conn, "alice@EXAMPLE.test")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(by_email.id, u.id, "email compare ignores case");
    assert!(
        auth::get_user_by_email(&conn, "bob@example.test")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        auth::get_user(&conn, u.id)
            .await
            .unwrap()
            .unwrap()
            .password_hash,
        HASH
    );
    assert!(
        !format!("{u:?}").contains(HASH),
        "Debug of UserRow hides the hash"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropped_transaction_rolls_back() {
    let (_t, db) = setup().await;
    let mut conn = db.client().await.unwrap();
    {
        let tx = begin(&mut conn).await.unwrap();
        auth::insert_user(&tx, "gone@example.test", "Gone", HASH, false)
            .await
            .unwrap();
    }
    assert_eq!(auth::count_users(&conn).await.unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unique_violation_display_has_no_row_value() {
    let (_t, db) = setup().await;
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    auth::insert_user(&tx, "dup-secret@example.test", "A", HASH, false)
        .await
        .unwrap();
    let err = auth::insert_user(&tx, "DUP-SECRET@example.test", "B", HASH, false)
        .await
        .unwrap_err();
    assert_eq!(
        err,
        StoreError::UniqueViolation {
            constraint: "app_user_email_key".into()
        }
    );
    let shown = format!("{err} {err:?}");
    assert!(!shown.to_lowercase().contains("dup-secret"), "{shown}");
    assert_eq!(
        err.to_string(),
        "unique violation (SQLSTATE 23505), constraint app_user_email_key"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_users_pages_by_id_ascending() {
    let (_t, db) = setup().await;
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let mut ids = Vec::new();
    for i in 0..5 {
        ids.push(
            auth::insert_user(&tx, &format!("u{i}@example.test"), "U", HASH, false)
                .await
                .unwrap()
                .id,
        );
    }
    commit(tx).await.unwrap();
    ids.sort();

    let first = auth::list_users(&conn, None, 2).await.unwrap();
    let second = auth::list_users(&conn, Some(first[1].id), 2).await.unwrap();
    let third = auth::list_users(&conn, Some(second[1].id), 2)
        .await
        .unwrap();
    let got: Vec<Uuid> = first
        .iter()
        .chain(&second)
        .chain(&third)
        .map(|u| u.id)
        .collect();
    assert_eq!(got, ids);
    assert_eq!((first.len(), second.len(), third.len()), (2, 2, 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn user_writers_return_the_updated_row_or_none() {
    let (_t, db) = setup().await;
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let u = auth::insert_user(&tx, "w@example.test", "W", HASH, false)
        .await
        .unwrap();
    let off = auth::set_user_status(&tx, u.id, UserStatus::Disabled)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(off.status, UserStatus::Disabled);
    let pw = auth::set_password_hash(&tx, u.id, "new-hash")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pw.password_hash, "new-hash");
    // The login compare-and-set refuses a disabled user whatever the hash.
    assert!(
        !auth::update_last_login_if_password(&tx, u.id, "new-hash")
            .await
            .unwrap()
    );
    auth::set_user_status(&tx, u.id, UserStatus::Active)
        .await
        .unwrap();
    assert!(
        auth::update_last_login_if_password(&tx, u.id, "new-hash")
            .await
            .unwrap()
    );
    let after = auth::get_user(&tx, u.id).await.unwrap().unwrap();
    assert!(after.last_login_at.is_some());
    let missing = Uuid::now_v7();
    assert!(
        auth::set_user_status(&tx, missing, UserStatus::Active)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        auth::set_password_hash(&tx, missing, "x")
            .await
            .unwrap()
            .is_none()
    );
    commit(tx).await.unwrap();
}

// ---------------------------------------------------------------------------------------------
// Sessions: every time rule uses the Postgres clock
// ---------------------------------------------------------------------------------------------

const SID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

async fn with_session(db: &Db, ttl: i64) -> Uuid {
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let u = auth::insert_user(&tx, "s@example.test", "S", HASH, false)
        .await
        .unwrap();
    auth::insert_session(&tx, SID, u.id, ttl).await.unwrap();
    commit(tx).await.unwrap();
    u.id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_valid_then_expired_by_the_postgres_clock() {
    let (t, db) = setup().await;
    let uid = with_session(&db, 3600).await;
    let conn = db.client().await.unwrap();
    let s = auth::get_session_user(&conn, SID, 1800)
        .await
        .unwrap()
        .expect("valid session");
    assert_eq!((s.session_id.as_str(), s.user.id), (SID, uid));
    assert!(
        auth::get_session_user(&conn, "f".repeat(64).as_str(), 1800)
            .await
            .unwrap()
            .is_none()
    );

    // The owner moves `expires_at` into the past: the session is gone with no application clock involved.
    t.owner()
        .await
        .execute(
            "UPDATE user_session SET expires_at = now() - interval '1 second'",
            &[],
        )
        .await
        .unwrap();
    assert!(
        auth::get_session_user(&conn, SID, 1800)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_ttl_is_taken_from_the_postgres_clock_at_insert() {
    let (t, db) = setup().await;
    with_session(&db, 3600).await;
    let secs: f64 = t
        .owner()
        .await
        .query_one(
            "SELECT extract(epoch FROM expires_at - now())::float8 FROM user_session",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert!(
        (3590.0..=3600.0).contains(&secs),
        "expires_at is now() + ttl, got {secs}"
    );
    // A zero or negative TTL gives a session that is never valid.
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let owner = t.owner().await;
    let u = seed_user(&owner, "z@example.test").await;
    auth::insert_session(&tx, &"a".repeat(64), u, 0)
        .await
        .unwrap();
    commit(tx).await.unwrap();
    assert!(
        auth::get_session_user(&conn, &"a".repeat(64), 1800)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_idle_revoked_and_disabled_user_are_refused() {
    let (t, db) = setup().await;
    with_session(&db, 3600).await;
    let owner = t.owner().await;
    let conn = db.client().await.unwrap();

    owner
        .execute(
            "UPDATE user_session SET last_seen_at = now() - interval '31 minutes'",
            &[],
        )
        .await
        .unwrap();
    assert!(
        auth::get_session_user(&conn, SID, 1800)
            .await
            .unwrap()
            .is_none(),
        "idle too long"
    );
    assert!(
        auth::get_session_user(&conn, SID, 3600)
            .await
            .unwrap()
            .is_some(),
        "idle TTL is the argument"
    );
    owner
        .execute("UPDATE user_session SET last_seen_at = now()", &[])
        .await
        .unwrap();

    owner
        .execute("UPDATE app_user SET status = 'disabled'", &[])
        .await
        .unwrap();
    assert!(
        auth::get_session_user(&conn, SID, 1800)
            .await
            .unwrap()
            .is_none(),
        "disabled user"
    );
    owner
        .execute("UPDATE app_user SET status = 'active'", &[])
        .await
        .unwrap();
    assert!(
        auth::get_session_user(&conn, SID, 1800)
            .await
            .unwrap()
            .is_some()
    );

    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    assert!(auth::revoke_session(&tx, SID).await.unwrap());
    assert!(
        !auth::revoke_session(&tx, SID).await.unwrap(),
        "second revoke changes nothing"
    );
    commit(tx).await.unwrap();
    assert!(
        auth::get_session_user(&conn, SID, 1800)
            .await
            .unwrap()
            .is_none(),
        "revoked"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoke_user_sessions_counts_only_live_ones() {
    let (_t, db) = setup().await;
    let uid = with_session(&db, 3600).await;
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    auth::insert_session(&tx, &"b".repeat(64), uid, 3600)
        .await
        .unwrap();
    auth::insert_session(&tx, &"c".repeat(64), uid, 3600)
        .await
        .unwrap();
    assert!(auth::revoke_session(&tx, &"c".repeat(64)).await.unwrap());
    assert_eq!(auth::revoke_user_sessions(&tx, uid).await.unwrap(), 2);
    assert_eq!(auth::revoke_user_sessions(&tx, uid).await.unwrap(), 0);
    commit(tx).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn touch_session_writes_at_most_once_per_interval() {
    let (t, db) = setup().await;
    with_session(&db, 3600).await;
    let owner = t.owner().await;
    let conn = db.client().await.unwrap();
    let seen = || async {
        owner
            .query_one(
                "SELECT extract(epoch FROM now() - last_seen_at)::float8 FROM user_session",
                &[],
            )
            .await
            .unwrap()
            .get::<_, f64>(0)
    };
    // Just created: inside the interval, nothing is written.
    auth::touch_session(&conn, SID, 60).await.unwrap();
    let fresh = seen().await;
    assert!(fresh < 60.0, "{fresh}");
    owner
        .execute(
            "UPDATE user_session SET last_seen_at = now() - interval '10 minutes'",
            &[],
        )
        .await
        .unwrap();
    auth::touch_session(&conn, SID, 600 + 60).await.unwrap();
    assert!(seen().await > 590.0, "interval not elapsed: no write");
    auth::touch_session(&conn, SID, 60).await.unwrap();
    assert!(seen().await < 60.0, "interval elapsed: last_seen_at moved");
}

// ---------------------------------------------------------------------------------------------
// Scope chain
// ---------------------------------------------------------------------------------------------

async fn grant(
    owner: &tokio_postgres::Client,
    user: Uuid,
    org: Uuid,
    ws: Option<Uuid>,
    project: Option<Uuid>,
    role: &str,
) {
    owner
        .execute(
            "INSERT INTO membership (id, user_id, organization_id, workspace_id, project_id, role)
             VALUES (gen_random_uuid(), $1, $2, $3, $4, $5)",
            &[&user, &org, &ws, &project, &role],
        )
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scope_chain_gives_the_roles_at_each_level() {
    let (t, db) = setup().await;
    let owner = t.owner().await;
    let a = seed_tenancy(&owner, "a").await;
    let ws2 = common::seed_workspace(&owner, a.org, "w2").await;
    grant(&owner, a.user, a.org, None, None, "viewer").await;
    grant(&owner, a.user, a.org, Some(a.ws), None, "operator").await;
    grant(&owner, a.user, a.org, Some(a.ws), Some(a.project), "admin").await;
    let conn = db.client().await.unwrap();

    let p = scope_chain(&conn, a.user, ScopeRef::Project(a.project))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (p.organization_id, p.workspace_id, p.project_id),
        (a.org, Some(a.ws), Some(a.project))
    );
    assert_eq!(
        (p.org_role, p.workspace_role, p.project_role),
        (
            Some(MemberRole::Viewer),
            Some(MemberRole::Operator),
            Some(MemberRole::Admin)
        )
    );
    let w = scope_chain(&conn, a.user, ScopeRef::Workspace(a.ws))
        .await
        .unwrap()
        .unwrap();
    assert_eq!((w.workspace_id, w.project_id), (Some(a.ws), None));
    assert_eq!(
        (w.org_role, w.workspace_role, w.project_role),
        (Some(MemberRole::Viewer), Some(MemberRole::Operator), None)
    );
    let o = scope_chain(&conn, a.user, ScopeRef::Organization(a.org))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (o.workspace_id, o.project_id, o.org_role),
        (None, None, Some(MemberRole::Viewer))
    );
    assert_eq!((o.workspace_role, o.project_role), (None, None));
    // A sibling workspace: the workspace-level row of the other workspace does not leak in.
    let w2 = scope_chain(&conn, a.user, ScopeRef::Workspace(ws2))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (w2.org_role, w2.workspace_role),
        (Some(MemberRole::Viewer), None)
    );
    // Another user has no role anywhere, but the objects exist.
    let other = seed_user(&owner, "other@example.test").await;
    let np = scope_chain(&conn, other, ScopeRef::Project(a.project))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (np.org_role, np.workspace_role, np.project_role),
        (None, None, None)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scope_chain_is_none_for_missing_or_archived() {
    let (t, db) = setup().await;
    let owner = t.owner().await;
    let a = seed_tenancy(&owner, "a").await;
    let conn = db.client().await.unwrap();
    for s in [
        ScopeRef::Project(Uuid::now_v7()),
        ScopeRef::Workspace(Uuid::now_v7()),
        ScopeRef::Organization(Uuid::now_v7()),
    ] {
        assert!(
            scope_chain(&conn, a.user, s).await.unwrap().is_none(),
            "{s:?}"
        );
    }
    owner
        .execute("UPDATE project SET archived_at = now()", &[])
        .await
        .unwrap();
    assert!(
        scope_chain(&conn, a.user, ScopeRef::Project(a.project))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        scope_chain(&conn, a.user, ScopeRef::Workspace(a.ws))
            .await
            .unwrap()
            .is_some()
    );
    owner
        .execute("UPDATE workspace SET archived_at = now()", &[])
        .await
        .unwrap();
    assert!(
        scope_chain(&conn, a.user, ScopeRef::Workspace(a.ws))
            .await
            .unwrap()
            .is_none()
    );
    owner
        .execute("UPDATE organization SET archived_at = now()", &[])
        .await
        .unwrap();
    assert!(
        scope_chain(&conn, a.user, ScopeRef::Organization(a.org))
            .await
            .unwrap()
            .is_none()
    );
}

// ---------------------------------------------------------------------------------------------
// Schema status
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn schema_status_missing_current_ahead_and_checksum_mismatch() {
    let t = TestDb::create().await;
    let owner = t.owner().await;
    // Nothing migrated yet: the table does not exist, and the app role still gets an answer.
    let pool_before = Db::connect(&t.app_url, 2).await.unwrap();
    assert_eq!(
        schema_status(&pool_before.client().await.unwrap())
            .await
            .unwrap(),
        SchemaStatus::Missing
    );
    drop(pool_before);

    migrate(&t.owner_url).await.unwrap();
    let db = Db::connect(&t.app_url, 2).await.unwrap();
    let conn = db.client().await.unwrap();
    assert_eq!(schema_status(&conn).await.unwrap(), SchemaStatus::Current);

    owner
        .execute(
            "INSERT INTO schema_migration (version, name, checksum) VALUES (9999, 'x', 'y')",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(
        schema_status(&conn).await.unwrap(),
        SchemaStatus::Ahead {
            db: 9999,
            binary: 2
        }
    );
    owner
        .execute("DELETE FROM schema_migration WHERE version = 9999", &[])
        .await
        .unwrap();

    owner
        .execute(
            "UPDATE schema_migration SET checksum = 'tampered' WHERE version = 1",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(
        schema_status(&conn).await.unwrap(),
        SchemaStatus::ChecksumMismatch { version: 1 }
    );
    owner
        .execute("DELETE FROM schema_migration", &[])
        .await
        .unwrap();
    assert_eq!(schema_status(&conn).await.unwrap(), SchemaStatus::Missing);
}

// ---------------------------------------------------------------------------------------------
// Login and password-change compare-and-set (review of part A, decision 1)
// ---------------------------------------------------------------------------------------------

async fn plain_user(db: &Db, email: &str) -> Uuid {
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let u = auth::insert_user(&tx, email, "C", HASH, false)
        .await
        .unwrap();
    commit(tx).await.unwrap();
    u.id
}

async fn live_session(db: &Db) -> bool {
    let conn = db.client().await.unwrap();
    auth::get_session_user(&conn, SID, 1800)
        .await
        .unwrap()
        .is_some()
}

/// Waits until the backend `pid` is blocked on a lock (an ungranted `pg_locks` row). `pg_locks` is
/// readable by every role. The wait is bounded, and polls the observable state.
async fn wait_for_lock_wait(owner: &common::Session, pid: i32) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let waiting: i64 = owner
            .query_one(
                "SELECT count(*) FROM pg_locks WHERE pid = $1 AND NOT granted",
                &[&pid],
            )
            .await
            .unwrap()
            .get(0);
        if waiting > 0 {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the second transaction never blocked on the row lock"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// A reset that committed between the password check and the login transaction: the login
/// compare-and-set finds no row, so no session is inserted and `last_login_at` stays empty.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_cas_fails_when_the_hash_changed_after_the_check() {
    let (_t, db) = setup().await;
    let id = plain_user(&db, "cas1@example.test").await;
    {
        let mut conn = db.client().await.unwrap();
        let tx = begin(&mut conn).await.unwrap();
        auth::set_password_hash(&tx, id, "reset-hash")
            .await
            .unwrap();
        auth::revoke_user_sessions(&tx, id).await.unwrap();
        commit(tx).await.unwrap();
    }
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    // `HASH` is what the login verified before the reset.
    assert!(
        !auth::update_last_login_if_password(&tx, id, HASH)
            .await
            .unwrap()
    );
    drop(tx); // the login answers 401: nothing was inserted
    assert!(!live_session(&db).await);
    let conn = db.client().await.unwrap();
    let u = auth::get_user(&conn, id).await.unwrap().unwrap();
    assert!(u.last_login_at.is_none());
    // The current hash passes.
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    assert!(
        auth::update_last_login_if_password(&tx, id, "reset-hash")
            .await
            .unwrap()
    );
}

/// The login holds the `app_user` row lock first; a reset that starts meanwhile waits for it and
/// then revokes the session the login just inserted: no live session survives the reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_that_waits_for_a_login_revokes_the_new_session() {
    let (t, db) = setup().await;
    let db = Arc::new(db);
    let id = plain_user(&db, "cas2@example.test").await;
    let owner = t.owner().await;

    let mut login_conn = db.client().await.unwrap();
    let login = begin(&mut login_conn).await.unwrap();
    assert!(
        auth::update_last_login_if_password(&login, id, HASH)
            .await
            .unwrap()
    );
    auth::insert_session(&login, SID, id, 3600).await.unwrap();

    let mut reset_conn = db.client().await.unwrap();
    let pid: i32 = reset_conn
        .query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .get(0);
    let reset = tokio::spawn(async move {
        let tx = begin(&mut reset_conn).await.unwrap();
        auth::set_password_hash(&tx, id, "reset-hash")
            .await
            .unwrap();
        let revoked = auth::revoke_user_sessions(&tx, id).await.unwrap();
        commit(tx).await.unwrap();
        revoked
    });
    wait_for_lock_wait(&owner, pid).await;
    commit(login).await.unwrap();
    assert_eq!(
        reset.await.unwrap(),
        1,
        "the reset saw the committed session"
    );
    assert!(!live_session(&db).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn change_password_cas_replaces_the_hash_only_when_it_is_the_verified_one() {
    let (_t, db) = setup().await;
    let id = plain_user(&db, "cas3@example.test").await;
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    assert!(
        auth::update_password_hash_if_current(&tx, id, "not-the-hash", "n1")
            .await
            .unwrap()
            .is_none()
    );
    let row = auth::update_password_hash_if_current(&tx, id, HASH, "n1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.password_hash, "n1");
    assert!(
        auth::update_password_hash_if_current(&tx, id, HASH, "n2")
            .await
            .unwrap()
            .is_none(),
        "the old hash no longer matches"
    );
    commit(tx).await.unwrap();
}

/// Two password writers race on one verified hash: the second blocks on the row lock, then finds
/// the hash changed and gets no row (the handler answers 409).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn change_password_cas_loses_to_a_concurrent_change() {
    let (t, db) = setup().await;
    let db = Arc::new(db);
    let id = plain_user(&db, "cas4@example.test").await;
    let owner = t.owner().await;

    let mut first_conn = db.client().await.unwrap();
    let first = begin(&mut first_conn).await.unwrap();
    assert!(
        auth::update_password_hash_if_current(&first, id, HASH, "first")
            .await
            .unwrap()
            .is_some()
    );
    let mut second_conn = db.client().await.unwrap();
    let pid: i32 = second_conn
        .query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .get(0);
    let second = tokio::spawn(async move {
        let tx = begin(&mut second_conn).await.unwrap();
        auth::update_password_hash_if_current(&tx, id, HASH, "second")
            .await
            .unwrap()
            .is_none()
    });
    wait_for_lock_wait(&owner, pid).await;
    commit(first).await.unwrap();
    assert!(second.await.unwrap(), "the second change got no row");
    let conn = db.client().await.unwrap();
    let u = auth::get_user(&conn, id).await.unwrap().unwrap();
    assert_eq!(u.password_hash, "first");
}
