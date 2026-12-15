//! Tenancy writes and lists (WB-003 task B-11): ids, unique and foreign-key errors, rollback, the
//! upsert on the `NULLS NOT DISTINCT` index under concurrency, the organization row lock of T-16,
//! the lists.
//!
//! Needs the throwaway cluster of `scripts/pg-test-cluster.sh` and FAILS without it. Each test has
//! its own database (`common::TestDb`), dropped by its `Drop`. Every store call below runs as the
//! `wb_app` role through `Db`; fixtures run as the owner.

#[expect(
    dead_code,
    reason = "shared helper module; each test file uses a part of it"
)]
mod common;

use std::sync::Arc;

use common::{TestDb, seed_org, seed_project, seed_user, seed_workspace};
use tokio::sync::Barrier;
use uuid::Uuid;
use wb_domain::entity::MemberRole;
use wb_store::db::{begin, commit};
use wb_store::projects::{self as projects, ScopeChain, ScopeRef};
use wb_store::{Db, StoreError, migrate};

// Every test is `multi_thread`: see the note in `store_audit.rs`.
/// A migrated database and a pool on the app role. Locals drop in reverse order: the pool first.
async fn setup() -> (TestDb, Db) {
    let t = TestDb::create().await;
    migrate(&t.owner_url).await.expect("migrate");
    let db = Db::connect(&t.app_url, 8).await.expect("connect");
    (t, db)
}

/// One organization with two admins and one workspace, made through the store.
struct Org {
    id: Uuid,
    ws: Uuid,
    admin_a: Uuid,
    admin_b: Uuid,
}

async fn org_with_two_admins(t: &TestDb, db: &Db, slug: &str) -> Org {
    let owner = t.owner().await;
    let admin_a = seed_user(&owner, &format!("a-{slug}@example.test")).await;
    let admin_b = seed_user(&owner, &format!("b-{slug}@example.test")).await;
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let org = projects::insert_organization(&tx, slug, "Org")
        .await
        .unwrap();
    let ws = projects::insert_workspace(&tx, org.id, "w1", "W1")
        .await
        .unwrap();
    for u in [admin_a, admin_b] {
        projects::upsert_membership(&tx, u, org.id, None, None, MemberRole::Admin, admin_a)
            .await
            .unwrap();
    }
    commit(tx).await.unwrap();
    Org {
        id: org.id,
        ws: ws.id,
        admin_a,
        admin_b,
    }
}

async fn count(
    t: &TestDb,
    sql: &str,
    params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
) -> i64 {
    t.owner().await.query_one(sql, params).await.unwrap().get(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn writers_return_what_they_stored_with_uuid_v7_ids() {
    let (t, db) = setup().await;
    let u = seed_user(&*t.owner().await, "creator@example.test").await;
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let org = projects::insert_organization(&tx, "acme", "Acme Inc")
        .await
        .unwrap();
    let ws = projects::insert_workspace(&tx, org.id, "web", "Web")
        .await
        .unwrap();
    let project = projects::insert_project(
        &tx,
        org.id,
        ws.id,
        "site",
        "Site",
        Some("the site"),
        Some("https://git.example/site.git"),
        u,
    )
    .await
    .unwrap();
    // PM-2 (b): the creator of an organization is its admin, `created_by` the creator.
    let m = projects::upsert_membership(&tx, u, org.id, None, None, MemberRole::Admin, u)
        .await
        .unwrap();
    commit(tx).await.unwrap();

    for id in [org.id, ws.id, project.id, m.id] {
        assert_eq!(id.get_version_num(), 7, "{id}");
    }
    assert_eq!((org.slug.as_str(), org.name.as_str()), ("acme", "Acme Inc"));
    assert!(org.archived_at.is_none());
    assert_eq!((ws.organization_id, ws.slug.as_str()), (org.id, "web"));
    assert_eq!(
        (
            project.organization_id,
            project.workspace_id,
            project.created_by
        ),
        (org.id, ws.id, u)
    );
    assert_eq!(project.description.as_deref(), Some("the site"));
    assert_eq!(
        project.repo_url.as_deref(),
        Some("https://git.example/site.git")
    );
    assert_eq!(
        (m.user_id, m.organization_id, m.workspace_id, m.project_id),
        (u, org.id, None, None)
    );
    assert_eq!((m.role, m.created_by), (MemberRole::Admin, Some(u)));
    assert_eq!(
        (m.email.as_str(), m.display_name.as_str()),
        ("creator@example.test", "Test User")
    );

    // Optional columns stay NULL, and a project reads back by id.
    let tx = begin(&mut conn).await.unwrap();
    let bare = projects::insert_project(&tx, org.id, ws.id, "bare", "Bare", None, None, u)
        .await
        .unwrap();
    commit(tx).await.unwrap();
    assert_eq!((bare.description, bare.repo_url), (None, None));
    let read = projects::get_project(&conn, project.id).await.unwrap();
    assert_eq!(read, Some(project));
    assert_eq!(
        projects::get_project(&conn, Uuid::now_v7()).await.unwrap(),
        None
    );

    // The guard's read sees the writes: the creator is the organization admin, not a workspace member.
    let chain = projects::scope_chain(&conn, u, ScopeRef::Workspace(ws.id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(chain.org_role, Some(MemberRole::Admin));
    assert_eq!(chain.workspace_role, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duplicate_slugs_are_unique_violations_scoped_to_the_parent() {
    let (t, db) = setup().await;
    let u = seed_user(&*t.owner().await, "u@example.test").await;
    let mut conn = db.client().await.unwrap();

    async fn org_ws(db: &Db, org_slug: &str, ws_slug: &str) -> (Uuid, Uuid) {
        let mut conn = db.client().await.unwrap();
        let tx = begin(&mut conn).await.unwrap();
        let o = projects::insert_organization(&tx, org_slug, "O")
            .await
            .unwrap();
        let w = projects::insert_workspace(&tx, o.id, ws_slug, "W")
            .await
            .unwrap();
        commit(tx).await.unwrap();
        (o.id, w.id)
    }
    let (o1, w1) = org_ws(&db, "o1", "w").await;

    let unique = |name: &str| StoreError::UniqueViolation {
        constraint: name.into(),
    };
    // Organization slugs are unique across the installation.
    let tx = begin(&mut conn).await.unwrap();
    let err = projects::insert_organization(&tx, "o1", "Other")
        .await
        .unwrap_err();
    assert_eq!(err, unique("organization_slug_key"));
    drop(tx);
    // Workspace slugs: unique inside the organization, free in another one.
    let tx = begin(&mut conn).await.unwrap();
    let err = projects::insert_workspace(&tx, o1, "w", "Again")
        .await
        .unwrap_err();
    assert_eq!(err, unique("workspace_organization_id_slug_key"));
    drop(tx);
    let (o2, w2) = org_ws(&db, "o2", "w").await;
    // Project slugs: unique inside the workspace, free in another one.
    let tx = begin(&mut conn).await.unwrap();
    projects::insert_project(&tx, o1, w1, "p", "P", None, None, u)
        .await
        .unwrap();
    commit(tx).await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let err = projects::insert_project(&tx, o1, w1, "p", "P2", None, None, u)
        .await
        .unwrap_err();
    assert_eq!(err, unique("project_workspace_id_slug_key"));
    drop(tx);
    let tx = begin(&mut conn).await.unwrap();
    projects::insert_project(&tx, o2, w2, "p", "P", None, None, u)
        .await
        .unwrap();
    commit(tx).await.unwrap();

    // `Display` names the constraint, not the slug.
    assert!(!err.to_string().contains("\"p\""), "{err}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn foreign_keys_refuse_an_unknown_user_and_a_workspace_of_another_organization() {
    let (t, db) = setup().await;
    let o = org_with_two_admins(&t, &db, "fk1").await;
    let other = org_with_two_admins(&t, &db, "fk2").await;
    let mut conn = db.client().await.unwrap();
    let fk = |name: &str| StoreError::ForeignKey {
        constraint: name.into(),
    };

    // A PUT for a user that does not exist: the name `crate::projects` maps to 404 `userId`.
    let tx = begin(&mut conn).await.unwrap();
    let err = projects::upsert_membership(
        &tx,
        Uuid::now_v7(),
        o.id,
        None,
        None,
        MemberRole::Viewer,
        o.admin_a,
    )
    .await
    .unwrap_err();
    assert_eq!(err, fk("membership_user_id_fkey"));
    drop(tx);

    // A workspace that belongs to another organization: the composite keys refuse the pair.
    let tx = begin(&mut conn).await.unwrap();
    let err = projects::upsert_membership(
        &tx,
        o.admin_b,
        o.id,
        Some(other.ws),
        None,
        MemberRole::Viewer,
        o.admin_a,
    )
    .await
    .unwrap_err();
    assert_eq!(err, fk("membership_workspace_id_organization_id_fkey"));
    drop(tx);
    let tx = begin(&mut conn).await.unwrap();
    let err = projects::insert_project(&tx, o.id, other.ws, "p", "P", None, None, o.admin_a)
        .await
        .unwrap_err();
    assert_eq!(err, fk("project_workspace_id_organization_id_fkey"));
    drop(tx);
    assert_eq!(count(&t, "SELECT count(*) FROM project", &[]).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rolled_back_transaction_leaves_nothing() {
    let (t, db) = setup().await;
    let u = seed_user(&*t.owner().await, "u@example.test").await;
    let mut conn = db.client().await.unwrap();
    // Dropped without commit.
    {
        let tx = begin(&mut conn).await.unwrap();
        let org = projects::insert_organization(&tx, "gone", "Gone")
            .await
            .unwrap();
        let ws = projects::insert_workspace(&tx, org.id, "w", "W")
            .await
            .unwrap();
        projects::insert_project(&tx, org.id, ws.id, "p", "P", None, None, u)
            .await
            .unwrap();
        projects::upsert_membership(&tx, u, org.id, None, None, MemberRole::Admin, u)
            .await
            .unwrap();
    }
    // A failing statement in the middle (the duplicate slug) and then the drop.
    {
        let tx = begin(&mut conn).await.unwrap();
        projects::insert_organization(&tx, "gone", "Gone")
            .await
            .unwrap();
        projects::insert_organization(&tx, "gone", "Again")
            .await
            .unwrap_err();
    }
    for table in ["organization", "workspace", "project", "membership"] {
        assert_eq!(
            count(&t, &format!("SELECT count(*) FROM {table}"), &[]).await,
            0,
            "{table}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_upsert_replaces_the_role_of_the_one_row_at_organization_and_workspace_scope() {
    let (t, db) = setup().await;
    let o = org_with_two_admins(&t, &db, "up").await;
    let member = seed_user(&*t.owner().await, "member@example.test").await;
    let mut conn = db.client().await.unwrap();

    for ws in [None, Some(o.ws)] {
        let tx = begin(&mut conn).await.unwrap();
        let first =
            projects::upsert_membership(&tx, member, o.id, ws, None, MemberRole::Viewer, o.admin_a)
                .await
                .unwrap();
        commit(tx).await.unwrap();
        // NULL project_id (and NULL workspace_id at organization scope) must still conflict:
        // that is the `NULLS NOT DISTINCT` index, named by the conflict target.
        let tx = begin(&mut conn).await.unwrap();
        let second = projects::upsert_membership(
            &tx,
            member,
            o.id,
            ws,
            None,
            MemberRole::Maintainer,
            o.admin_b,
        )
        .await
        .unwrap();
        commit(tx).await.unwrap();
        assert_eq!(second.id, first.id, "scope {ws:?}: the same row");
        assert_eq!(second.role, MemberRole::Maintainer);
        assert_eq!(
            second.created_by,
            Some(o.admin_a),
            "created_by is not replaced"
        );
        assert_eq!(second.created_at, first.created_at);
        assert_eq!(
            count(
                &t,
                "SELECT count(*) FROM membership WHERE user_id = $1 AND workspace_id IS NOT DISTINCT FROM $2",
                &[&member, &ws]
            )
            .await,
            1,
            "scope {ws:?}"
        );
    }
    // The two scopes are two rows.
    assert_eq!(
        count(
            &t,
            "SELECT count(*) FROM membership WHERE user_id = $1",
            &[&member]
        )
        .await,
        2
    );
}

/// `n` tasks, each in its own transaction, meet at a barrier after `begin` and then run `work`.
async fn run_together<F, Fut, T>(db: &Arc<Db>, n: usize, work: F) -> Vec<T>
where
    F: Fn(usize, Arc<Db>) -> Fut + Clone + Send + 'static,
    Fut: std::future::Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let barrier = Arc::new(Barrier::new(n));
    let tasks: Vec<_> = (0..n)
        .map(|i| {
            let db = Arc::clone(db);
            let barrier = Arc::clone(&barrier);
            let work = work.clone();
            tokio::spawn(async move {
                // Hold a connection before the barrier, so all tasks are ready to write together.
                let warm = db.client().await.unwrap();
                barrier.wait().await;
                let out = work(i, Arc::clone(&db)).await;
                drop(warm);
                out
            })
        })
        .collect();
    let mut out = Vec::new();
    for t in tasks {
        out.push(t.await.unwrap());
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_identical_upserts_leave_one_row_at_organization_and_workspace_scope() {
    let (t, db) = setup().await;
    let o = org_with_two_admins(&t, &db, "conc").await;
    let member = seed_user(&*t.owner().await, "member@example.test").await;
    let db = Arc::new(db);
    for ws in [None, Some(o.ws)] {
        let (org, admin) = (o.id, o.admin_a);
        let ids = run_together(&db, 6, move |_, db| async move {
            let mut conn = db.client().await.unwrap();
            let tx = begin(&mut conn).await.unwrap();
            let m = projects::upsert_membership(
                &tx,
                member,
                org,
                ws,
                None,
                MemberRole::Operator,
                admin,
            )
            .await
            .expect("no unique violation: the conflict target infers the index");
            commit(tx).await.unwrap();
            m.id
        })
        .await;
        assert!(
            ids.iter().all(|id| *id == ids[0]),
            "scope {ws:?}: one id {ids:?}"
        );
        assert_eq!(
            count(
                &t,
                "SELECT count(*) FROM membership WHERE user_id = $1 AND workspace_id IS NOT DISTINCT FROM $2 AND role = 'operator'",
                &[&member, &ws]
            )
            .await,
            1,
            "scope {ws:?}"
        );
    }
}

/// A replay of the sequence of `wb-server`'s `projects::guard_last_admin` + `remove_membership`
/// (T-16, D-1): lock the organization row, read the row the change takes away, count the other
/// active organization admins, delete only when one stays. `true`: this task deleted.
///
/// `wb-server` is a binary: `crate::projects` cannot be called from here, so this is a copy of the
/// store calls in the server's order, and it proves the store side only (the lock serialises the
/// two transactions and the count is stable under it). The real proof that the server removes at
/// most one of two concurrent last admins is the black-box acceptance test
/// `t3b15_two_concurrent_removals_of_the_last_two_admins_leave_one` in
/// `crates/wb-acceptance/tests/b_members.rs`; keep this replay in step with the server.
async fn remove_unless_last_admin(db: &Db, org: Uuid, user: Uuid) -> bool {
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    assert!(projects::lock_organization(&tx, org).await.unwrap());
    let current = projects::get_membership(&tx, user, org, None, None)
        .await
        .unwrap()
        .expect("the admin row exists");
    let last = current.role == MemberRole::Admin
        && projects::count_other_active_org_admins(&tx, org, user)
            .await
            .unwrap()
            == 0;
    let deleted = if last {
        false
    } else {
        projects::delete_membership(&tx, user, org, None, None)
            .await
            .unwrap()
            .is_some()
    };
    commit(tx).await.unwrap();
    deleted
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_concurrent_removals_of_the_last_two_org_admins_leave_exactly_one() {
    let (t, db) = setup().await;
    let o = org_with_two_admins(&t, &db, "last").await;
    let db = Arc::new(db);
    let (org, users) = (o.id, [o.admin_a, o.admin_b]);
    let deleted = run_together(&db, 2, move |i, db| async move {
        remove_unless_last_admin(&db, org, users[i]).await
    })
    .await;
    assert_eq!(deleted.iter().filter(|d| **d).count(), 1, "{deleted:?}");
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    assert_eq!(projects::count_org_admins(&tx, org).await.unwrap(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn org_admin_count_and_lock_see_organization_level_admin_rows_of_live_organizations_only() {
    let (t, db) = setup().await;
    let o = org_with_two_admins(&t, &db, "cnt").await;
    let extra = seed_user(&*t.owner().await, "extra@example.test").await;
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    assert_eq!(projects::count_org_admins(&tx, o.id).await.unwrap(), 2);
    // A workspace-level admin and an organization-level maintainer are not organization admins.
    projects::upsert_membership(
        &tx,
        extra,
        o.id,
        Some(o.ws),
        None,
        MemberRole::Admin,
        o.admin_a,
    )
    .await
    .unwrap();
    assert_eq!(projects::count_org_admins(&tx, o.id).await.unwrap(), 2);
    projects::upsert_membership(
        &tx,
        extra,
        o.id,
        None,
        None,
        MemberRole::Maintainer,
        o.admin_a,
    )
    .await
    .unwrap();
    assert_eq!(projects::count_org_admins(&tx, o.id).await.unwrap(), 2);
    projects::upsert_membership(&tx, extra, o.id, None, None, MemberRole::Admin, o.admin_a)
        .await
        .unwrap();
    assert_eq!(projects::count_org_admins(&tx, o.id).await.unwrap(), 3);
    assert_eq!(
        projects::count_org_admins(&tx, Uuid::now_v7())
            .await
            .unwrap(),
        0
    );
    assert!(projects::lock_organization(&tx, o.id).await.unwrap());
    assert!(
        !projects::lock_organization(&tx, Uuid::now_v7())
            .await
            .unwrap()
    );
    drop(tx);
    // An archived organization is not locked: the caller answers 404.
    t.owner()
        .await
        .execute(
            "UPDATE organization SET archived_at = now() WHERE id = $1",
            &[&o.id],
        )
        .await
        .unwrap();
    let tx = begin(&mut conn).await.unwrap();
    assert!(!projects::lock_organization(&tx, o.id).await.unwrap());
}

/// Waits (at most 10 s) until backend `pid` is waiting for a lock that is not granted, seen from the
/// owner session through `pg_locks` (visible to every role). The pid filter keeps the probe to this
/// test: other tests run at the same time on the same cluster, in their own databases.
async fn wait_until_blocked(t: &TestDb, pid: i32) {
    let owner = t.owner().await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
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
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("backend never waited for a lock: the statement did not block");
}

async fn backend_pid(conn: &wb_store::db::Conn) -> i32 {
    conn.query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .get(0)
}

const TEN_SECONDS: std::time::Duration = std::time::Duration::from_secs(10);

/// T-16, (a): while transaction A holds `lock_organization`, the same call in transaction B waits,
/// and it returns only after A commits. No sleep decides the result: `pg_locks` shows B waiting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_organization_lock_makes_a_second_locker_wait_until_the_first_commits() {
    let (t, db) = setup().await;
    let o = org_with_two_admins(&t, &db, "lock-a").await;
    let mut conn_a = db.client().await.unwrap();
    let tx_a = begin(&mut conn_a).await.unwrap();
    assert!(projects::lock_organization(&tx_a, o.id).await.unwrap());

    let conn_b = db.client().await.unwrap();
    let pid_b = backend_pid(&conn_b).await;
    let org = o.id;
    let b = tokio::spawn(async move {
        let mut conn = conn_b;
        let tx = begin(&mut conn).await.unwrap();
        let locked = projects::lock_organization(&tx, org).await.unwrap();
        commit(tx).await.unwrap();
        locked
    });
    wait_until_blocked(&t, pid_b).await;
    assert!(!b.is_finished(), "B returned while A still holds the lock");

    commit(tx_a).await.unwrap();
    let locked = tokio::time::timeout(TEN_SECONDS, b)
        .await
        .expect("B is still blocked after A committed")
        .unwrap();
    assert!(locked, "B locks the live organization once A is done");
}

/// T-16, (b): the lock is `FOR NO KEY UPDATE`, so while A holds it the inserts that only take a
/// foreign-key `KEY SHARE` on the organization row (a workspace, a project, a membership) complete.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_organization_lock_does_not_block_foreign_key_inserts_for_that_organization() {
    let (t, db) = setup().await;
    let o = org_with_two_admins(&t, &db, "lock-b").await;
    let member = seed_user(&*t.owner().await, "member@example.test").await;
    let mut conn_a = db.client().await.unwrap();
    let tx_a = begin(&mut conn_a).await.unwrap();
    assert!(projects::lock_organization(&tx_a, o.id).await.unwrap());

    let inserts = async {
        let mut conn = db.client().await.unwrap();
        let tx = begin(&mut conn).await.unwrap();
        let ws = projects::insert_workspace(&tx, o.id, "w2", "W2")
            .await
            .unwrap();
        projects::insert_project(&tx, o.id, ws.id, "p", "P", None, None, o.admin_a)
            .await
            .unwrap();
        projects::upsert_membership(&tx, member, o.id, None, None, MemberRole::Viewer, o.admin_a)
            .await
            .unwrap();
        commit(tx).await.unwrap();
    };
    tokio::time::timeout(TEN_SECONDS, inserts).await.expect(
        "a foreign-key insert waits for the organization lock: it is not FOR NO KEY UPDATE",
    );

    commit(tx_a).await.unwrap();
    for (table, rows) in [("workspace", 2), ("project", 1), ("membership", 3)] {
        assert_eq!(
            count(&t, &format!("SELECT count(*) FROM {table}"), &[]).await,
            rows,
            "{table}"
        );
    }
}

/// Control for (b): the probe can tell the two lock modes apart. With a plain `FOR UPDATE` on the
/// organization row (what a stronger lock would be), the same workspace insert does wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn control_a_for_update_lock_on_the_organization_does_block_a_workspace_insert() {
    let (t, db) = setup().await;
    let o = org_with_two_admins(&t, &db, "lock-c").await;
    let owner = t.owner().await;
    owner.batch_execute("BEGIN").await.unwrap();
    owner
        .query_one(
            "SELECT id FROM organization WHERE id = $1 FOR UPDATE",
            &[&o.id],
        )
        .await
        .unwrap();

    let conn_b = db.client().await.unwrap();
    let pid_b = backend_pid(&conn_b).await;
    let org = o.id;
    let b = tokio::spawn(async move {
        let mut conn = conn_b;
        let tx = begin(&mut conn).await.unwrap();
        projects::insert_workspace(&tx, org, "w2", "W2")
            .await
            .unwrap();
        commit(tx).await.unwrap();
    });
    wait_until_blocked(&t, pid_b).await;
    assert!(!b.is_finished());

    owner.batch_execute("ROLLBACK").await.unwrap();
    tokio::time::timeout(TEN_SECONDS, b)
        .await
        .expect("B is still blocked after the rollback")
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_and_get_membership_work_on_exactly_one_scope() {
    let (t, db) = setup().await;
    let o = org_with_two_admins(&t, &db, "del").await;
    let user = seed_user(&*t.owner().await, "member@example.test").await;
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    for ws in [None, Some(o.ws)] {
        projects::upsert_membership(&tx, user, o.id, ws, None, MemberRole::Viewer, o.admin_a)
            .await
            .unwrap();
    }
    commit(tx).await.unwrap();

    let got = projects::get_membership(&conn, user, o.id, Some(o.ws), None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (got.workspace_id, got.email.as_str()),
        (Some(o.ws), "member@example.test")
    );
    // Not inherited: no row at project scope, and none for a stranger.
    assert_eq!(
        projects::get_membership(&conn, user, o.id, Some(o.ws), Some(Uuid::now_v7()))
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        projects::get_membership(&conn, Uuid::now_v7(), o.id, None, None)
            .await
            .unwrap(),
        None
    );

    let tx = begin(&mut conn).await.unwrap();
    let removed = projects::delete_membership(&tx, user, o.id, Some(o.ws), None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (removed.id, removed.email.as_str()),
        (got.id, "member@example.test")
    );
    assert_eq!(
        projects::delete_membership(&tx, user, o.id, Some(o.ws), None)
            .await
            .unwrap(),
        None,
        "a second delete finds nothing"
    );
    commit(tx).await.unwrap();
    // The organization-level row of the same user is untouched.
    assert!(
        projects::get_membership(&conn, user, o.id, None, None)
            .await
            .unwrap()
            .is_some()
    );
    // 3B-14: with the row gone the user no longer reaches a project of that workspace.
    let owner = t.owner().await;
    let project = seed_project(&owner, o.id, o.ws, o.admin_a, "p").await;
    assert_eq!(
        projects::scope_chain(&conn, user, ScopeRef::Project(project))
            .await
            .unwrap()
            .unwrap()
            .workspace_role,
        None
    );
}

fn sorted(mut ids: Vec<Uuid>) -> Vec<Uuid> {
    ids.sort_unstable();
    ids
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_organizations_for_pages_by_id_over_every_level_without_duplicates() {
    let (t, db) = setup().await;
    let owner = t.owner().await;
    let user = seed_user(&owner, "u@example.test").await;
    let other = seed_user(&owner, "other@example.test").await;
    let mut orgs = Vec::new();
    for slug in ["o1", "o2", "o3", "o4", "o5", "o6"] {
        orgs.push(seed_org(&owner, slug).await);
    }
    let ws = |org: Uuid, slug: &'static str| {
        let owner = &owner;
        async move { seed_workspace(owner, org, slug).await }
    };
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    // o1: organization level. o2: project level only. o3: two rows (organization and workspace).
    // o4: another user only. o5: archived. o6: workspace level only.
    let w2 = ws(orgs[1], "w").await;
    let p2 = seed_project(&owner, orgs[1], w2, user, "p").await;
    let w3 = ws(orgs[2], "w").await;
    let w6 = ws(orgs[5], "w").await;
    let role = MemberRole::Viewer;
    projects::upsert_membership(&tx, user, orgs[0], None, None, role, user)
        .await
        .unwrap();
    projects::upsert_membership(&tx, user, orgs[1], Some(w2), Some(p2), role, user)
        .await
        .unwrap();
    projects::upsert_membership(&tx, user, orgs[2], None, None, role, user)
        .await
        .unwrap();
    projects::upsert_membership(&tx, user, orgs[2], Some(w3), None, role, user)
        .await
        .unwrap();
    projects::upsert_membership(&tx, other, orgs[3], None, None, role, user)
        .await
        .unwrap();
    projects::upsert_membership(&tx, user, orgs[4], None, None, role, user)
        .await
        .unwrap();
    projects::upsert_membership(&tx, user, orgs[5], Some(w6), None, role, user)
        .await
        .unwrap();
    commit(tx).await.unwrap();
    owner
        .execute(
            "UPDATE organization SET archived_at = now() WHERE id = $1",
            &[&orgs[4]],
        )
        .await
        .unwrap();

    let expected = sorted(vec![orgs[0], orgs[1], orgs[2], orgs[5]]);
    let all = projects::list_organizations_for(&conn, user, None, 50)
        .await
        .unwrap();
    assert_eq!(all.iter().map(|o| o.id).collect::<Vec<_>>(), expected);
    // Keyset pages of 3 and 1: every organization once, in order.
    let first = projects::list_organizations_for(&conn, user, None, 3)
        .await
        .unwrap();
    let rest = projects::list_organizations_for(&conn, user, first.last().map(|o| o.id), 3)
        .await
        .unwrap();
    assert_eq!(first.len(), 3);
    assert_eq!(
        first.iter().chain(&rest).map(|o| o.id).collect::<Vec<_>>(),
        expected
    );
    // The other user sees only o4; a user with no membership sees nothing.
    let others = projects::list_organizations_for(&conn, other, None, 50)
        .await
        .unwrap();
    assert_eq!(
        others.iter().map(|o| o.id).collect::<Vec<_>>(),
        vec![orgs[3]]
    );
    assert!(
        projects::list_organizations_for(&conn, Uuid::now_v7(), None, 50)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_workspaces_and_projects_page_by_id_and_hide_archived_and_foreign_rows() {
    let (t, db) = setup().await;
    let owner = t.owner().await;
    let user = seed_user(&owner, "u@example.test").await;
    let org = seed_org(&owner, "o").await;
    let other_org = seed_org(&owner, "o-other").await;
    let mut ws_ids = Vec::new();
    for slug in ["w1", "w2", "w3", "w4"] {
        ws_ids.push(seed_workspace(&owner, org, slug).await);
    }
    seed_workspace(&owner, other_org, "w1").await;
    owner
        .execute(
            "UPDATE workspace SET archived_at = now() WHERE id = $1",
            &[&ws_ids[3]],
        )
        .await
        .unwrap();
    let conn = db.client().await.unwrap();

    let live = sorted(ws_ids[..3].to_vec());
    let page1 = projects::list_workspaces(&conn, org, None, 2)
        .await
        .unwrap();
    let page2 = projects::list_workspaces(&conn, org, page1.last().map(|w| w.id), 2)
        .await
        .unwrap();
    assert_eq!(page1.len(), 2);
    assert_eq!(
        page1.iter().chain(&page2).map(|w| w.id).collect::<Vec<_>>(),
        live
    );
    assert!(page1.iter().chain(&page2).all(|w| w.organization_id == org));

    let ws = ws_ids[0];
    let mut project_ids = Vec::new();
    for slug in ["p1", "p2", "p3"] {
        project_ids.push(seed_project(&owner, org, ws, user, slug).await);
    }
    seed_project(&owner, org, ws_ids[1], user, "p1").await;
    owner
        .execute(
            "UPDATE project SET archived_at = now() WHERE id = $1",
            &[&project_ids[2]],
        )
        .await
        .unwrap();
    let live = sorted(project_ids[..2].to_vec());
    let p1 = projects::list_projects(&conn, ws, None, 1).await.unwrap();
    let p2 = projects::list_projects(&conn, ws, p1.last().map(|p| p.id), 5)
        .await
        .unwrap();
    assert_eq!(p1.iter().chain(&p2).map(|p| p.id).collect::<Vec<_>>(), live);
    assert!(p1.iter().chain(&p2).all(|p| p.workspace_id == ws));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_members_returns_only_the_rows_exactly_at_the_scope_with_email_and_name() {
    let (t, db) = setup().await;
    let o = org_with_two_admins(&t, &db, "mem").await;
    let owner = t.owner().await;
    let ws_user = seed_user(&owner, "ws@example.test").await;
    let project = seed_project(&owner, o.id, o.ws, o.admin_a, "p").await;
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    projects::upsert_membership(
        &tx,
        ws_user,
        o.id,
        Some(o.ws),
        None,
        MemberRole::Operator,
        o.admin_a,
    )
    .await
    .unwrap();
    // The same user also holds a project row, and an organization admin holds a project row.
    projects::upsert_membership(
        &tx,
        ws_user,
        o.id,
        Some(o.ws),
        Some(project),
        MemberRole::Viewer,
        o.admin_a,
    )
    .await
    .unwrap();
    projects::upsert_membership(
        &tx,
        o.admin_a,
        o.id,
        Some(o.ws),
        Some(project),
        MemberRole::Maintainer,
        o.admin_a,
    )
    .await
    .unwrap();
    commit(tx).await.unwrap();

    // `ScopeChain` is non-exhaustive: the chains come from the store, read as the organization admin.
    let chain_of = |scope| {
        let conn = &conn;
        async move {
            projects::scope_chain(conn, o.admin_a, scope)
                .await
                .unwrap()
                .unwrap()
        }
    };
    let org_chain = chain_of(ScopeRef::Organization(o.id)).await;
    let ws_chain = chain_of(ScopeRef::Workspace(o.ws)).await;
    let project_chain = chain_of(ScopeRef::Project(project)).await;
    let rows = |c: ScopeChain, after: Option<Uuid>, limit| {
        let conn = &conn;
        async move {
            projects::list_members(conn, &c, after, limit)
                .await
                .unwrap()
        }
    };
    let org_rows = rows(org_chain.clone(), None, 50).await;
    assert_eq!(
        org_rows.iter().map(|m| m.user_id).collect::<Vec<_>>(),
        sorted(vec![o.admin_a, o.admin_b])
    );
    assert!(
        org_rows
            .iter()
            .all(|m| m.workspace_id.is_none() && m.project_id.is_none())
    );
    let a = org_rows.iter().find(|m| m.user_id == o.admin_a).unwrap();
    assert_eq!(
        (a.email.as_str(), a.display_name.as_str(), a.role),
        ("a-mem@example.test", "Test User", MemberRole::Admin)
    );
    let ws_rows = rows(ws_chain.clone(), None, 50).await;
    assert_eq!(ws_rows.len(), 1);
    assert_eq!(
        (ws_rows[0].user_id, ws_rows[0].role),
        (ws_user, MemberRole::Operator)
    );
    let project_rows = rows(project_chain.clone(), None, 50).await;
    assert_eq!(
        project_rows
            .iter()
            .map(|m| (m.user_id, m.role))
            .collect::<Vec<_>>(),
        {
            let mut v = vec![
                (ws_user, MemberRole::Viewer),
                (o.admin_a, MemberRole::Maintainer),
            ];
            v.sort_unstable_by_key(|(u, _)| *u);
            v
        }
    );
    // Pages of one, by user id.
    let first = rows(org_chain.clone(), None, 1).await;
    let second = rows(org_chain.clone(), first.last().map(|m| m.user_id), 1).await;
    let third = rows(org_chain.clone(), second.last().map(|m| m.user_id), 1).await;
    assert_eq!((first.len(), second.len(), third.len()), (1, 1, 0));
    assert_ne!(first[0].user_id, second[0].user_id);
}

// ---- D-1: do not disable the last active admin of an organization ----

async fn set_disabled(t: &TestDb, user: Uuid) {
    t.owner()
        .await
        .execute(
            "UPDATE app_user SET status = 'disabled' WHERE id = $1",
            &[&user],
        )
        .await
        .unwrap();
}

#[derive(Debug, PartialEq, Eq)]
enum Disable {
    Done,
    LastAdmin,
    Retry,
}

/// A replay of the store calls of `wb-server`'s `projects::check_user_disable` followed by the user
/// update of `api::auth::users::disable_user`, in the server's order: organization rows in id order,
/// then the user row, then the second read of the set. As with `remove_unless_last_admin`, it proves
/// the store side (the locks, the reads, the order); the HTTP proof is a black-box acceptance test.
async fn disable_path(mut conn: wb_store::db::Conn, user: Uuid) -> Disable {
    let tx = begin(&mut conn).await.unwrap();
    let first = projects::list_admin_org_ids(&tx, user).await.unwrap();
    let mut locked = Vec::new();
    for org in first {
        if projects::lock_organization(&tx, org).await.unwrap() {
            locked.push(org);
        }
    }
    projects::lock_user_for_update(&tx, user).await.unwrap();
    let again = projects::list_admin_org_ids(&tx, user).await.unwrap();
    if again.iter().any(|o| !locked.contains(o)) {
        return Disable::Retry;
    }
    for org in again {
        if projects::count_org_admins(&tx, org).await.unwrap() <= 1 {
            return Disable::LastAdmin;
        }
    }
    wb_store::auth::set_user_status(&tx, user, wb_domain::entity::UserStatus::Disabled)
        .await
        .unwrap()
        .expect("the user exists");
    commit(tx).await.unwrap();
    Disable::Done
}

async fn status_of(t: &TestDb, user: Uuid) -> String {
    t.owner()
        .await
        .query_one("SELECT status FROM app_user WHERE id = $1", &[&user])
        .await
        .unwrap()
        .get(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admin_counts_ignore_the_rows_of_disabled_users() {
    let (t, db) = setup().await;
    let o = org_with_two_admins(&t, &db, "dis-count").await;
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    assert_eq!(projects::count_org_admins(&tx, o.id).await.unwrap(), 2);
    for (org, user, want) in [(o.id, o.admin_a, 1), (o.id, o.admin_b, 1)] {
        assert_eq!(
            projects::count_other_active_org_admins(&tx, org, user)
                .await
                .unwrap(),
            want
        );
    }
    drop(tx);

    set_disabled(&t, o.admin_b).await;
    let tx = begin(&mut conn).await.unwrap();
    assert_eq!(projects::count_org_admins(&tx, o.id).await.unwrap(), 1);
    // The disabled admin leaves one active admin; the active one leaves none.
    assert_eq!(
        projects::count_other_active_org_admins(&tx, o.id, o.admin_b)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        projects::count_other_active_org_admins(&tx, o.id, o.admin_a)
            .await
            .unwrap(),
        0
    );
    drop(tx);

    set_disabled(&t, o.admin_a).await;
    let tx = begin(&mut conn).await.unwrap();
    assert_eq!(projects::count_org_admins(&tx, o.id).await.unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_admin_organizations_of_a_user_are_live_org_level_rows_of_an_active_user_in_id_order() {
    let (t, db) = setup().await;
    let o1 = org_with_two_admins(&t, &db, "adm-1").await;
    let o2 = org_with_two_admins(&t, &db, "adm-2").await;
    let o3 = org_with_two_admins(&t, &db, "adm-3").await;
    let user = o1.admin_a;
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    // The same user is an admin of o2 and o3 too; at o1 a second row at workspace level changes nothing.
    for org in [o3.id, o2.id] {
        projects::upsert_membership(&tx, user, org, None, None, MemberRole::Admin, user)
            .await
            .unwrap();
    }
    projects::upsert_membership(&tx, user, o1.id, Some(o1.ws), None, MemberRole::Admin, user)
        .await
        .unwrap();
    commit(tx).await.unwrap();

    let mut want = vec![o1.id, o2.id, o3.id];
    want.sort();
    let tx = begin(&mut conn).await.unwrap();
    assert_eq!(projects::list_admin_org_ids(&tx, user).await.unwrap(), want);
    drop(tx);

    // An organization-level maintainer row, an archived organization and a disabled user are out.
    t.owner()
        .await
        .batch_execute(&format!(
            "UPDATE membership SET role = 'maintainer' WHERE user_id = '{user}' AND organization_id = '{}' AND workspace_id IS NULL;
             UPDATE organization SET archived_at = now() WHERE id = '{}'",
            o2.id, o3.id
        ))
        .await
        .unwrap();
    let tx = begin(&mut conn).await.unwrap();
    assert_eq!(
        projects::list_admin_org_ids(&tx, user).await.unwrap(),
        vec![o1.id]
    );
    drop(tx);
    set_disabled(&t, user).await;
    let tx = begin(&mut conn).await.unwrap();
    assert!(
        projects::list_admin_org_ids(&tx, user)
            .await
            .unwrap()
            .is_empty()
    );
}

/// (b): the disable path waits on the organization lock of a concurrent admin change and, once that
/// commits, counts the committed state. A demotes `admin_b` while holding the lock; B (disable of
/// `admin_a`) waits at `lock_organization` and then sees one active admin. Without the lock B would
/// read two admins and disable the last one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_disable_path_waits_for_the_organization_lock_and_counts_the_committed_state() {
    let (t, db) = setup().await;
    let o = org_with_two_admins(&t, &db, "dis-lock").await;
    let mut conn_a = db.client().await.unwrap();
    let tx_a = begin(&mut conn_a).await.unwrap();
    assert!(projects::lock_organization(&tx_a, o.id).await.unwrap());

    let conn_b = db.client().await.unwrap();
    let pid_b = backend_pid(&conn_b).await;
    let b = tokio::spawn(disable_path(conn_b, o.admin_a));
    wait_until_blocked(&t, pid_b).await;
    assert!(!b.is_finished(), "B returned while A still holds the lock");

    assert!(
        projects::delete_membership(&tx_a, o.admin_b, o.id, None, None)
            .await
            .unwrap()
            .is_some()
    );
    commit(tx_a).await.unwrap();
    let got = tokio::time::timeout(TEN_SECONDS, b)
        .await
        .expect("B is still blocked after A committed")
        .unwrap();
    assert_eq!(got, Disable::LastAdmin);
    assert_eq!(status_of(&t, o.admin_a).await, "active");
}

/// The disable path's user lock and the share lock of a promotion exclude each other. A holds the
/// user row `FOR UPDATE` and disables the user; B's `lock_user_key_share` waits and then reads the
/// committed status `disabled`, so a promotion that raced with the disable is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_user_share_lock_waits_for_a_disable_and_reads_the_committed_status() {
    let (t, db) = setup().await;
    let target = seed_user(&*t.owner().await, "target@example.test").await;
    assert_eq!(
        {
            let mut c = db.client().await.unwrap();
            let tx = begin(&mut c).await.unwrap();
            projects::lock_user_key_share(&tx, target).await.unwrap()
        },
        Some(true)
    );
    let mut conn_a = db.client().await.unwrap();
    let tx_a = begin(&mut conn_a).await.unwrap();
    assert!(projects::lock_user_for_update(&tx_a, target).await.unwrap());

    let conn_b = db.client().await.unwrap();
    let pid_b = backend_pid(&conn_b).await;
    let b = tokio::spawn(async move {
        let mut conn = conn_b;
        let tx = begin(&mut conn).await.unwrap();
        projects::lock_user_key_share(&tx, target).await.unwrap()
    });
    wait_until_blocked(&t, pid_b).await;
    assert!(!b.is_finished());

    wb_store::auth::set_user_status(&tx_a, target, wb_domain::entity::UserStatus::Disabled)
        .await
        .unwrap();
    commit(tx_a).await.unwrap();
    let got = tokio::time::timeout(TEN_SECONDS, b)
        .await
        .expect("B is still blocked after A committed")
        .unwrap();
    assert_eq!(got, Some(false));
    // No such user: nothing to lock.
    let mut c = db.client().await.unwrap();
    let tx = begin(&mut c).await.unwrap();
    assert_eq!(
        projects::lock_user_key_share(&tx, Uuid::now_v7())
            .await
            .unwrap(),
        None
    );
    assert!(
        !projects::lock_user_for_update(&tx, Uuid::now_v7())
            .await
            .unwrap()
    );
}

/// The creator check of `create_organization` (server `projects.rs`): the transaction takes
/// `lock_user_key_share` on the creator first and writes the organization and the admin row only on
/// `Some(true)`. A holds the creator's user row `FOR UPDATE` and disables the creator; B runs that
/// sequence, waits (`pg_locks` shows B not granted, no sleep decides), and after A commits reads
/// `Some(false)`, so B writes no organization and no membership. Without the share lock B would
/// create an organization for a disabled user, who would then be its only admin.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_creator_share_lock_waits_for_a_disable_and_a_disabled_creator_creates_nothing() {
    let (t, db) = setup().await;
    let creator = seed_user(&*t.owner().await, "creator@example.test").await;
    let mut conn_a = db.client().await.unwrap();
    let tx_a = begin(&mut conn_a).await.unwrap();
    assert!(
        projects::lock_user_for_update(&tx_a, creator)
            .await
            .unwrap()
    );

    let conn_b = db.client().await.unwrap();
    let pid_b = backend_pid(&conn_b).await;
    let b = tokio::spawn(async move {
        let mut conn = conn_b;
        let tx = begin(&mut conn).await.unwrap();
        let active = projects::lock_user_key_share(&tx, creator).await.unwrap();
        if active == Some(true) {
            let org = projects::insert_organization(&tx, "creator-org", "Creator Org")
                .await
                .unwrap();
            projects::upsert_membership(
                &tx,
                creator,
                org.id,
                None,
                None,
                MemberRole::Admin,
                creator,
            )
            .await
            .unwrap();
            commit(tx).await.unwrap();
        }
        active
    });
    wait_until_blocked(&t, pid_b).await;
    assert!(
        !b.is_finished(),
        "B returned while A holds the user row FOR UPDATE"
    );

    wb_store::auth::set_user_status(&tx_a, creator, wb_domain::entity::UserStatus::Disabled)
        .await
        .unwrap();
    commit(tx_a).await.unwrap();
    let got = tokio::time::timeout(TEN_SECONDS, b)
        .await
        .expect("B is still blocked after A committed")
        .unwrap();
    assert_eq!(got, Some(false), "B reads the committed status: disabled");
    assert_eq!(status_of(&t, creator).await, "disabled");
    for (table, sql) in [
        ("organization", "SELECT count(*) FROM organization"),
        ("membership", "SELECT count(*) FROM membership"),
    ] {
        assert_eq!(count(&t, sql, &[]).await, 0, "B wrote a {table} row");
    }
}

/// The premise of the retry: a promotion holds the share lock of the user, the disable path's user
/// lock waits for it, and the second read of the set (a new statement, read committed) then shows
/// the organization the promotion committed. The first read, before the lock, did not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_promotion_that_commits_during_the_user_lock_shows_in_the_second_read_of_the_set() {
    let (t, db) = setup().await;
    let o = org_with_two_admins(&t, &db, "dis-retry").await;
    let user = seed_user(&*t.owner().await, "promoted@example.test").await;

    // Promotion: organization lock, then the share lock of the user, then the admin row.
    let mut conn_p = db.client().await.unwrap();
    let tx_p = begin(&mut conn_p).await.unwrap();
    assert!(projects::lock_organization(&tx_p, o.id).await.unwrap());
    assert_eq!(
        projects::lock_user_key_share(&tx_p, user).await.unwrap(),
        Some(true)
    );

    // Disable path: the first read has no organization, so no organization lock; it waits at the user lock.
    let mut conn_d = db.client().await.unwrap();
    let pid_d = backend_pid(&conn_d).await;
    let d = tokio::spawn(async move {
        let tx = begin(&mut conn_d).await.unwrap();
        let first = projects::list_admin_org_ids(&tx, user).await.unwrap();
        projects::lock_user_for_update(&tx, user).await.unwrap();
        let again = projects::list_admin_org_ids(&tx, user).await.unwrap();
        (first, again)
    });
    wait_until_blocked(&t, pid_d).await;

    projects::upsert_membership(&tx_p, user, o.id, None, None, MemberRole::Admin, o.admin_a)
        .await
        .unwrap();
    commit(tx_p).await.unwrap();
    let (first, again) = tokio::time::timeout(TEN_SECONDS, d)
        .await
        .expect("the disable path is still blocked after the promotion committed")
        .unwrap();
    assert!(first.is_empty());
    assert_eq!(again, vec![o.id]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disable_refuses_the_last_active_admin_and_passes_a_user_with_another_one() {
    let (t, db) = setup().await;
    let o = org_with_two_admins(&t, &db, "dis-last").await;
    let plain = seed_user(&*t.owner().await, "plain@example.test").await;

    // A user who is an admin nowhere (or only below organization level) disables as before.
    assert_eq!(
        disable_path(db.client().await.unwrap(), plain).await,
        Disable::Done
    );
    assert_eq!(status_of(&t, plain).await, "disabled");

    // Two active admins: the first disable passes, the second is the last active admin.
    assert_eq!(
        disable_path(db.client().await.unwrap(), o.admin_a).await,
        Disable::Done
    );
    assert_eq!(
        disable_path(db.client().await.unwrap(), o.admin_b).await,
        Disable::LastAdmin
    );
    assert_eq!(status_of(&t, o.admin_b).await, "active");
    // A disabled user disables again as a no-op: they count nowhere.
    assert_eq!(
        disable_path(db.client().await.unwrap(), o.admin_a).await,
        Disable::Done
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disable_is_refused_when_any_one_organization_would_be_left_without_an_active_admin() {
    let (t, db) = setup().await;
    let o1 = org_with_two_admins(&t, &db, "dis-multi-1").await;
    let o2 = org_with_two_admins(&t, &db, "dis-multi-2").await;
    // o1.admin_a is also the only admin of o2 once o2's other admins are gone.
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    projects::upsert_membership(
        &tx,
        o1.admin_a,
        o2.id,
        None,
        None,
        MemberRole::Admin,
        o1.admin_a,
    )
    .await
    .unwrap();
    commit(tx).await.unwrap();
    set_disabled(&t, o2.admin_a).await;
    set_disabled(&t, o2.admin_b).await;

    assert_eq!(
        disable_path(db.client().await.unwrap(), o1.admin_a).await,
        Disable::LastAdmin
    );
    assert_eq!(status_of(&t, o1.admin_a).await, "active");
}

/// The server's `guard_org_change` refuses a demotion or removal when
/// `count_other_active_org_admins` is 0, in both `set_membership` and `remove_membership`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_demotion_or_removal_is_refused_when_the_only_other_admin_is_disabled() {
    let (t, db) = setup().await;
    let o = org_with_two_admins(&t, &db, "dis-demote").await;
    let mut conn = db.client().await.unwrap();

    // Both active: either may go.
    let tx = begin(&mut conn).await.unwrap();
    assert_eq!(
        projects::count_other_active_org_admins(&tx, o.id, o.admin_a)
            .await
            .unwrap(),
        1
    );
    drop(tx);

    // admin_b disabled: admin_a is the last active admin, so taking the role from admin_a is refused
    // and its row stays; the row of the disabled admin_b is no obstacle and goes.
    set_disabled(&t, o.admin_b).await;
    assert!(!remove_unless_last_admin(&db, o.id, o.admin_a).await);
    assert!(remove_unless_last_admin(&db, o.id, o.admin_b).await);
    let tx = begin(&mut conn).await.unwrap();
    assert!(
        projects::get_membership(&tx, o.admin_a, o.id, None, None)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(projects::count_org_admins(&tx, o.id).await.unwrap(), 1);
}
