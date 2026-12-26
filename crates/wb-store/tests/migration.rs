//! Migration 0001 and its runner against a throwaway PostgreSQL (WB-001, task Q-04, criteria A-30 to A-40).
//!
//! These tests need the cluster of `scripts/pg-test-cluster.sh` and FAIL, never skip, without it
//! (contract 2.11). Each test makes its own database, so tests run in parallel without sharing data.
//! The expected tables, roles and rules are transcribed here from `docs/specs/WB-001-tasks.md`
//! section 2.11 and 9.5, not read back from the SQL file.
//!
//! Where a SQLSTATE alone could come from another rule (23505, 23503, 23502), the test pins the
//! cause: a positive control with the same shape, the constraint name or the column name.

mod common;

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

use common::*;
use wb_store::{MigrateError, Migration, embedded, migrate, migrate_with};

/// The 28 tables of `docs/p0/07` 3.1 to 3.7 (contract 2.11). `schema_migration` is the runner's own.
const TABLES: [&str; 28] = [
    "organization",
    "workspace",
    "project",
    "app_user",
    "user_session",
    "membership",
    "execution_node",
    "node_capability",
    "enrollment_token",
    "pki_ca",
    "node_project_consent",
    "agent_framework",
    "agent_definition",
    "workflow_definition",
    "workflow_run",
    "workflow_task",
    "workflow_timer",
    "approval",
    "agent_execution",
    "execution_policy_snapshot",
    "worker_instance",
    "event_stream",
    "platform_event",
    "command",
    "evidence_artifact",
    "secret_ref",
    "secret_fetch",
    "audit_record",
];

const APPEND_ONLY: [&str; 3] = [
    "platform_event",
    "audit_record",
    "execution_policy_snapshot",
];

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            write!(s, "{b:02x}").unwrap();
            s
        })
}

fn baseline_file() -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations/0001_baseline.sql"))
        .expect("migrations/0001_baseline.sql")
}

/// A fresh database with 0001 applied by the owner.
async fn migrated() -> TestDb {
    let db = TestDb::create().await;
    migrate(&db.owner_url)
        .await
        .expect("migrate on a fresh database");
    db
}

async fn public_tables(c: &tokio_postgres::Client) -> BTreeSet<String> {
    text_rows(
        c,
        "SELECT tablename::text FROM pg_tables WHERE schemaname = 'public'",
    )
    .await
    .into_iter()
    .collect()
}

// ---------------------------------------------------------------------------------------------
// Connection guard (no database needed)
// ---------------------------------------------------------------------------------------------

#[test]
fn guard_missing_variable_fails_and_names_the_cluster_script() {
    let err = guarded_url(OWNER_VAR, |_| None).unwrap_err();
    assert!(err.contains(OWNER_VAR), "{err}");
    assert!(err.contains("scripts/pg-test-cluster.sh"), "{err}");
}

#[test]
fn guard_accepts_explicit_local_urls() {
    for url in [
        "postgres://u:p@127.0.0.1:54329/db",
        "postgresql://u:p@127.0.0.1:54329/db",
        "postgres://u:p@localhost:54329/db",
        "postgres://u:p@[::1]:54329/db",
        "postgres://u:p@%2Ftmp%2Fsock:54329/db",
    ] {
        assert_eq!(check_local_url("X", url), Ok(()), "{url}");
        assert_eq!(
            guarded_url("X", |_| Some(url.to_string())).as_deref(),
            Ok(url)
        );
    }
}

#[test]
fn guard_refuses_port_5432_no_port_remote_hosts_and_odd_forms() {
    let cases = [
        ("postgres://u:p@127.0.0.1:5432/db", "5432"),
        ("postgres://u:p@localhost:5432/db", "5432"),
        ("postgres://u:p@%2Ftmp%2Fsock:5432/db", "5432"),
        ("postgres://u:p@127.0.0.1:54329,127.0.0.1:5432/db", "5432"),
        ("postgres://u:p@127.0.0.1:54329/db?port=5432", "5432"),
        ("postgres://u:p@127.0.0.1/db", "port"),
        ("postgres://u:p@localhost/db", "port"),
        ("postgres://u:p@db.example.com:54329/db", "host"),
        ("postgres://u:p@10.0.0.5:54329/db", "host"),
        ("postgres://u:p@127.0.0.1:54329,10.0.0.5:54329/db", "host"),
        (
            "postgres://u:p@127.0.0.1:54329/db?hostaddr=10.0.0.5",
            "hostaddr",
        ),
        ("postgres:///db?port=54329", "host"),
        ("host=127.0.0.1 port=54329 user=u password=p", "postgres://"),
        ("not a url", "postgres://"),
        ("", "postgres://"),
    ];
    for (url, why) in cases {
        let err = check_local_url("X", url).unwrap_err();
        assert!(err.contains(why), "{url}: {err}");
        assert!(
            !err.contains(":p@") && !err.contains("password=p"),
            "echoes a secret: {err}"
        );
        // The same refusal comes through the variable lookup.
        let via_env = guarded_url("X", |_| Some(url.to_string())).unwrap_err();
        assert_eq!(via_env, err);
    }
}

// ---------------------------------------------------------------------------------------------
// A-30 .. A-32: the runner
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a30_baseline_creates_the_28_tables_and_records_its_checksum() {
    let db = TestDb::create().await;
    let report = migrate(&db.owner_url).await.unwrap();
    assert_eq!(report.applied, [1, 2, 3]);
    assert!(report.already_applied.is_empty());

    let c = db.owner().await;
    let version: i32 = c
        .query_one("SHOW server_version_num", &[])
        .await
        .unwrap()
        .get::<_, String>(0)
        .parse()
        .unwrap();
    assert!(version >= 150_000, "server_version_num {version}");

    let mut expected: BTreeSet<String> = TABLES.iter().map(|t| t.to_string()).collect();
    assert_eq!(
        expected.len(),
        28,
        "the transcribed list has 28 distinct names"
    );
    expected.insert("schema_migration".into());
    assert_eq!(public_tables(&c).await, expected);

    let file = baseline_file();
    assert_eq!(
        embedded()[0].sql.as_bytes(),
        file.as_slice(),
        "embedded() is the file"
    );
    let row = c
        .query_one(
            "SELECT version, name, checksum, applied_at IS NOT NULL FROM schema_migration
             WHERE version = 1",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, i32>(0), 1);
    assert_eq!(row.get::<_, String>(1), "baseline");
    assert_eq!(row.get::<_, String>(2), sha256_hex(&file));
    assert!(row.get::<_, bool>(3));

    // Roles (contract 2.11, D18): the owner is no superuser; wb_app has no powerful attribute.
    let owner_super: bool = c
        .query_one(
            "SELECT rolsuper FROM pg_roles WHERE rolname = current_user",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert!(!owner_super, "the migration owner must not be a superuser");
    let app = c
        .query_one(
            "SELECT rolsuper, rolcreaterole, rolcreatedb, rolbypassrls FROM pg_roles WHERE rolname = 'wb_app'",
            &[],
        )
        .await
        .unwrap();
    for i in 0..4 {
        assert!(!app.get::<_, bool>(i), "wb_app attribute {i} must be off");
    }
}

#[tokio::test]
async fn a30_rerun_is_a_no_op_and_the_lock_is_released() {
    let db = migrated().await;
    let c = db.owner().await;
    let before = snapshot(&c, "schema_migration").await;
    let again = migrate(&db.owner_url).await.unwrap();
    assert!(again.applied.is_empty());
    assert_eq!(again.already_applied, [1, 2, 3]);
    assert_eq!(snapshot(&c, "schema_migration").await, before);
    assert_eq!(public_tables(&c).await.len(), 29);
    let free: bool = c
        .query_one("SELECT pg_try_advisory_lock($1)", &[&LOCK_KEY])
        .await
        .unwrap()
        .get(0);
    assert!(
        free,
        "the migration advisory lock must be free after migrate returns"
    );
}

#[tokio::test]
async fn a31_one_changed_byte_is_refused_and_nothing_changes() {
    let db = migrated().await;
    let c = db.owner().await;
    let tables_before = public_tables(&c).await;
    let rows_before = snapshot(&c, "schema_migration").await;
    let applied_checksum = sha256_hex(&baseline_file());

    // Negative control: the unchanged bytes are accepted.
    assert!(
        migrate_with(&db.owner_url, &embedded())
            .await
            .unwrap()
            .applied
            .is_empty()
    );

    // Change one byte in place (same length): the first character of the header comment.
    let mut changed = embedded();
    let mut bytes = std::mem::take(&mut changed[0].sql).into_bytes();
    let original_len = bytes.len();
    assert_ne!(bytes[0], b'+');
    bytes[0] = b'+';
    changed[0].sql = String::from_utf8(bytes).unwrap();
    assert_eq!(changed[0].sql.len(), original_len);

    let err = migrate_with(&db.owner_url, &changed).await.unwrap_err();
    match &err {
        MigrateError::ChecksumMismatch {
            version,
            recorded,
            current,
        } => {
            assert_eq!(*version, 1);
            assert_eq!(recorded, &applied_checksum);
            assert_eq!(current, &sha256_hex(changed[0].sql.as_bytes()));
            assert_ne!(recorded, current);
        }
        other => panic!("expected ChecksumMismatch, got {other:?}"),
    }
    assert_eq!(public_tables(&c).await, tables_before);
    assert_eq!(snapshot(&c, "schema_migration").await, rows_before);
}

#[tokio::test]
async fn a31_checksum_is_checked_before_any_pending_version_is_applied() {
    let db = migrated().await;
    let c = db.owner().await;
    let mut list = embedded();
    list[0].sql.push(' ');
    list.push(Migration {
        version: 9999,
        name: "extra".into(),
        sql: "CREATE TABLE extra_after_mismatch (a int);".into(),
    });
    let err = migrate_with(&db.owner_url, &list).await.unwrap_err();
    assert!(
        matches!(err, MigrateError::ChecksumMismatch { version: 1, .. }),
        "{err:?}"
    );
    assert!(!public_tables(&c).await.contains("extra_after_mismatch"));
    assert_eq!(
        text_rows(
            &c,
            "SELECT version::text FROM schema_migration ORDER BY version"
        )
        .await,
        ["1", "2", "3"]
    );
}

#[tokio::test]
async fn a31_version_unknown_to_the_binary_is_refused_and_an_added_version_applies_once() {
    let db = migrated().await;
    let err = migrate_with(&db.owner_url, &[]).await.unwrap_err();
    assert_eq!(err, MigrateError::UnknownVersion { version: 1 });

    let mut list = embedded();
    list.push(Migration {
        version: 9999,
        name: "extra".into(),
        sql: "CREATE TABLE extra_later (a int);".into(),
    });
    let report = migrate_with(&db.owner_url, &list).await.unwrap();
    assert_eq!(report.applied, [9999]);
    assert_eq!(report.already_applied, [1, 2, 3]);
    let again = migrate_with(&db.owner_url, &list).await.unwrap();
    assert!(again.applied.is_empty());
    assert_eq!(again.already_applied, [1, 2, 3, 9999]);
}

#[tokio::test]
async fn runner_failing_step_rolls_back_and_releases_the_lock() {
    let db = TestDb::create().await;
    let bad = [Migration {
        version: 1,
        name: "bad".into(),
        sql: "CREATE TABLE half_done (a int); SELECT 1 / 0;".into(),
    }];
    let err = migrate_with(&db.owner_url, &bad).await.unwrap_err();
    assert!(
        matches!(&err, MigrateError::Sql { version: 1, sqlstate: Some(s), .. } if s == "22012"),
        "{err:?}"
    );
    let c = db.owner().await;
    assert!(!public_tables(&c).await.contains("half_done"));
    assert!(
        text_rows(&c, "SELECT version::text FROM schema_migration")
            .await
            .is_empty()
    );
    let free: bool = c
        .query_one("SELECT pg_try_advisory_lock($1)", &[&LOCK_KEY])
        .await
        .unwrap()
        .get(0);
    assert!(free, "a failed run must not leave the lock held");
}

#[tokio::test]
async fn runner_refuses_the_app_role_with_a_step_zero_error_and_creates_nothing() {
    let db = TestDb::create().await;
    let err = migrate(&db.app_url).await.unwrap_err();
    assert!(
        matches!(&err, MigrateError::Sql { version: 0, sqlstate: Some(s), .. } if s == "42501"),
        "{err:?}"
    );
    let c = db.owner().await;
    assert!(public_tables(&c).await.is_empty());
}

#[tokio::test]
async fn runner_connect_errors_never_echo_the_url() {
    for url in [
        "postgres://user:s3cr3tpw@127.0.0.1:notaport/db",
        "postgres://user:s3cr3tpw@127.0.0.1:1/db",
    ] {
        let err = migrate(url).await.unwrap_err();
        assert!(matches!(err, MigrateError::Connect(_)), "{err:?}");
        let text = format!("{err} {err:?}");
        assert!(!text.contains("s3cr3tpw"), "the error leaks the password");
    }
}

/// Starts `n` migrate runs while a third session holds the migration lock, waits until all `n` are
/// queued on that lock, then releases it. The wait proves the runs really overlap and that the lock
/// comes before every other step.
async fn concurrent_runs(n: usize) {
    let db = TestDb::create().await;
    let holder = db.owner().await;
    holder
        .execute("SELECT pg_advisory_lock($1)", &[&LOCK_KEY])
        .await
        .unwrap();
    let runs: Vec<_> = (0..n)
        .map(|_| {
            let url = db.owner_url.clone();
            tokio::spawn(async move { migrate(&url).await })
        })
        .collect();

    let probe = db.owner().await;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let waiting: i64 = probe
            .query_one(
                "SELECT count(*) FROM pg_locks
                 WHERE locktype = 'advisory' AND NOT granted AND objsubid = 1
                   AND database = (SELECT oid FROM pg_database WHERE datname = current_database())
                   AND classid::bigint = ($1::bigint >> 32)
                   AND objid::bigint = ($1::bigint & 4294967295)",
                &[&LOCK_KEY],
            )
            .await
            .unwrap()
            .get(0);
        if waiting == n as i64 {
            break;
        }
        assert!(
            !runs.iter().any(|r| r.is_finished()),
            "a migrate run finished while the lock was held: it does not take the lock first"
        );
        assert!(
            Instant::now() < deadline,
            "only {waiting} of {n} runs are waiting on the migration lock"
        );
        tokio::task::yield_now().await;
    }
    let tracking: Option<String> = probe
        .query_one("SELECT to_regclass('schema_migration')::text", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(tracking, None, "no step may run before the lock is held");

    holder
        .execute("SELECT pg_advisory_unlock($1)", &[&LOCK_KEY])
        .await
        .unwrap();
    let mut reports = Vec::new();
    for run in runs {
        reports.push(run.await.unwrap().expect("a concurrent run must succeed"));
    }

    let appliers = reports.iter().filter(|r| r.applied == [1, 2, 3]).count();
    assert_eq!(appliers, 1, "exactly one run applies them: {reports:?}");
    for r in reports.iter().filter(|r| r.applied != [1, 2, 3]) {
        assert!(r.applied.is_empty(), "{r:?}");
        assert_eq!(r.already_applied, [1, 2, 3], "{r:?}");
    }
    assert_eq!(
        text_rows(
            &probe,
            "SELECT version::text FROM schema_migration ORDER BY version"
        )
        .await,
        ["1", "2", "3"],
        "one tracking row per version"
    );
    assert_eq!(public_tables(&probe).await.len(), 29);
    let free: bool = probe
        .query_one("SELECT pg_try_advisory_lock($1)", &[&LOCK_KEY])
        .await
        .unwrap()
        .get(0);
    assert!(free, "every run released the lock");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a32_two_concurrent_runs_apply_0001_exactly_once() {
    concurrent_runs(2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a32_four_concurrent_runs_apply_0001_exactly_once() {
    concurrent_runs(4).await;
}

// ---------------------------------------------------------------------------------------------
// A-33, A-34: the application role
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a33_app_role_cannot_alter_drop_or_create() {
    let db = migrated().await;
    let app = db.app().await;
    // Positive control: the app role can read; so the refusals below are about DDL.
    let n: i64 = app
        .query_one("SELECT count(*) FROM project", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(n, 0);

    for (what, sql) in [
        (
            "ALTER TABLE project ADD COLUMN",
            "ALTER TABLE project ADD COLUMN x int",
        ),
        ("DROP TABLE", "DROP TABLE project"),
        ("CREATE TABLE in public", "CREATE TABLE made_by_app (a int)"),
        (
            "CREATE INDEX",
            "CREATE INDEX made_by_app_idx ON project (slug)",
        ),
        (
            "DISABLE TRIGGER ALL on platform_event",
            "ALTER TABLE platform_event DISABLE TRIGGER ALL",
        ),
        (
            "DISABLE TRIGGER ALL on agent_definition",
            "ALTER TABLE agent_definition DISABLE TRIGGER ALL",
        ),
    ] {
        expect_db_error(app.batch_execute(sql).await, "42501", what);
    }
    let owner = db.owner().await;
    let cols: i64 = owner
        .query_one(
            "SELECT count(*) FROM information_schema.columns WHERE table_name = 'project' AND column_name = 'x'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(cols, 0);
    // Control: the owner runs the same ALTER, so the refusal above comes from the role, not the statement.
    owner
        .batch_execute("ALTER TABLE project ADD COLUMN x int")
        .await
        .unwrap();
}

#[tokio::test]
async fn a33_grant_matrix_of_the_app_role_is_exact() {
    let db = migrated().await;
    let c = db.owner().await;

    let mut all: Vec<&str> = TABLES.to_vec();
    all.push("schema_migration");
    let mut wrong = Vec::new();
    for table in all {
        let allowed: &[&str] = if APPEND_ONLY.contains(&table) {
            &["SELECT", "INSERT"]
        } else if table == "agent_definition"
            || table == "workflow_definition"
            || table == "agent_execution"
        {
            &["SELECT", "INSERT", "UPDATE"]
        } else if table == "schema_migration" {
            &["SELECT"]
        } else if table == "pki_ca" {
            // 0002 took UPDATE and DELETE (WB-009 2.7).
            &["SELECT", "INSERT"]
        } else {
            &["SELECT", "INSERT", "UPDATE", "DELETE"]
        };
        for privilege in [
            "SELECT",
            "INSERT",
            "UPDATE",
            "DELETE",
            "TRUNCATE",
            "REFERENCES",
            "TRIGGER",
        ] {
            let has: bool = c
                .query_one(
                    "SELECT has_table_privilege('wb_app', $1, $2)",
                    &[&format!("public.{table}"), &privilege],
                )
                .await
                .unwrap()
                .get(0);
            if has != allowed.contains(&privilege) {
                wrong.push(format!("{table}: {privilege} is {has}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "wb_app grants differ from contract 2.11: {wrong:#?}"
    );

    for (what, sql, expected) in [
        (
            "schema USAGE",
            "SELECT has_schema_privilege('wb_app', 'public', 'USAGE')",
            true,
        ),
        (
            "schema CREATE",
            "SELECT has_schema_privilege('wb_app', 'public', 'CREATE')",
            false,
        ),
        (
            "database CONNECT",
            "SELECT has_database_privilege('wb_app', current_database(), 'CONNECT')",
            true,
        ),
        (
            "database CREATE",
            "SELECT has_database_privilege('wb_app', current_database(), 'CREATE')",
            false,
        ),
        (
            "database TEMPORARY",
            "SELECT has_database_privilege('wb_app', current_database(), 'TEMPORARY')",
            false,
        ),
        (
            "owns relations",
            "SELECT EXISTS (SELECT 1 FROM pg_class c JOIN pg_roles r ON r.oid = c.relowner WHERE r.rolname = 'wb_app')",
            false,
        ),
        (
            "owns functions",
            "SELECT EXISTS (SELECT 1 FROM pg_proc p JOIN pg_roles r ON r.oid = p.proowner WHERE r.rolname = 'wb_app')",
            false,
        ),
    ] {
        let has: bool = c.query_one(sql, &[]).await.unwrap().get(0);
        assert_eq!(has, expected, "{what}");
    }

    // The tracking table is read-only for wb_app, in practice too.
    let app = db.app().await;
    app.query("SELECT version FROM schema_migration", &[])
        .await
        .unwrap();
    expect_db_error(
        app.batch_execute("DELETE FROM schema_migration").await,
        "42501",
        "app DELETE on schema_migration",
    );
    expect_db_error(
        app.batch_execute("UPDATE schema_migration SET name = 'x'")
            .await,
        "42501",
        "app UPDATE on schema_migration",
    );
}

#[tokio::test]
async fn a34_app_role_cannot_update_or_delete_append_only_rows() {
    let db = migrated().await;
    let owner = db.owner().await;
    let t = seed_tenancy(&owner, "a34").await;
    let stream = seed_stream(&owner, t.org).await;

    // The app role inserts the three rows itself: INSERT and SELECT work, so a 42501 below is
    // about UPDATE and DELETE, not about a missing schema privilege.
    let app = db.app().await;
    insert_event(&app, stream, 1, t.org).await.unwrap();
    insert_audit(&app, 1).await.unwrap();
    insert_snapshot(&app, t.org, t.project).await.unwrap();
    for table in APPEND_ONLY {
        let n: i64 = app
            .query_one(&format!("SELECT count(*) FROM {table}"), &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(n, 1, "{table}");
    }

    let before: Vec<_> = {
        let mut v = Vec::new();
        for table in APPEND_ONLY {
            v.push(snapshot(&owner, table).await);
        }
        v
    };
    let cases = [
        (
            "UPDATE platform_event",
            "UPDATE platform_event SET payload = '{\"x\":1}'::jsonb",
        ),
        ("DELETE platform_event", "DELETE FROM platform_event"),
        (
            "UPDATE audit_record",
            "UPDATE audit_record SET action = 'changed'",
        ),
        ("DELETE audit_record", "DELETE FROM audit_record"),
        (
            "UPDATE execution_policy_snapshot",
            "UPDATE execution_policy_snapshot SET content_sha256 = 'changed'",
        ),
        (
            "DELETE execution_policy_snapshot",
            "DELETE FROM execution_policy_snapshot",
        ),
    ];
    assert_eq!(cases.len(), 6);
    for (what, sql) in cases {
        expect_db_error(app.batch_execute(sql).await, "42501", what);
    }
    let after: Vec<_> = {
        let mut v = Vec::new();
        for table in APPEND_ONLY {
            v.push(snapshot(&owner, table).await);
        }
        v
    };
    assert_eq!(before, after, "the rows are unchanged");
}

// ---------------------------------------------------------------------------------------------
// A-35: immutability triggers (as the owner, who has the privilege)
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a35_owner_cannot_update_delete_or_truncate_append_only_rows() {
    let db = migrated().await;
    let c = db.owner().await;
    let t = seed_tenancy(&c, "a35").await;
    let stream = seed_stream(&c, t.org).await;
    insert_event(&c, stream, 1, t.org).await.unwrap();
    insert_audit(&c, 1).await.unwrap();
    insert_snapshot(&c, t.org, t.project).await.unwrap();

    // Control: an UPDATE on a table with no trigger works for the owner, so the refusals below come
    // from the triggers and not from a missing privilege.
    c.batch_execute("UPDATE organization SET name = 'renamed'")
        .await
        .unwrap();

    let before: Vec<_> = {
        let mut v = Vec::new();
        for table in APPEND_ONLY {
            v.push(snapshot(&c, table).await);
        }
        v
    };
    for (what, sql) in [
        (
            "UPDATE platform_event",
            "UPDATE platform_event SET payload = '{\"x\":1}'::jsonb",
        ),
        ("DELETE platform_event", "DELETE FROM platform_event"),
        (
            "UPDATE audit_record",
            "UPDATE audit_record SET action = 'changed'",
        ),
        ("DELETE audit_record", "DELETE FROM audit_record"),
        (
            "UPDATE execution_policy_snapshot",
            "UPDATE execution_policy_snapshot SET content_sha256 = 'changed'",
        ),
        (
            "DELETE execution_policy_snapshot",
            "DELETE FROM execution_policy_snapshot",
        ),
        ("TRUNCATE platform_event", "TRUNCATE platform_event CASCADE"),
        ("TRUNCATE audit_record", "TRUNCATE audit_record"),
        (
            "TRUNCATE execution_policy_snapshot",
            "TRUNCATE execution_policy_snapshot CASCADE",
        ),
    ] {
        let err = expect_db_error(c.batch_execute(sql).await, "23001", what);
        assert!(
            err.message().contains("append-only"),
            "{what}: {}",
            err.message()
        );
    }
    let after: Vec<_> = {
        let mut v = Vec::new();
        for table in APPEND_ONLY {
            v.push(snapshot(&c, table).await);
        }
        v
    };
    assert_eq!(before, after, "the rows are unchanged");
}

#[tokio::test]
async fn a35_definitions_allow_only_archived_at_to_change() {
    let db = migrated().await;
    let c = db.owner().await;
    let t = seed_tenancy(&c, "a35d").await;
    let agent = seed_agent_definition(&c, &t, "agent").await;
    let wf = seed_workflow_definition(&c, &t, "wf").await;

    for (table, id, column) in [
        ("agent_definition", agent, "name"),
        ("agent_definition", agent, "prompt_template"),
        ("workflow_definition", wf, "name"),
        ("workflow_definition", wf, "spec_sha256"),
    ] {
        let before = snapshot(&c, table).await;
        let err = expect_db_error(
            c.execute(
                &format!("UPDATE {table} SET {column} = 'changed' WHERE id = $1"),
                &[&id],
            )
            .await,
            "23001",
            &format!("UPDATE {table}.{column}"),
        );
        assert!(err.message().contains("archived_at"), "{}", err.message());
        // A change that also touches archived_at is still refused.
        expect_db_error(
            c.execute(
                &format!(
                    "UPDATE {table} SET {column} = 'changed', archived_at = now() WHERE id = $1"
                ),
                &[&id],
            )
            .await,
            "23001",
            &format!("UPDATE {table}.{column} with archived_at"),
        );
        expect_db_error(
            c.execute(&format!("DELETE FROM {table} WHERE id = $1"), &[&id])
                .await,
            "23001",
            &format!("DELETE {table}"),
        );
        assert_eq!(snapshot(&c, table).await, before, "{table} unchanged");
    }
    expect_db_error(
        c.batch_execute("TRUNCATE agent_definition CASCADE").await,
        "23001",
        "TRUNCATE agent_definition",
    );
    expect_db_error(
        c.batch_execute("TRUNCATE workflow_definition CASCADE")
            .await,
        "23001",
        "TRUNCATE workflow_definition",
    );

    // Control: archiving is the one allowed change, and nothing else moves.
    for (table, id) in [("agent_definition", agent), ("workflow_definition", wf)] {
        let others = format!("SELECT (to_jsonb(t) - 'archived_at')::text FROM {table} t");
        let before = text_rows(&c, &others).await;
        let archived = c
            .execute(
                &format!("UPDATE {table} SET archived_at = now() WHERE id = $1"),
                &[&id],
            )
            .await
            .unwrap();
        assert_eq!(archived, 1, "{table}");
        assert_eq!(text_rows(&c, &others).await, before, "{table}");
        let set: bool = c
            .query_one(&format!("SELECT archived_at IS NOT NULL FROM {table}"), &[])
            .await
            .unwrap()
            .get(0);
        assert!(set, "{table}");
    }
}

// ---------------------------------------------------------------------------------------------
// A-36 .. A-38: keys
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a36_project_scoped_row_with_another_workspace_or_organization_is_refused() {
    let db = migrated().await;
    let c = db.owner().await;
    let t = seed_tenancy(&c, "a36").await; // project p1 sits in workspace w1 of org a36
    let ws2 = seed_workspace(&c, t.org, "w2").await; // same organization, other workspace
    let org_b = seed_org(&c, "a36b").await;

    fn fk(err: &tokio_postgres::error::DbError, table: &str) {
        assert_eq!(err.table(), Some(table));
        assert!(
            err.constraint().is_some_and(|n| n.ends_with("fkey")),
            "{:?}",
            err.constraint()
        );
    }

    // workflow_definition: the same insert is accepted with w1 and refused with w2 or another organization.
    let wf = "INSERT INTO workflow_definition (id, organization_id, workspace_id, project_id, name, version,
                  spec, spec_sha256, created_by)
              VALUES (gen_random_uuid(), $1, $2, $3, $4, 1, '{}'::jsonb, 'sha', $5)";
    c.execute(wf, &[&t.org, &t.ws, &t.project, &"ok", &t.user])
        .await
        .unwrap();
    let e = expect_db_error(
        c.execute(wf, &[&t.org, &ws2, &t.project, &"bad-ws", &t.user])
            .await,
        "23503",
        "workflow_definition with the workspace of another workspace",
    );
    fk(&e, "workflow_definition");
    let e = expect_db_error(
        c.execute(wf, &[&org_b, &t.ws, &t.project, &"bad-org", &t.user])
            .await,
        "23503",
        "workflow_definition with another organization",
    );
    fk(&e, "workflow_definition");

    // node_project_consent (one node per insert: the active-consent key is per node and project).
    let consent = "INSERT INTO node_project_consent (id, organization_id, workspace_id, project_id, node_id, granted_by, scope)
                   VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, '{}'::jsonb)";
    let (n1, n2) = (seed_node(&c, t.org).await, seed_node(&c, t.org).await);
    c.execute(consent, &[&t.org, &t.ws, &t.project, &n1, &t.user])
        .await
        .unwrap();
    let e = expect_db_error(
        c.execute(consent, &[&t.org, &ws2, &t.project, &n2, &t.user])
            .await,
        "23503",
        "node_project_consent with the workspace of another workspace",
    );
    fk(&e, "node_project_consent");

    // agent_definition scoped to a project.
    let agent = "INSERT INTO agent_definition (id, organization_id, workspace_id, project_id, name, version,
                     framework_id, prompt_template, created_by)
                 VALUES (gen_random_uuid(), $1, $2, $3, $4, 1, 'claude-code', 'p', $5)";
    c.execute(agent, &[&t.org, &t.ws, &t.project, &"a-ok", &t.user])
        .await
        .unwrap();
    let e = expect_db_error(
        c.execute(agent, &[&t.org, &ws2, &t.project, &"a-bad", &t.user])
            .await,
        "23503",
        "agent_definition with the workspace of another workspace",
    );
    fk(&e, "agent_definition");

    // membership: one user per insert (the scope key is per user).
    let member =
        "INSERT INTO membership (id, user_id, organization_id, workspace_id, project_id, role)
                  VALUES (gen_random_uuid(), $1, $2, $3, $4, 'viewer')";
    let (u1, u2, u3) = (
        seed_user(&c, "m1@example.test").await,
        seed_user(&c, "m2@example.test").await,
        seed_user(&c, "m3@example.test").await,
    );
    c.execute(member, &[&u1, &t.org, &t.ws, &t.project])
        .await
        .unwrap();
    let e = expect_db_error(
        c.execute(member, &[&u2, &t.org, &ws2, &t.project]).await,
        "23503",
        "membership with the workspace of another workspace",
    );
    fk(&e, "membership");
    // A project without a workspace would skip the MATCH SIMPLE key: a CHECK stops it (D18).
    let none: Option<uuid::Uuid> = None;
    expect_db_error(
        c.execute(member, &[&u3, &t.org, &none, &t.project]).await,
        "23514",
        "membership with a project and no workspace",
    );

    // secret_ref: the project must belong to the organization.
    let secret = "INSERT INTO secret_ref (id, organization_id, project_id, purpose, provider, name,
                      ciphertext, wrapped_dek, key_id, created_by)
                  VALUES (gen_random_uuid(), $1, $2, 'git_token', 'github', $3, 'ab'::bytea, 'cd'::bytea, 'k', $4)";
    c.execute(secret, &[&t.org, &t.project, &"s-ok", &t.user])
        .await
        .unwrap();
    let e = expect_db_error(
        c.execute(secret, &[&org_b, &t.project, &"s-bad", &t.user])
            .await,
        "23503",
        "secret_ref with the project of another organization",
    );
    fk(&e, "secret_ref");
}

#[tokio::test]
async fn a37_duplicate_event_key_is_refused() {
    let db = migrated().await;
    let c = db.owner().await;
    let t = seed_tenancy(&c, "a37").await;
    let stream = seed_stream(&c, t.org).await;
    insert_event(&c, stream, 1, t.org).await.unwrap();
    // Controls: another seq on the same stream, and the same seq on another stream, are accepted.
    insert_event(&c, stream, 2, t.org).await.unwrap();
    let other = seed_stream(&c, t.org).await;
    insert_event(&c, other, 1, t.org).await.unwrap();

    // `insert_event` gives every row a fresh event_id, so only (stream_id, seq) can collide.
    let err = expect_db_error(
        insert_event(&c, stream, 1, t.org).await,
        "23505",
        "duplicate (stream_id, seq)",
    );
    assert_eq!(err.table(), Some("platform_event"));
    assert_eq!(err.constraint(), Some("platform_event_pkey"));

    // The unique event_id is a different rule with a different constraint.
    let reuse = c
        .execute(
            "INSERT INTO platform_event (stream_id, seq, event_id, event_type, schema_version, organization_id,
                 source_type, source_id, correlation_id, occurred_at, payload)
             SELECT stream_id, 3, event_id, event_type, schema_version, organization_id, source_type, source_id,
                 correlation_id, occurred_at, payload
             FROM platform_event WHERE stream_id = $1 AND seq = 1",
            &[&stream],
        )
        .await;
    let err = expect_db_error(reuse, "23505", "duplicate event_id");
    assert_ne!(err.constraint(), Some("platform_event_pkey"));
    let n: i64 = c
        .query_one("SELECT count(*) FROM platform_event", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(n, 3);
}

#[tokio::test]
async fn a38_membership_duplicate_with_null_scope_is_refused() {
    let db = migrated().await;
    let c = db.owner().await;
    let t = seed_tenancy(&c, "a38").await;
    let other_user = seed_user(&c, "other@example.test").await;
    let none: Option<uuid::Uuid> = None;
    let insert =
        "INSERT INTO membership (id, user_id, organization_id, workspace_id, project_id, role)
                  VALUES (gen_random_uuid(), $1, $2, $3, $4, $5)";

    c.execute(insert, &[&t.user, &t.org, &none, &none, &"viewer"])
        .await
        .unwrap();
    // The new row has its own id and another role: only the scope key can refuse it.
    let err = expect_db_error(
        c.execute(insert, &[&t.user, &t.org, &none, &none, &"admin"])
            .await,
        "23505",
        "second organization-level membership",
    );
    assert_eq!(err.table(), Some("membership"));
    assert_eq!(err.constraint(), Some("membership_scope_key"));

    // Controls: another user, a workspace-level and a project-level row of the same user are fine.
    c.execute(insert, &[&other_user, &t.org, &none, &none, &"viewer"])
        .await
        .unwrap();
    c.execute(insert, &[&t.user, &t.org, &t.ws, &none, &"viewer"])
        .await
        .unwrap();
    c.execute(insert, &[&t.user, &t.org, &t.ws, &t.project, &"viewer"])
        .await
        .unwrap();

    // Duplicates one level down, one NULL and no NULL.
    let err = expect_db_error(
        c.execute(insert, &[&t.user, &t.org, &t.ws, &none, &"admin"])
            .await,
        "23505",
        "second workspace-level membership",
    );
    assert_eq!(err.constraint(), Some("membership_scope_key"));
    let err = expect_db_error(
        c.execute(insert, &[&t.user, &t.org, &t.ws, &t.project, &"admin"])
            .await,
        "23505",
        "second project-level membership",
    );
    assert_eq!(err.constraint(), Some("membership_scope_key"));
    let n: i64 = c
        .query_one("SELECT count(*) FROM membership", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(n, 4);
}

// ---------------------------------------------------------------------------------------------
// A-39, A-40: seed
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a39_a40_seed_has_the_seven_frameworks_and_only_claude_code_is_enabled() {
    let db = migrated().await;
    let c = db.app().await; // wb_app can read the seed
    let ids = text_rows(&c, "SELECT id FROM agent_framework ORDER BY id").await;
    let mut expected = vec![
        "claude-code",
        "codex",
        "custom",
        "native",
        "langgraph",
        "crewai",
        "openai-agents",
    ];
    expected.sort_unstable();
    assert_eq!(ids, expected);
    let enabled = text_rows(
        &c,
        "SELECT id FROM agent_framework WHERE enabled ORDER BY id",
    )
    .await;
    assert_eq!(enabled, ["claude-code"]);
}

// ---------------------------------------------------------------------------------------------
// D16, D17 (W2b): creator columns, idempotency key, worker_instance start data
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn d16_creator_columns_and_idempotency_key_are_not_null() {
    let db = migrated().await;
    let c = db.owner().await;
    let t = seed_tenancy(&c, "d16").await;
    let wf = seed_workflow_definition(&c, &t, "wf").await;

    // Control: the same project insert is accepted with created_by.
    seed_project(&c, t.org, t.ws, t.user, "with-creator").await;

    let col = |e: &tokio_postgres::error::DbError, table: &str, column: &str| {
        assert_eq!(e.table(), Some(table));
        assert_eq!(e.column(), Some(column));
    };

    let e = expect_db_error(
        c.execute(
            "INSERT INTO project (id, organization_id, workspace_id, slug, name)
             VALUES (gen_random_uuid(), $1, $2, 'no-creator', 'P')",
            &[&t.org, &t.ws],
        )
        .await,
        "23502",
        "project without created_by",
    );
    col(&e, "project", "created_by");

    let e = expect_db_error(
        c.execute(
            "INSERT INTO agent_definition (id, organization_id, name, version, framework_id, prompt_template)
             VALUES (gen_random_uuid(), $1, 'n', 1, 'claude-code', 'p')",
            &[&t.org],
        )
        .await,
        "23502",
        "agent_definition without created_by",
    );
    col(&e, "agent_definition", "created_by");

    let e = expect_db_error(
        c.execute(
            "INSERT INTO workflow_definition (id, organization_id, workspace_id, project_id, name, version, spec, spec_sha256)
             VALUES (gen_random_uuid(), $1, $2, $3, 'n', 1, '{}'::jsonb, 'sha')",
            &[&t.org, &t.ws, &t.project],
        )
        .await,
        "23502",
        "workflow_definition without created_by",
    );
    col(&e, "workflow_definition", "created_by");

    let e = expect_db_error(
        c.execute(
            "INSERT INTO enrollment_token (id, organization_id, token_hash, node_kind, expires_at)
             VALUES (gen_random_uuid(), $1, repeat('a', 64), 'shared', now())",
            &[&t.org],
        )
        .await,
        "23502",
        "enrollment_token without created_by",
    );
    col(&e, "enrollment_token", "created_by");

    let e = expect_db_error(
        c.execute(
            "INSERT INTO secret_ref (id, purpose, provider, name, ciphertext, wrapped_dek, key_id)
             VALUES (gen_random_uuid(), 'model_api_key', 'anthropic', 'k', 'ab'::bytea, 'cd'::bytea, 'k')",
            &[],
        )
        .await,
        "23502",
        "secret_ref without created_by",
    );
    col(&e, "secret_ref", "created_by");

    let e = expect_db_error(
        c.execute(
            "INSERT INTO workflow_run (id, organization_id, workspace_id, project_id, workflow_definition_id, state, idempotency_key)
             VALUES (gen_random_uuid(), $1, $2, $3, $4, 'created', 'k1')",
            &[&t.org, &t.ws, &t.project, &wf],
        )
        .await,
        "23502",
        "workflow_run without submitted_by",
    );
    col(&e, "workflow_run", "submitted_by");

    let run = "INSERT INTO workflow_run (id, organization_id, workspace_id, project_id, workflow_definition_id, state, submitted_by";
    let e = expect_db_error(
        c.execute(
            &format!("{run}) VALUES (gen_random_uuid(), $1, $2, $3, $4, 'created', $5)"),
            &[&t.org, &t.ws, &t.project, &wf, &t.user],
        )
        .await,
        "23502",
        "workflow_run without idempotency_key",
    );
    col(&e, "workflow_run", "idempotency_key");
    // Control: with the key the same row is accepted, and the key is unique per project.
    let with_key = format!(
        "{run}, idempotency_key) VALUES (gen_random_uuid(), $1, $2, $3, $4, 'created', $5, 'k1')"
    );
    c.execute(&with_key, &[&t.org, &t.ws, &t.project, &wf, &t.user])
        .await
        .unwrap();
    expect_db_error(
        c.execute(&with_key, &[&t.org, &t.ws, &t.project, &wf, &t.user])
            .await,
        "23505",
        "workflow_run with a repeated idempotency_key",
    );

    // membership.created_by stays nullable (the first membership can come from an operator command).
    c.execute(
        "INSERT INTO membership (id, user_id, organization_id, role) VALUES (gen_random_uuid(), $1, $2, 'admin')",
        &[&t.user, &t.org],
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn d16_personal_enrollment_token_needs_an_owner() {
    let db = migrated().await;
    let c = db.owner().await;
    let t = seed_tenancy(&c, "d16t").await;
    let none: Option<uuid::Uuid> = None;
    let insert = "INSERT INTO enrollment_token (id, organization_id, token_hash, node_kind, owner_user_id, created_by, expires_at)
                  VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, now())";
    // Controls: a shared token without owner and a personal token with owner are accepted.
    c.execute(
        insert,
        &[&t.org, &"a".repeat(64), &"shared", &none, &t.user],
    )
    .await
    .unwrap();
    c.execute(
        insert,
        &[&t.org, &"b".repeat(64), &"personal", &t.user, &t.user],
    )
    .await
    .unwrap();
    let e = expect_db_error(
        c.execute(
            insert,
            &[&t.org, &"c".repeat(64), &"personal", &none, &t.user],
        )
        .await,
        "23514",
        "personal enrollment_token without owner_user_id",
    );
    assert_eq!(e.table(), Some("enrollment_token"));
}

#[tokio::test]
async fn d17_worker_instance_start_data_is_optional_but_its_identity_is_not() {
    let db = migrated().await;
    let c = db.owner().await;
    let chain = seed_execution_chain(&c, "d17").await;
    let (org, exec, node) = (chain.tenancy.org, chain.execution, chain.node);

    // started_at, daemon_boot_id and isolation_profile are absent: accepted, and stored as NULL.
    c.execute(
        "INSERT INTO worker_instance (id, organization_id, agent_execution_id, attempt, fence, node_id)
         VALUES (gen_random_uuid(), $1, $2, 1, 1, $3)",
        &[&org, &exec, &node],
    )
    .await
    .unwrap();
    let row = c
        .query_one(
            "SELECT started_at IS NULL, daemon_boot_id IS NULL, isolation_profile IS NULL FROM worker_instance",
            &[],
        )
        .await
        .unwrap();
    for i in 0..3 {
        assert!(row.get::<_, bool>(i), "column {i} is NULL");
    }
    // They can be set later, and isolation_profile keeps its value check.
    c.execute(
        "UPDATE worker_instance SET started_at = now(), daemon_boot_id = gen_random_uuid(), isolation_profile = 'container'",
        &[],
    )
    .await
    .unwrap();
    expect_db_error(
        c.execute("UPDATE worker_instance SET isolation_profile = 'vm'", &[])
            .await,
        "23514",
        "isolation_profile outside its values",
    );

    // attempt, fence, node_id and agent_execution_id stay NOT NULL.
    for (column, sql) in [
        (
            "attempt",
            "INSERT INTO worker_instance (id, organization_id, agent_execution_id, fence, node_id)
             VALUES (gen_random_uuid(), $1, $2, 2, $3)",
        ),
        (
            "fence",
            "INSERT INTO worker_instance (id, organization_id, agent_execution_id, attempt, node_id)
             VALUES (gen_random_uuid(), $1, $2, 1, $3)",
        ),
        (
            "node_id",
            "INSERT INTO worker_instance (id, organization_id, agent_execution_id, attempt, fence)
             VALUES (gen_random_uuid(), $1, $2, 1, 2)",
        ),
    ] {
        let result = if column == "node_id" {
            c.execute(sql, &[&org, &exec]).await
        } else {
            c.execute(sql, &[&org, &exec, &node]).await
        };
        let e = expect_db_error(result, "23502", &format!("worker_instance without {column}"));
        assert_eq!(e.column(), Some(column));
    }
    expect_db_error(
        c.execute(
            "INSERT INTO worker_instance (id, organization_id, attempt, fence, node_id)
             VALUES (gen_random_uuid(), $1, 1, 2, $2)",
            &[&org, &node],
        )
        .await,
        "23502",
        "worker_instance without agent_execution_id",
    );
}

// =============================================================================================
// Review fixes D19, D23, D24, D39 (task Q-08). Expectations come from WB-001 section 10.2.
// =============================================================================================

/// Pins a foreign-key refusal: SQLSTATE 23503 on `table`, raised by a `*_fkey` constraint (so a
/// missing row or a CHECK cannot stand in for the composite key).
fn assert_fk(err: &tokio_postgres::error::DbError, table: &str) {
    assert_eq!(err.table(), Some(table), "{err:?}");
    assert!(
        err.constraint().is_some_and(|n| n.ends_with("fkey")),
        "{:?}",
        err.constraint()
    );
}

/// Two organizations; org A also has a second project. Fixtures are made as the owner, the
/// inserts under test run as `wb_app` (the role whose writes the keys must stop).
struct World {
    db: TestDb,
    a: ExecutionChain,
    /// Another project of organization A.
    project2: uuid::Uuid,
    /// Organization B, with its own project.
    b: Tenancy,
    node_b: uuid::Uuid,
    agent_b: uuid::Uuid,
    wf_b: uuid::Uuid,
    snap_b: uuid::Uuid,
    wf_p2: uuid::Uuid,
    snap_p2: uuid::Uuid,
    snap_a: uuid::Uuid,
}

async fn world(tag: &str) -> World {
    let db = migrated().await;
    let c = db.owner().await;
    let a = seed_execution_chain(&c, &format!("{tag}a")).await;
    let t = &a.tenancy;
    let project2 = seed_project(&c, t.org, t.ws, t.user, "p2").await;
    let b = seed_tenancy(&c, &format!("{tag}b")).await;
    let node_b = seed_node(&c, b.org).await;
    let agent_b = seed_agent_definition(&c, &b, "agent-b").await;
    let wf_b = seed_workflow_definition(&c, &b, "wf-b").await;
    let snap_b = seed_snapshot(&c, b.org, b.project, "cli-login").await;
    let t2 = Tenancy {
        project: project2,
        user: t.user,
        org: t.org,
        ws: t.ws,
    };
    let wf_p2 = seed_workflow_definition(&c, &t2, "wf-p2").await;
    let snap_p2 = seed_snapshot(&c, t.org, project2, "cli-login").await;
    let snap_a = seed_snapshot(&c, t.org, t.project, "cli-login").await;
    drop(c);
    World {
        db,
        a,
        project2,
        b,
        node_b,
        agent_b,
        wf_b,
        snap_b,
        wf_p2,
        snap_p2,
        snap_a,
    }
}

/// `agent_execution` insert as the app role, for the cases that cross a key.
#[allow(clippy::too_many_arguments)]
async fn app_insert_execution(
    app: &tokio_postgres::Client,
    w: &World,
    agent: uuid::Uuid,
    node: Option<uuid::Uuid>,
    snapshot: Option<uuid::Uuid>,
    mode: Option<&str>,
) -> Result<u64, tokio_postgres::Error> {
    let t = &w.a.tenancy;
    app.execute(
        "INSERT INTO agent_execution (id, task_id, run_id, organization_id, workspace_id, project_id,
             agent_definition_id, framework_id, state, input, node_id, policy_snapshot_id, credential_mode)
         VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6, 'claude-code', 'created', '{}'::jsonb, $7, $8, $9)",
        &[
            &w.a.task,
            &w.a.run,
            &t.org,
            &t.ws,
            &t.project,
            &agent,
            &node,
            &snapshot,
            &mode,
        ],
    )
    .await
}

// ---- D23: one test per new composite key (23503 across organizations or projects) ----------

#[tokio::test]
async fn d23_node_project_consent_node_must_belong_to_the_organization() {
    let w = world("d23c").await;
    let (t, app) = (&w.a.tenancy, w.db.app().await);
    let sql = "INSERT INTO node_project_consent (id, organization_id, workspace_id, project_id, node_id, granted_by, scope)
               VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, '{}'::jsonb)";
    let e = expect_db_error(
        app.execute(sql, &[&t.org, &t.ws, &t.project, &w.node_b, &t.user])
            .await,
        "23503",
        "consent for a node of another organization",
    );
    assert_fk(&e, "node_project_consent");
    app.execute(sql, &[&t.org, &t.ws, &t.project, &w.a.node, &t.user])
        .await
        .expect("same-organization node is accepted");
}

#[tokio::test]
async fn d23_agent_execution_node_must_belong_to_the_organization() {
    let w = world("d23n").await;
    let app = w.db.app().await;
    let e = expect_db_error(
        app_insert_execution(&app, &w, w.a.agent, Some(w.node_b), None, None).await,
        "23503",
        "execution on a node of another organization",
    );
    assert_fk(&e, "agent_execution");
    app_insert_execution(&app, &w, w.a.agent, Some(w.a.node), None, None)
        .await
        .expect("same-organization node is accepted");
}

#[tokio::test]
async fn d23_command_node_must_belong_to_the_organization() {
    let w = world("d23m").await;
    let (t, app) = (&w.a.tenancy, w.db.app().await);
    let sql =
        "INSERT INTO command (command_id, idempotency_key, command_type, organization_id, node_id,
                   payload, \"authorization\", correlation_id, deadline)
               VALUES (gen_random_uuid(), $1, 'STOP_WORKER', $2, $3, '{}'::jsonb, '{}'::jsonb,
                   gen_random_uuid(), now() + interval '1 minute')";
    let e = expect_db_error(
        app.execute(sql, &[&"k-bad", &t.org, &w.node_b]).await,
        "23503",
        "command for a node of another organization",
    );
    assert_fk(&e, "command");
    app.execute(sql, &[&"k-ok", &t.org, &w.a.node])
        .await
        .expect("same-organization node is accepted");
}

/// `enrollment_token` has two node references; each is its own key.
#[tokio::test]
async fn d23_enrollment_token_reenroll_node_must_belong_to_the_organization() {
    let w = world("d23r").await;
    let (t, app) = (&w.a.tenancy, w.db.app().await);
    let sql = "INSERT INTO enrollment_token (id, organization_id, token_hash, node_kind, created_by, expires_at,
                   reenroll_node_id)
               VALUES (gen_random_uuid(), $1, $2, 'shared', $3, now() + interval '1 hour', $4)";
    let hash = |c: char| c.to_string().repeat(64);
    let e = expect_db_error(
        app.execute(sql, &[&t.org, &hash('a'), &t.user, &w.node_b])
            .await,
        "23503",
        "re-enrollment of a node of another organization",
    );
    assert_fk(&e, "enrollment_token");
    app.execute(sql, &[&t.org, &hash('b'), &t.user, &w.a.node])
        .await
        .expect("same-organization node is accepted");
}

#[tokio::test]
async fn d23_enrollment_token_used_by_node_must_belong_to_the_organization() {
    let w = world("d23u").await;
    let (t, app) = (&w.a.tenancy, w.db.app().await);
    let sql = "INSERT INTO enrollment_token (id, organization_id, token_hash, node_kind, created_by, expires_at,
                   used_at, used_by_node_id)
               VALUES (gen_random_uuid(), $1, $2, 'shared', $3, now() + interval '1 hour', now(), $4)";
    let hash = |c: char| c.to_string().repeat(64);
    let e = expect_db_error(
        app.execute(sql, &[&t.org, &hash('c'), &t.user, &w.node_b])
            .await,
        "23503",
        "token used by a node of another organization",
    );
    assert_fk(&e, "enrollment_token");
    app.execute(sql, &[&t.org, &hash('d'), &t.user, &w.a.node])
        .await
        .expect("same-organization node is accepted");
}

#[tokio::test]
async fn d23_workflow_task_agent_definition_must_belong_to_the_organization() {
    let w = world("d23t").await;
    let (t, app) = (&w.a.tenancy, w.db.app().await);
    let sql = "INSERT INTO workflow_task (id, run_id, organization_id, workspace_id, project_id, task_key, state,
                   agent_definition_id, idempotent, retry_policy)
               VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, 'pending', $6, true, '{}'::jsonb)";
    let e = expect_db_error(
        app.execute(
            sql,
            &[&w.a.run, &t.org, &t.ws, &t.project, &"t-bad", &w.agent_b],
        )
        .await,
        "23503",
        "task with an agent definition of another organization",
    );
    assert_fk(&e, "workflow_task");
    app.execute(
        sql,
        &[&w.a.run, &t.org, &t.ws, &t.project, &"t-ok", &w.a.agent],
    )
    .await
    .expect("same-organization agent definition is accepted");
}

#[tokio::test]
async fn d23_agent_execution_agent_definition_must_belong_to_the_organization() {
    let w = world("d23e").await;
    let app = w.db.app().await;
    let e = expect_db_error(
        app_insert_execution(&app, &w, w.agent_b, None, None, None).await,
        "23503",
        "execution with an agent definition of another organization",
    );
    assert_fk(&e, "agent_execution");
    app_insert_execution(&app, &w, w.a.agent, None, None, None)
        .await
        .expect("same-organization agent definition is accepted");
}

/// Project-scoped key: refused for another project of the same organization and for another organization.
#[tokio::test]
async fn d23_workflow_run_definition_must_belong_to_the_project() {
    let w = world("d23w").await;
    let (t, app) = (&w.a.tenancy, w.db.app().await);
    let sql = "INSERT INTO workflow_run (id, organization_id, workspace_id, project_id, workflow_definition_id,
                   state, submitted_by, idempotency_key)
               VALUES (gen_random_uuid(), $1, $2, $3, $4, 'created', $5, $6)";
    for (what, wf, key) in [
        ("another project of the same organization", w.wf_p2, "r-p2"),
        ("another organization", w.wf_b, "r-b"),
    ] {
        let e = expect_db_error(
            app.execute(sql, &[&t.org, &t.ws, &t.project, &wf, &t.user, &key])
                .await,
            "23503",
            &format!("run with a workflow definition of {what}"),
        );
        assert_fk(&e, "workflow_run");
    }
    app.execute(
        sql,
        &[&t.org, &t.ws, &t.project, &w.a.workflow, &t.user, &"r-ok"],
    )
    .await
    .expect("same-project definition is accepted");
}

/// D23 (project key of the snapshot, replacing the single-column key) and D24 (the execution's key).
#[tokio::test]
async fn d23_snapshot_project_must_belong_to_the_organization() {
    let w = world("d23s").await;
    let (t, app) = (&w.a.tenancy, w.db.app().await);
    let sql = "INSERT INTO execution_policy_snapshot (id, organization_id, project_id, schema_version, content,
                   content_sha256, isolation, credential_mode)
               VALUES (gen_random_uuid(), $1, $2, 1, '{}'::jsonb, 'sha', 'process', 'cli-login')";
    // The project of org A under org B, and the project of org B under org A.
    for (what, org, project) in [
        ("org B with a project of org A", w.b.org, t.project),
        ("org A with a project of org B", t.org, w.b.project),
    ] {
        let e = expect_db_error(
            app.execute(sql, &[&org, &project]).await,
            "23503",
            &format!("snapshot of {what}"),
        );
        assert_fk(&e, "execution_policy_snapshot");
    }
    app.execute(sql, &[&t.org, &w.project2])
        .await
        .expect("a project of the same organization is accepted");
}

#[tokio::test]
async fn d24_execution_snapshot_must_belong_to_the_execution_project() {
    let w = world("d24p").await;
    let app = w.db.app().await;
    for (what, snap) in [
        ("another project of the same organization", w.snap_p2),
        ("another organization", w.snap_b),
    ] {
        let e = expect_db_error(
            app_insert_execution(&app, &w, w.a.agent, None, Some(snap), Some("cli-login")).await,
            "23503",
            &format!("execution bound to a snapshot of {what}"),
        );
        assert_fk(&e, "agent_execution");
    }
    app_insert_execution(&app, &w, w.a.agent, None, Some(w.snap_a), Some("cli-login"))
        .await
        .expect("a snapshot of the execution's project is accepted");
}

// ---- D24: snapshot link and mode are set once, equal to the snapshot, and come together ----

#[tokio::test]
async fn d24_credential_mode_must_equal_the_snapshot_mode() {
    let w = world("d24m").await;
    let app = w.db.app().await;
    // snap_a is 'cli-login': the copy 'api-key' is refused on insert and on the first update.
    let e = expect_db_error(
        app_insert_execution(&app, &w, w.a.agent, None, Some(w.snap_a), Some("api-key")).await,
        "23503",
        "insert with a mode different from the snapshot's",
    );
    assert_fk(&e, "agent_execution");
    let e = expect_db_error(
        app.execute(
            "UPDATE agent_execution SET policy_snapshot_id = $1, credential_mode = 'api-key' WHERE id = $2",
            &[&w.snap_a, &w.a.execution],
        )
        .await,
        "23503",
        "update with a mode different from the snapshot's",
    );
    assert_fk(&e, "agent_execution");
    // Same statement with the equal mode is the first set and works.
    assert_eq!(
        app.execute(
            "UPDATE agent_execution SET policy_snapshot_id = $1, credential_mode = 'cli-login' WHERE id = $2",
            &[&w.snap_a, &w.a.execution],
        )
        .await
        .expect("the first set with the snapshot's mode"),
        1
    );
}

#[tokio::test]
async fn d24_snapshot_and_mode_are_both_null_or_both_set() {
    let w = world("d24c").await;
    let app = w.db.app().await;
    let none: Option<&str> = None;
    let no_id: Option<uuid::Uuid> = None;
    // A snapshot id with a NULL mode would skip the MATCH SIMPLE key: the CHECK refuses it.
    expect_db_error(
        app_insert_execution(&app, &w, w.a.agent, None, Some(w.snap_a), none).await,
        "23514",
        "insert with a snapshot id and no mode",
    );
    expect_db_error(
        app.execute(
            "UPDATE agent_execution SET policy_snapshot_id = $1 WHERE id = $2",
            &[&w.snap_a, &w.a.execution],
        )
        .await,
        "23514",
        "update with a snapshot id and no mode",
    );
    // The reverse: a mode with no snapshot id.
    expect_db_error(
        app_insert_execution(&app, &w, w.a.agent, None, no_id, Some("cli-login")).await,
        "23514",
        "insert with a mode and no snapshot id",
    );
    // Controls: both NULL and both set are accepted.
    app_insert_execution(&app, &w, w.a.agent, None, no_id, none)
        .await
        .expect("both NULL");
    app_insert_execution(&app, &w, w.a.agent, None, Some(w.snap_a), Some("cli-login"))
        .await
        .expect("both set");
}

#[tokio::test]
async fn d24_snapshot_link_and_mode_cannot_change_once_set() {
    let w = world("d24s").await;
    let (t, c, app) = (&w.a.tenancy, w.db.owner().await, w.db.app().await);
    let snap_api = seed_snapshot(&c, t.org, t.project, "api-key").await;
    let snap_other = seed_snapshot(&c, t.org, t.project, "cli-login").await;
    let exec = w.a.execution;
    let before = snapshot(&c, "agent_execution").await;

    // Control: an update that touches neither column passes the trigger, also while they are NULL.
    app.execute(
        "UPDATE agent_execution SET state = 'queued' WHERE id = $1",
        &[&exec],
    )
    .await
    .expect("state update");
    // First set (OLD is NULL) is allowed.
    app.execute(
        "UPDATE agent_execution SET policy_snapshot_id = $1, credential_mode = 'cli-login' WHERE id = $2",
        &[&w.snap_a, &exec],
    )
    .await
    .expect("first set");
    let after_set = snapshot(&c, "agent_execution").await;
    assert_ne!(before, after_set);
    // An update that leaves them alone still works after the set.
    app.execute(
        "UPDATE agent_execution SET state = 'assigned' WHERE id = $1",
        &[&exec],
    )
    .await
    .expect("state update after the set");
    let after_state = snapshot(&c, "agent_execution").await;

    // Every change is refused with the trigger error 23001, even a pair that satisfies the keys.
    let none: Option<uuid::Uuid> = None;
    let none_mode: Option<&str> = None;
    let attempts: [(&str, uuid::Uuid, Option<uuid::Uuid>, Option<&str>); 4] = [
        (
            "another snapshot, same mode",
            exec,
            Some(snap_other),
            Some("cli-login"),
        ),
        (
            "another snapshot and mode",
            exec,
            Some(snap_api),
            Some("api-key"),
        ),
        ("both columns to NULL", exec, none, none_mode),
        ("mode only", exec, Some(w.snap_a), Some("api-key")),
    ];
    for (what, id, snap, mode) in attempts {
        let e = expect_db_error(
            app.execute(
                "UPDATE agent_execution SET policy_snapshot_id = $1, credential_mode = $2 WHERE id = $3",
                &[&snap, &mode, &id],
            )
            .await,
            "23001",
            what,
        );
        assert!(e.message().contains("set once"), "{what}: {}", e.message());
    }
    // One column at a time is refused too (the trigger fires on either column).
    let e = expect_db_error(
        app.execute(
            "UPDATE agent_execution SET credential_mode = 'api-key' WHERE id = $1",
            &[&exec],
        )
        .await,
        "23001",
        "credential_mode alone",
    );
    assert!(e.message().contains("set once"), "{}", e.message());
    let e = expect_db_error(
        app.execute(
            "UPDATE agent_execution SET policy_snapshot_id = $1 WHERE id = $2",
            &[&snap_other, &exec],
        )
        .await,
        "23001",
        "policy_snapshot_id alone",
    );
    assert!(e.message().contains("set once"), "{}", e.message());
    assert_eq!(snapshot(&c, "agent_execution").await, after_state);
}

// ---- D19: the closing privilege check -------------------------------------------------------

/// Applies `grant` (as the owner of a fresh database) before 0001, expects 0001 to fail with the
/// closing-check message `needle`, and leaves none of the 28 tables, no tracking row and no
/// extension. Then runs `undo` and expects the same database to migrate cleanly: the grant was
/// the only cause.
async fn closing_check_refuses(grant: &str, undo: &str, needle: &str) {
    refuse_on(TestDb::create().await, false, grant, undo, needle).await;
}

/// `closing_check_refuses` on a given database. `as_super`: run `grant` and `undo` as the cluster
/// superuser (cluster-wide state the owner role cannot grant). `needle` is matched without regard
/// to case; `a|b` means either word (the message names the privilege; its wording is not pinned).
async fn refuse_on(db: TestDb, as_super: bool, grant: &str, undo: &str, needle: &str) {
    let c = db.owner().await;
    let setup = if as_super {
        db.superuser().await
    } else {
        db.owner().await
    };
    setup
        .batch_execute(&grant.replace("<db>", &db.name))
        .await
        .unwrap_or_else(|e| panic!("cannot set up `{grant}`: {e}"));

    let err = match migrate(&db.owner_url).await {
        Ok(report) => panic!(
            "`{grant}`: expected the closing check to refuse 0001, but it was applied: {report:?}"
        ),
        Err(e) => e,
    };
    match &err {
        MigrateError::Sql {
            version: 1,
            sqlstate: Some(s),
            message,
        } if s == "P0001"
            && needle
                .split('|')
                .any(|n| message.to_lowercase().contains(&n.to_lowercase())) => {}
        other => {
            panic!("`{grant}`: expected the closing check to refuse ({needle}), got {other:?}")
        }
    }
    let tables = public_tables(&c).await;
    assert!(
        tables.iter().all(|t| t == "schema_migration"),
        "a refused 0001 must leave none of its tables: {tables:?}"
    );
    assert!(
        text_rows(&c, "SELECT version::text FROM schema_migration")
            .await
            .is_empty(),
        "a refused 0001 must leave no tracking row"
    );
    assert!(
        text_rows(
            &c,
            "SELECT extname::text FROM pg_extension WHERE extname = 'citext'"
        )
        .await
        .is_empty(),
        "the extension is part of the rolled-back migration"
    );

    setup
        .batch_execute(&undo.replace("<db>", &db.name))
        .await
        .unwrap_or_else(|e| panic!("cannot undo `{grant}`: {e}"));
    let report = migrate(&db.owner_url)
        .await
        .expect("the same database migrates once the grant is gone");
    assert_eq!(report.applied, [1, 2, 3]);
    assert_eq!(public_tables(&c).await.len(), 29);
}

#[tokio::test]
async fn d19_closing_check_refuses_create_on_schema_public_granted_to_the_app_role() {
    closing_check_refuses(
        "GRANT CREATE ON SCHEMA public TO wb_app",
        "REVOKE CREATE ON SCHEMA public FROM wb_app",
        "schema public",
    )
    .await;
}

#[tokio::test]
async fn d19_closing_check_refuses_create_on_the_database_granted_to_the_app_role() {
    closing_check_refuses(
        "GRANT CREATE ON DATABASE <db> TO wb_app",
        "REVOKE CREATE ON DATABASE <db> FROM wb_app",
        "CREATE on database",
    )
    .await;
}

#[tokio::test]
async fn d19_closing_check_refuses_temp_on_the_database_granted_to_the_app_role() {
    // 0001 revokes TEMPORARY from PUBLIC, not from wb_app: a direct grant must survive to the check.
    closing_check_refuses(
        "GRANT TEMPORARY ON DATABASE <db> TO wb_app",
        "REVOKE TEMPORARY ON DATABASE <db> FROM wb_app",
        "TEMPORARY on database",
    )
    .await;
}

#[tokio::test]
async fn d19_closing_check_refuses_update_on_append_only_tables_given_by_default_privileges() {
    // Every table the owner creates from now on would give wb_app all privileges: the explicit GRANT
    // list of 0001 cannot be trusted alone.
    closing_check_refuses(
        "ALTER DEFAULT PRIVILEGES FOR ROLE wb_owner IN SCHEMA public GRANT ALL ON TABLES TO wb_app",
        // The runner made schema_migration (outside the migration transaction) while the default applied.
        "ALTER DEFAULT PRIVILEGES FOR ROLE wb_owner IN SCHEMA public REVOKE ALL ON TABLES FROM wb_app;
         REVOKE ALL ON TABLE schema_migration FROM wb_app",
        "append-only",
    )
    .await;
}

#[tokio::test]
async fn d19_closing_check_refuses_create_on_a_schema_named_like_the_app_role() {
    // "$user" comes first in the search_path: wb_app could shadow unqualified tables there.
    closing_check_refuses(
        "CREATE SCHEMA wb_app; GRANT CREATE ON SCHEMA wb_app TO wb_app",
        "DROP SCHEMA wb_app",
        "schema wb_app",
    )
    .await;
}

#[tokio::test]
async fn d19_closing_check_refuses_create_on_any_schema_through_public() {
    closing_check_refuses(
        "CREATE SCHEMA extra; GRANT CREATE ON SCHEMA extra TO PUBLIC",
        "DROP SCHEMA extra",
        "schema extra",
    )
    .await;
}

#[tokio::test]
async fn d19_closing_check_refuses_a_column_update_grant_on_the_tracking_table() {
    // has_table_privilege does not see a column-level grant.
    closing_check_refuses(
        "CREATE TABLE IF NOT EXISTS schema_migration (version integer PRIMARY KEY, name text NOT NULL, checksum text NOT NULL, applied_at timestamptz NOT NULL DEFAULT now()); GRANT UPDATE (name) ON schema_migration TO wb_app",
        "REVOKE UPDATE (name) ON schema_migration FROM wb_app",
        "UPDATE (table or column level)",
    )
    .await;
}

#[tokio::test]
async fn d19_closing_check_refuses_insert_on_the_tracking_table_at_table_or_column_level() {
    closing_check_refuses(
        "CREATE TABLE IF NOT EXISTS schema_migration (version integer PRIMARY KEY, name text NOT NULL, checksum text NOT NULL, applied_at timestamptz NOT NULL DEFAULT now()); GRANT INSERT ON schema_migration TO wb_app",
        "REVOKE INSERT ON schema_migration FROM wb_app",
        "INSERT (table or column level) on schema_migration",
    )
    .await;
    closing_check_refuses(
        "CREATE TABLE IF NOT EXISTS schema_migration (version integer PRIMARY KEY, name text NOT NULL, checksum text NOT NULL, applied_at timestamptz NOT NULL DEFAULT now()); GRANT INSERT (name) ON schema_migration TO wb_app",
        "REVOKE INSERT (name) ON schema_migration FROM wb_app",
        "INSERT (table or column level) on schema_migration",
    )
    .await;
}

#[tokio::test]
async fn d19_closing_check_refuses_any_default_acl_entry_for_the_app_role() {
    // SELECT only: the table checks pass, so the default-ACL check is the one that refuses.
    closing_check_refuses(
        "ALTER DEFAULT PRIVILEGES FOR ROLE wb_owner IN SCHEMA public GRANT SELECT ON TABLES TO wb_app",
        "ALTER DEFAULT PRIVILEGES FOR ROLE wb_owner IN SCHEMA public REVOKE ALL ON TABLES FROM wb_app;
         REVOKE ALL ON TABLE schema_migration FROM wb_app",
        "default ACL",
    )
    .await;
}

#[tokio::test]
async fn d24_app_role_cannot_delete_an_execution() {
    // DELETE plus INSERT of the same id would bind the execution to another snapshot, past the
    // set-once trigger (it fires on UPDATE only).
    let w = world("d24del").await;
    let app = w.db.app().await;
    expect_db_error(
        app.execute(
            "DELETE FROM agent_execution WHERE id = $1",
            &[&w.a.execution],
        )
        .await,
        "42501",
        "DELETE agent_execution",
    );
    let left: i64 =
        w.db.owner()
            .await
            .query_one("SELECT count(*) FROM agent_execution", &[])
            .await
            .unwrap()
            .get(0);
    assert_eq!(left, 1);
}

#[tokio::test]
async fn d23_command_run_and_execution_must_belong_to_the_organization() {
    let w = world("d23x").await;
    let (t, app) = (&w.a.tenancy, w.db.app().await);
    // Organization B's node with organization A's run (and execution): both keys refuse.
    let by_run = "INSERT INTO command (command_id, idempotency_key, command_type, organization_id, node_id,
                      workflow_run_id, payload, \"authorization\", correlation_id, deadline)
                  VALUES (gen_random_uuid(), $1, 'STOP_WORKER', $2, $3, $4, '{}'::jsonb, '{}'::jsonb,
                      gen_random_uuid(), now() + interval '1 minute')";
    let by_execution = "INSERT INTO command (command_id, idempotency_key, command_type, organization_id, node_id,
                            agent_execution_id, fence, payload, \"authorization\", correlation_id, deadline)
                        VALUES (gen_random_uuid(), $1, 'DISPATCH_TASK', $2, $3, $4, 1, '{}'::jsonb,
                            '{}'::jsonb, gen_random_uuid(), now() + interval '1 minute')";
    let e = expect_db_error(
        app.execute(by_run, &[&"k-run", &w.b.org, &w.node_b, &w.a.run])
            .await,
        "23503",
        "command of organization B for a run of organization A",
    );
    assert_fk(&e, "command");
    let e = expect_db_error(
        app.execute(
            by_execution,
            &[&"k-exec", &w.b.org, &w.node_b, &w.a.execution],
        )
        .await,
        "23503",
        "DISPATCH_TASK of organization B for an execution of organization A",
    );
    assert_fk(&e, "command");
    // Same organization works, and NULL run and execution stay allowed (MATCH SIMPLE).
    app.execute(by_run, &[&"k-run-ok", &t.org, &w.a.node, &w.a.run])
        .await
        .expect("same-organization run is accepted");
    app.execute(
        by_execution,
        &[&"k-exec-ok", &t.org, &w.a.node, &w.a.execution],
    )
    .await
    .expect("same-organization execution is accepted");
}

// ---- D39: a held migration lock ends with 55P03 instead of waiting forever -----------------

#[tokio::test]
async fn d39_migrate_gives_up_with_55p03_when_the_app_role_holds_the_lock() {
    let db = TestDb::create().await;
    // The app role can take the same advisory key: this is the attack of the finding.
    let holder = db.app().await;
    holder
        .execute("SELECT pg_advisory_lock($1)", &[&LOCK_KEY])
        .await
        .expect("any role can take the key");

    let url = with_lock_timeout_ms(&db.owner_url, 1000);
    let started = Instant::now();
    let err = migrate(&url).await.unwrap_err();
    let waited = started.elapsed();
    match &err {
        MigrateError::Sql {
            version: 0,
            sqlstate: Some(s),
            message,
        } if s == "55P03" && message == "migration lock held by another session" => {}
        other => panic!("expected Sql {{ version: 0, 55P03 }}, got {other:?}"),
    }
    // It waited for the configured timeout (the URL setting wins over the default) and not much longer.
    assert!(
        waited >= Duration::from_millis(900),
        "gave up after {waited:?}: lock_timeout of the URL was not the wait"
    );
    assert!(waited < Duration::from_secs(30), "waited {waited:?}");

    // Step 0 failed before any other step: nothing was created.
    let c = db.owner().await;
    assert!(public_tables(&c).await.is_empty());

    // Control: the failed run leaked nothing; once the holder is gone the same call succeeds.
    drop(holder);
    let report = migrate(&url).await.expect("migrate after the lock is free");
    assert_eq!(report.applied, [1, 2, 3]);
}

// =============================================================================================
// Q-08b: independent tests for the four findings of the security re-review of migration 0001.
// Expectations come from the findings, not from the SQL file.
// =============================================================================================

/// `expect_db_error` for a refusal that may come from the privilege (42501) or from a trigger (23001).
fn expect_refused(result: Result<u64, tokio_postgres::Error>, what: &str) -> String {
    match result {
        Ok(n) => panic!("{what}: expected SQLSTATE 42501 or 23001, but it succeeded ({n} rows)"),
        Err(e) => match e.as_db_error() {
            Some(db) if matches!(db.code().code(), "42501" | "23001") => db.message().to_string(),
            Some(db) => panic!(
                "{what}: expected SQLSTATE 42501 or 23001, got {} ({})",
                db.code().code(),
                db.message()
            ),
            None => panic!("{what}: non-database error: {e}"),
        },
    }
}

/// Finding 0: DELETE plus INSERT of the same id (or MERGE ... DELETE) rebinds an execution to another
/// snapshot, past the set-once trigger that fires on UPDATE only.
#[tokio::test]
async fn q08b_0_app_role_cannot_delete_an_execution_by_delete_or_merge() {
    let w = world("q0").await;
    let t = &w.a.tenancy;
    let (owner, app) = (w.db.owner().await, w.db.app().await);
    let exec = w.a.execution;
    // The execution is bound to snap_a; snap_other (project p1, same mode) is the rebind target.
    let snap_other = seed_snapshot(&owner, t.org, t.project, "cli-login").await;
    owner
        .execute(
            "UPDATE agent_execution SET policy_snapshot_id = $1, credential_mode = 'cli-login' WHERE id = $2",
            &[&w.snap_a, &exec],
        )
        .await
        .unwrap();
    let before = snapshot(&owner, "agent_execution").await;

    // Controls: the app role can still UPDATE and INSERT executions, and DELETE on a table that
    // keeps DELETE, so the refusals below are about DELETE on agent_execution alone.
    app.execute(
        "UPDATE agent_execution SET state = 'queued' WHERE id = $1",
        &[&exec],
    )
    .await
    .expect("UPDATE stays allowed");
    app_insert_execution(&app, &w, w.a.agent, None, None, None)
        .await
        .expect("INSERT stays allowed");
    app.execute("DELETE FROM workflow_timer", &[])
        .await
        .expect("DELETE on a table that keeps it");
    let before = {
        let after_controls = snapshot(&owner, "agent_execution").await;
        assert_ne!(before, after_controls, "controls changed rows");
        after_controls
    };

    expect_refused(
        app.execute("DELETE FROM agent_execution WHERE id = $1", &[&exec])
            .await,
        "DELETE agent_execution",
    );
    expect_refused(
        app.execute(
            "MERGE INTO agent_execution AS t USING (SELECT $1::uuid AS id) AS s ON t.id = s.id
             WHEN MATCHED THEN DELETE",
            &[&exec],
        )
        .await,
        "MERGE ... WHEN MATCHED THEN DELETE on agent_execution",
    );
    // The whole attack as one transaction: its first step is refused, so no second step runs.
    app.batch_execute("BEGIN").await.unwrap();
    expect_refused(
        app.execute("DELETE FROM agent_execution WHERE id = $1", &[&exec])
            .await,
        "DELETE inside a transaction",
    );
    app.batch_execute("ROLLBACK").await.unwrap();

    assert_eq!(snapshot(&owner, "agent_execution").await, before);
    let bound: uuid::Uuid = owner
        .query_one(
            "SELECT policy_snapshot_id FROM agent_execution WHERE id = $1",
            &[&exec],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(bound, w.snap_a);
    assert_ne!(bound, snap_other);
}

/// Findings 1: command.agent_execution_id and command.workflow_run_id are tied to command.organization_id.
async fn command_org_world(tag: &str) -> (TestDb, ExecutionChain, ExecutionChain) {
    let db = migrated().await;
    let c = db.owner().await;
    let a = seed_execution_chain(&c, &format!("{tag}a")).await;
    let b = seed_execution_chain(&c, &format!("{tag}b")).await;
    drop(c);
    (db, a, b)
}

#[allow(clippy::too_many_arguments)]
async fn app_insert_command(
    app: &tokio_postgres::Client,
    key: &str,
    kind: &str,
    org: uuid::Uuid,
    node: uuid::Uuid,
    run: Option<uuid::Uuid>,
    exec: Option<uuid::Uuid>,
    fence: Option<i64>,
) -> Result<u64, tokio_postgres::Error> {
    app.execute(
        "INSERT INTO command (command_id, idempotency_key, command_type, organization_id, node_id,
             workflow_run_id, agent_execution_id, fence, payload, \"authorization\", correlation_id, deadline)
         VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6, $7, '{}'::jsonb, '{}'::jsonb,
             gen_random_uuid(), now() + interval '1 minute')",
        &[&key, &kind, &org, &node, &run, &exec, &fence],
    )
    .await
}

#[tokio::test]
async fn q08b_1_command_execution_must_belong_to_the_command_organization() {
    let (db, a, b) = command_org_world("q1e").await;
    let app = db.app().await;
    let (org, node) = (a.tenancy.org, a.node);
    // The organization-A node paired with an execution of organization B.
    let e = expect_db_error(
        app_insert_command(
            &app,
            "k-bad",
            "DISPATCH_TASK",
            org,
            node,
            None,
            Some(b.execution),
            Some(1),
        )
        .await,
        "23503",
        "DISPATCH_TASK of organization A for an execution of organization B",
    );
    assert_eq!(e.table(), Some("command"), "{e:?}");
    assert!(
        e.constraint()
            .is_some_and(|n| n.contains("agent_execution") && n.ends_with("fkey")),
        "the refusing key is the execution key: {:?}",
        e.constraint()
    );
    // Not only DISPATCH_TASK: any command type that names the execution.
    expect_db_error(
        app_insert_command(
            &app,
            "k-bad2",
            "CANCEL_EXECUTION",
            org,
            node,
            None,
            Some(b.execution),
            None,
        )
        .await,
        "23503",
        "CANCEL_EXECUTION for an execution of another organization",
    );
    // The same statements with the organization's own execution are accepted (controls), and so is
    // a command with no execution at all (MATCH SIMPLE keeps NULL allowed).
    app_insert_command(
        &app,
        "k-ok",
        "DISPATCH_TASK",
        org,
        node,
        None,
        Some(a.execution),
        Some(1),
    )
    .await
    .expect("same-organization execution is accepted");
    app_insert_command(
        &app,
        "k-ok2",
        "CANCEL_EXECUTION",
        org,
        node,
        None,
        Some(a.execution),
        None,
    )
    .await
    .expect("same-organization execution is accepted");
    app_insert_command(&app, "k-null", "STOP_WORKER", org, node, None, None, None)
        .await
        .expect("a command with no run and no execution is accepted");
}

#[tokio::test]
async fn q08b_1_command_run_must_belong_to_the_command_organization() {
    let (db, a, b) = command_org_world("q1r").await;
    let app = db.app().await;
    let (org, node) = (a.tenancy.org, a.node);
    let e = expect_db_error(
        app_insert_command(
            &app,
            "k-bad",
            "RESOLVE_APPROVAL",
            org,
            node,
            Some(b.run),
            None,
            None,
        )
        .await,
        "23503",
        "command of organization A for a run of organization B",
    );
    assert_eq!(e.table(), Some("command"), "{e:?}");
    assert!(
        e.constraint()
            .is_some_and(|n| n.contains("workflow_run") && n.ends_with("fkey")),
        "the refusing key is the run key: {:?}",
        e.constraint()
    );
    // Run of B with execution of A: the run key refuses on its own.
    expect_db_error(
        app_insert_command(
            &app,
            "k-bad2",
            "DISPATCH_TASK",
            org,
            node,
            Some(b.run),
            Some(a.execution),
            Some(1),
        )
        .await,
        "23503",
        "own execution but another organization's run",
    );
    app_insert_command(
        &app,
        "k-ok",
        "RESOLVE_APPROVAL",
        org,
        node,
        Some(a.run),
        None,
        None,
    )
    .await
    .expect("same-organization run is accepted");
    app_insert_command(
        &app,
        "k-ok2",
        "DISPATCH_TASK",
        org,
        node,
        Some(a.run),
        Some(a.execution),
        Some(2),
    )
    .await
    .expect("same-organization run and execution are accepted");
}

/// Finding 2: the closing check looks at every schema, not only public.
#[tokio::test]
async fn q08b_2_closing_check_refuses_create_on_a_schema_named_like_the_app_role() {
    closing_check_refuses(
        "CREATE SCHEMA wb_app; GRANT CREATE ON SCHEMA wb_app TO wb_app",
        "DROP SCHEMA wb_app",
        "create|schema",
    )
    .await;
}

/// Finding 3a: INSERT on schema_migration, and a column-level UPDATE grant. The runner creates
/// schema_migration before 0001 runs, so a grant made after the first (empty) run survives to 0001.
#[tokio::test]
async fn q08b_3a_closing_check_refuses_insert_on_the_tracking_table() {
    let db = TestDb::create().await;
    migrate_with(&db.owner_url, &[])
        .await
        .expect("create schema_migration only");
    refuse_on(
        db,
        false,
        "GRANT INSERT ON schema_migration TO wb_app",
        "REVOKE INSERT ON schema_migration FROM wb_app",
        "insert",
    )
    .await;
}

#[tokio::test]
async fn q08b_3a_closing_check_refuses_a_column_level_update_grant() {
    let db = TestDb::create().await;
    migrate_with(&db.owner_url, &[])
        .await
        .expect("create schema_migration only");
    // The table-level privilege is false here: only a column-aware check can see it.
    let c = db.owner().await;
    c.batch_execute("GRANT UPDATE (checksum) ON schema_migration TO wb_app")
        .await
        .unwrap();
    let table_level: bool = c
        .query_one(
            "SELECT has_table_privilege('wb_app', 'public.schema_migration', 'UPDATE')",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert!(!table_level, "the grant is column-level only");
    drop(c);
    refuse_on(
        db,
        false,
        "GRANT UPDATE (name) ON schema_migration TO wb_app",
        "REVOKE UPDATE (name, checksum) ON schema_migration FROM wb_app",
        "update",
    )
    .await;
}

/// Finding 3b: any default ACL that names wb_app. SELECT on sequences: 0001 has no sequence and no
/// table grant is touched, so no other check of the closing block can be the one that refuses.
#[tokio::test]
async fn q08b_3b_closing_check_refuses_a_default_acl_for_the_app_role() {
    closing_check_refuses(
        "ALTER DEFAULT PRIVILEGES FOR ROLE wb_owner GRANT SELECT ON SEQUENCES TO wb_app",
        "ALTER DEFAULT PRIVILEGES FOR ROLE wb_owner REVOKE SELECT ON SEQUENCES FROM wb_app",
        "default",
    )
    .await;
}

/// Finding 3c: a parameter ACL (GRANT SET ON PARAMETER session_replication_role) lets wb_app turn
/// off every trigger, so the immutability rules are void. The grant is cluster-wide and needs the
/// cluster superuser (the owner role is refused, see the first assertion); the test holds the
/// cluster gate exclusive so no other test migrates meanwhile, and revokes in `Drop`.
#[tokio::test]
async fn q08b_3c_closing_check_refuses_a_parameter_acl_for_the_app_role() {
    let mut db = TestDb::create_exclusive().await;
    db.super_cleanup("REVOKE SET ON PARAMETER session_replication_role FROM wb_app");
    let owner = db.owner().await;
    expect_db_error(
        owner
            .batch_execute("GRANT SET ON PARAMETER session_replication_role TO wb_app")
            .await,
        "42501",
        "the owner role cannot grant a parameter privilege",
    );
    drop(owner);
    refuse_on(
        db,
        true,
        "GRANT SET ON PARAMETER session_replication_role TO wb_app",
        "REVOKE SET ON PARAMETER session_replication_role FROM wb_app",
        "parameter|session_replication_role",
    )
    .await;
}

// =============================================================================================
// WB-009 C-01: migration 0002, the break-glass exception (docs/specs/WB-009-tasks.md 2.7,
// criteria 9C-07, 9C-08 and the `migrate` half of 9B-06). "Refused" is SQLSTATE 23001.
// =============================================================================================

const TOMBSTONE: &str = r#"{"redacted_by_break_glass": true, "at": "2026-12-24T10:20:30.123456Z", "reason": "secret_leaked"}"#;

/// The two columns that break-glass may change, with a `WHERE` that names one ordinary row each.
const REDACTABLE: [(&str, &str, &str); 2] = [
    ("platform_event", "payload", "seq = 1"),
    ("audit_record", "details", "chain_seq = 1"),
];

/// Rows of both tables as the owner: an ordinary one (`seq` and `chain_seq` 1), a second one (event
/// 2), a fenced event (4), a quarantine placeholder (5), a `data.break_glass` record (2), and one
/// policy snapshot.
async fn seed_redactable(c: &tokio_postgres::Client, tag: &str) {
    let t = seed_tenancy(c, tag).await;
    let stream = seed_stream(c, t.org).await;
    for seq in 1..=3 {
        insert_event(c, stream, seq, t.org).await.unwrap();
    }
    // Events are immutable, so the dispositions are inserted, not updated.
    for (seq, disposition) in [(4_i64, "fenced"), (5, "quarantined")] {
        c.execute(
            "INSERT INTO platform_event (stream_id, seq, event_id, event_type, schema_version,
                 organization_id, source_type, source_id, correlation_id, occurred_at, payload,
                 disposition)
             VALUES ($1, $2, gen_random_uuid(), 'EXECUTION_STARTED', 1, $3, 'daemon', 'n',
                     gen_random_uuid(), now(), '{\"secret\":1}', $4)",
            &[&stream, &seq, &t.org, &disposition],
        )
        .await
        .unwrap();
    }
    insert_audit(c, 1).await.unwrap();
    c.batch_execute(
        "INSERT INTO audit_record (id, chain_seq, actor_type, action, target_type, outcome,
             prev_hash, hash)
         VALUES (gen_random_uuid(), 2, 'system', 'data.break_glass', 'audit_record', 'success',
             decode(repeat('00', 32), 'hex'), decode(repeat('11', 32), 'hex'))",
    )
    .await
    .unwrap();
    insert_snapshot(c, t.org, t.project).await.unwrap();
}

/// A migrated database with those rows, and the owner session.
async fn redactable(tag: &str) -> (TestDb, Session) {
    let db = migrated().await;
    let c = db.owner().await;
    seed_redactable(&c, tag).await;
    (db, c)
}

async fn all_rows(c: &tokio_postgres::Client) -> Vec<Vec<String>> {
    let mut v = Vec::new();
    for table in APPEND_ONLY {
        v.push(snapshot(c, table).await);
    }
    v
}

async fn glass(c: &tokio_postgres::Client, value: &str) {
    c.execute("SELECT set_config('wb.break_glass', $1, false)", &[&value])
        .await
        .unwrap();
}

/// Every statement is refused with 23001 and no row of the three tables changes.
async fn all_refused(c: &tokio_postgres::Client, cases: &[(String, String)]) {
    let before = all_rows(c).await;
    assert!(!cases.is_empty());
    for (what, sql) in cases {
        let err = expect_db_error(c.batch_execute(sql).await, "23001", what);
        assert!(
            err.message().contains("append-only"),
            "{what}: {}",
            err.message()
        );
    }
    assert_eq!(all_rows(c).await, before, "the rows are unchanged");
}

fn set(table: &str, column: &str, row: &str, value: &str) -> String {
    format!("UPDATE {table} SET {column} = {value} WHERE {row}")
}

fn tombstone() -> String {
    format!("'{TOMBSTONE}'::jsonb")
}

/// The positive control of every refusal below: with the variable on, the owner replaces the column
/// of an ordinary row and of a fenced one by a tombstone, once, and nothing else moves.
#[tokio::test]
async fn m2_the_owner_with_the_variable_on_redacts_a_row_once() {
    let (_db, c) = redactable("m2a").await;
    glass(&c, "on").await;
    for (table, column, row) in [
        REDACTABLE[0],
        ("platform_event", "payload", "seq = 4"),
        REDACTABLE[1],
    ] {
        let others = format!("SELECT (to_jsonb(t) - '{column}')::text FROM {table} t WHERE {row}");
        let before = text_rows(&c, &others).await;
        let n = c
            .execute(&set(table, column, row, &tombstone()), &[])
            .await
            .unwrap_or_else(|e| panic!("{table} {row}: {e}"));
        assert_eq!(n, 1, "{table} {row}");
        assert_eq!(text_rows(&c, &others).await, before, "{table} {row}");
        let is: bool = c
            .query_one(
                &format!("SELECT {column} = {} FROM {table} WHERE {row}", tombstone()),
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert!(is, "{table} {row}");
        // The other reason of the closed list, on a row that is a tombstone already: a second
        // redaction. The same tombstone again, too.
        let second = tombstone().replace("secret_leaked", "secret_suspected");
        all_refused(
            &c,
            &[
                (
                    format!("second redaction of {table}"),
                    set(table, column, row, &second),
                ),
                (
                    format!("same tombstone on {table}"),
                    set(table, column, row, &tombstone()),
                ),
            ],
        )
        .await;
    }
    // The other reason is accepted on a row that was never redacted.
    let other = tombstone().replace("secret_leaked", "secret_suspected");
    let n = c
        .execute(&set("platform_event", "payload", "seq = 2", &other), &[])
        .await
        .unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn m2_without_the_variable_exactly_on_nothing_is_redacted() {
    let (db, c) = redactable("m2b").await;
    let cases = |what: &str| -> Vec<(String, String)> {
        REDACTABLE
            .iter()
            .map(|(table, column, row)| {
                (
                    format!("{what}: {table}"),
                    set(table, column, row, &tombstone()),
                )
            })
            .collect()
    };
    // A session that never set it.
    let fresh = db.owner().await;
    all_refused(&fresh, &cases("unset")).await;
    for value in ["", "true", "off", "ON"] {
        glass(&c, value).await;
        all_refused(&c, &cases(value)).await;
    }
}

#[tokio::test]
async fn m2_no_other_column_changes_together_with_a_valid_tombstone() {
    let (_db, c) = redactable("m2c").await;
    glass(&c, "on").await;
    for (table, column, row) in REDACTABLE {
        let columns = c
            .query(
                "SELECT column_name::text, data_type::text FROM information_schema.columns
                 WHERE table_schema = 'public' AND table_name = $1 AND column_name <> $2
                 ORDER BY ordinal_position",
                &[&table, &column],
            )
            .await
            .unwrap();
        assert!(columns.len() >= 14, "{table}: {}", columns.len());
        let cases: Vec<_> = columns
            .iter()
            .map(|r| {
                let (name, kind): (String, String) = (r.get(0), r.get(1));
                // A new value of the right type. The trigger runs before the constraints.
                let changed = match kind.as_str() {
                    "uuid" => "gen_random_uuid()".to_owned(),
                    "text" => format!("coalesce({name}, '') || 'x'"),
                    "bigint" | "integer" => format!("coalesce({name}, 0) + 1"),
                    "timestamp with time zone" => {
                        format!("coalesce({name}, now()) + interval '1 microsecond'")
                    }
                    "bytea" => format!("coalesce({name}, ''::bytea) || '\\x01'::bytea"),
                    "inet" => "'192.0.2.9'::inet".to_owned(),
                    other => panic!("{table}.{name}: no new value for type {other}"),
                };
                (
                    format!("{table}.{name}"),
                    format!(
                        "UPDATE {table} SET {column} = {}, {name} = {changed} WHERE {row}",
                        tombstone()
                    ),
                )
            })
            .collect();
        all_refused(&c, &cases).await;
    }
}

#[tokio::test]
async fn m2_only_an_exact_tombstone_is_accepted_as_the_new_value() {
    let (_db, c) = redactable("m2d").await;
    glass(&c, "on").await;
    let at = "2026-12-24T10:20:30.123456Z";
    let shaped = |flag: &str, at: &str, reason: &str| {
        format!(r#"{{"redacted_by_break_glass": {flag}, "at": {at}, "reason": {reason}}}"#)
    };
    let quoted = format!("\"{at}\"");
    let leaked = "\"secret_leaked\"";
    let mut values = vec![
        ("JSON null", "null".to_owned()),
        ("an array", "[]".to_owned()),
        ("a tombstone in an array", format!("[{TOMBSTONE}]")),
        ("a number", "1".to_owned()),
        ("a string", "\"redacted\"".to_owned()),
        ("a boolean", "true".to_owned()),
        ("an empty object", "{}".to_owned()),
        ("other content", r#"{"x": 1}"#.to_owned()),
        (
            "an extra key",
            TOMBSTONE.replace('}', r#", "sha256": "ab"}"#),
        ),
        (
            "no flag",
            format!(r#"{{"at": "{at}", "reason": "secret_leaked"}}"#),
        ),
        (
            "no time",
            r#"{"redacted_by_break_glass": true, "reason": "secret_leaked"}"#.to_owned(),
        ),
        (
            "no reason",
            format!(r#"{{"redacted_by_break_glass": true, "at": "{at}"}}"#),
        ),
        ("flag false", shaped("false", &quoted, leaked)),
        ("flag as text", shaped("\"true\"", &quoted, leaked)),
        ("time as number", shaped("true", "1", leaked)),
        ("time as null", shaped("true", "null", leaked)),
        (
            "another reason",
            shaped("true", &quoted, "\"personal_data\""),
        ),
        (
            "reason as list",
            shaped("true", &quoted, "[\"secret_leaked\"]"),
        ),
        ("reason as null", shaped("true", &quoted, "null")),
    ];
    for (what, time) in [
        ("no microseconds", "2026-12-24T10:20:30Z"),
        ("milliseconds", "2026-12-24T10:20:30.123Z"),
        ("seven digits", "2026-12-24T10:20:30.1234567Z"),
        ("an offset", "2026-12-24T10:20:30.123456+00:00"),
        ("a space", "2026-12-24 10:20:30.123456Z"),
        ("a line break after", "2026-12-24T10:20:30.123456Z\\n"),
        ("a line break before", "\\n2026-12-24T10:20:30.123456Z"),
        ("text after", "2026-12-24T10:20:30.123456Zx"),
        ("any sign for the dot", "2026-12-24T10:20:30x123456Z"),
        ("digits outside ASCII", "\u{662}026-12-24T10:20:30.123456Z"),
    ] {
        values.push((what, shaped("true", &format!("\"{time}\""), leaked)));
    }
    for (table, column, row) in REDACTABLE {
        let mut cases: Vec<_> = values
            .iter()
            .map(|(what, json)| {
                (
                    format!("{table}: {what}"),
                    set(table, column, row, &format!("'{json}'::jsonb")),
                )
            })
            .collect();
        cases.push((
            format!("{table}: SQL NULL"),
            set(table, column, row, "NULL"),
        ));
        all_refused(&c, &cases).await;
    }
}

#[tokio::test]
async fn m2_placeholders_break_glass_records_and_every_other_change_stay_refused() {
    let (_db, c) = redactable("m2e").await;
    glass(&c, "on").await;
    let t = tombstone();
    // An INSERT that hits a row turns into an UPDATE of it.
    let upsert = |table: &str, value: &str| {
        let (column, key, row) = match table {
            "platform_event" => ("payload", "stream_id, seq", "seq = 1"),
            _ => ("details", "chain_seq", "chain_seq = 1"),
        };
        format!(
            "INSERT INTO {table} SELECT * FROM {table} WHERE {row}
             ON CONFLICT ({key}) DO UPDATE SET {column} = {value}"
        )
    };
    let mut cases = vec![
        (
            "a quarantine placeholder".to_owned(),
            set(
                "platform_event",
                "payload",
                "disposition = 'quarantined'",
                &t,
            ),
        ),
        (
            "a data.break_glass record".to_owned(),
            set("audit_record", "details", "action = 'data.break_glass'", &t),
        ),
        (
            "every row at once".to_owned(),
            format!("UPDATE platform_event SET payload = {t}"),
        ),
        (
            "an upsert that changes content".to_owned(),
            upsert("platform_event", "'{\"x\":1}'"),
        ),
        (
            "an upsert that changes audit content".to_owned(),
            upsert("audit_record", "'{\"x\":1}'"),
        ),
        (
            "UPDATE of a policy snapshot".to_owned(),
            set("execution_policy_snapshot", "content", "true", &t),
        ),
        (
            "UPDATE of a snapshot digest".to_owned(),
            "UPDATE execution_policy_snapshot SET content_sha256 = 'changed'".to_owned(),
        ),
    ];
    for sql in [
        "DELETE FROM platform_event",
        "DELETE FROM audit_record",
        "DELETE FROM execution_policy_snapshot",
        "TRUNCATE platform_event CASCADE",
        "TRUNCATE audit_record",
        "TRUNCATE execution_policy_snapshot CASCADE",
        "TRUNCATE event_stream CASCADE",
    ] {
        cases.push((sql.to_owned(), sql.to_owned()));
    }
    all_refused(&c, &cases).await;
    // An upsert that is an exact redaction is that same UPDATE and passes.
    for (table, _, _) in REDACTABLE {
        assert_eq!(
            c.execute(&upsert(table, &t), &[]).await.unwrap(),
            1,
            "{table}"
        );
    }
}

/// Under an ICU locale `\d` also matches digits of other scripts. The test database has the C locale
/// and cannot show that, so the text of the migration is what is checked.
#[test]
fn m2_the_migration_uses_no_digit_class_shorthand() {
    assert!(!embedded()[1].sql.contains(r"\d"));
}

/// 9C-07, with the grants as they are and with UPDATE granted by mistake: the trigger itself refuses.
#[tokio::test]
async fn m2_the_app_role_cannot_redact_even_with_the_variable_and_a_grant() {
    let (db, owner) = redactable("m2f").await;
    let app = db.app().await;
    glass(&app, "on").await;
    let cases: Vec<_> = REDACTABLE
        .iter()
        .map(|(table, column, row)| (table.to_string(), set(table, column, row, &tombstone())))
        .collect();
    let before = all_rows(&owner).await;
    for (what, sql) in &cases {
        expect_db_error(app.batch_execute(sql).await, "42501", what);
    }
    assert_eq!(all_rows(&owner).await, before);

    owner
        .batch_execute("GRANT UPDATE ON platform_event, audit_record TO wb_app")
        .await
        .unwrap();
    all_refused(&app, &cases).await;
    // Postgres looks in `pg_temp` before `pg_catalog` for a table unless the path names it: a
    // temporary `pg_class` that makes the app role the owner must not pass the owner test.
    owner
        .batch_execute(&format!(
            "GRANT TEMPORARY ON DATABASE {} TO wb_app",
            db.name
        ))
        .await
        .unwrap();
    app.batch_execute(
        "CREATE TEMPORARY TABLE pg_class (oid oid, relowner oid);
         INSERT INTO pg_class SELECT t::regclass, current_user::regrole
           FROM unnest(ARRAY['public.platform_event', 'public.audit_record']) AS t",
    )
    .await
    .unwrap();
    all_refused(&app, &cases).await;
    expect_db_error(
        app.batch_execute("SET ROLE wb_owner").await,
        "42501",
        "wb_app takes the owner role",
    );
    assert_eq!(all_rows(&owner).await, before);
    // Control: the grant works, so the refusals above are of the trigger.
    owner
        .batch_execute("SELECT set_config('wb.break_glass', 'on', false)")
        .await
        .unwrap();
    for (_, sql) in &cases {
        assert_eq!(owner.execute(sql, &[]).await.unwrap(), 1);
    }
}

/// The cluster superuser in the database of `db` (`TestDb::superuser` connects to `postgres`).
fn super_url_in(db: &TestDb) -> String {
    let base = std::env::var("WB_TEST_SUPER_DATABASE_URL")
        .expect("WB_TEST_SUPER_DATABASE_URL: see `scripts/pg-test-cluster.sh env`");
    let (head, _) = base.rsplit_once('/').expect("a database in the URL");
    let url = format!("{head}/{}", db.name);
    check_local_url("WB_TEST_SUPER_DATABASE_URL", &url).unwrap_or_else(|why| panic!("{why}"));
    url
}

/// The trigger asks for `current_user`: a stronger session that becomes the app role is refused.
#[tokio::test(flavor = "multi_thread")]
async fn m2_a_session_that_takes_the_app_role_cannot_redact() {
    let (db, owner) = redactable("m2h").await;
    owner
        .batch_execute("GRANT UPDATE ON platform_event, audit_record TO wb_app")
        .await
        .unwrap();
    let session = connect(&super_url_in(&db)).await;
    session.batch_execute("SET ROLE wb_app").await.unwrap();
    glass(&session, "on").await;
    let cases: Vec<_> = REDACTABLE
        .iter()
        .map(|(table, column, row)| (table.to_string(), set(table, column, row, &tombstone())))
        .collect();
    all_refused(&session, &cases).await;
    // Control: the same session, as itself again.
    session.batch_execute("RESET ROLE").await.unwrap();
    for (_, sql) in &cases {
        assert_eq!(session.execute(sql, &[]).await.unwrap(), 1);
    }
}

/// A `SECURITY DEFINER` function would run with the rights of the owner for whoever calls it.
#[tokio::test]
async fn m2_no_function_of_the_schema_is_security_definer() {
    let db = migrated().await;
    let c = db.owner().await;
    let all = "SELECT proname::text FROM pg_proc WHERE pronamespace = 'public'::regnamespace";
    assert!(
        text_rows(&c, all)
            .await
            .iter()
            .any(|f| f == "wb_redaction_only")
    );
    let definers = text_rows(&c, &format!("{all} AND prosecdef")).await;
    assert!(definers.is_empty(), "{definers:?}");
}

/// A write transaction left open: 0002 gives up after its lock limit instead of queueing every
/// later write behind itself, and a retry succeeds.
#[tokio::test]
async fn m2_an_open_write_transaction_fails_the_migration_and_a_retry_succeeds() {
    let db = at_version_1().await;
    let writer = db.owner().await;
    writer.batch_execute("BEGIN").await.unwrap();
    insert_audit(&writer, 1).await.unwrap();
    let started = Instant::now();
    let err = tokio::time::timeout(Duration::from_secs(30), migrate(&db.owner_url))
        .await
        .expect("the wait is bounded")
        .expect_err("the table is in use");
    assert!(
        matches!(&err, MigrateError::Sql { version: 2, sqlstate: Some(s), message }
            if s == "55P03" && message.contains("stop `serve`")),
        "{err:?}"
    );
    assert!(started.elapsed() >= Duration::from_secs(9), "{err}");
    let probe = db.owner().await;
    assert_eq!(
        text_rows(&probe, "SELECT version::text FROM schema_migration").await,
        ["1"]
    );
    writer.batch_execute("COMMIT").await.unwrap();
    assert_eq!(migrate(&db.owner_url).await.unwrap().applied, [2, 3]);
}

/// Ingest locks the node row and the stream, writes an event and only then the stream. With the
/// table locks of 0002 taken in a weaker mode, a migration next to it ends in a deadlock.
#[tokio::test]
async fn m2_a_migration_next_to_an_ingest_waits_for_it_without_a_deadlock() {
    let db = at_version_1().await;
    let ingest = db.owner().await;
    let t = seed_tenancy(&ingest, "m2i").await;
    let node = seed_node(&ingest, t.org).await;
    let stream = seed_stream(&ingest, t.org).await;
    ingest.batch_execute("BEGIN").await.unwrap();
    for (sql, id) in [
        (
            "SELECT 1 FROM execution_node WHERE id = $1 FOR UPDATE",
            node,
        ),
        (
            "SELECT 1 FROM event_stream WHERE stream_id = $1 FOR UPDATE",
            stream,
        ),
    ] {
        ingest.query(sql, &[&id]).await.unwrap();
    }
    insert_event(&ingest, stream, 1, t.org).await.unwrap();

    let url = db.owner_url.clone();
    let run = tokio::spawn(async move { migrate(&url).await });
    let probe = db.owner().await;
    let waiting = "SELECT pid::text FROM pg_stat_activity
        WHERE datname = current_database() AND wait_event = 'relation'";
    let deadline = Instant::now() + Duration::from_secs(10);
    while text_rows(&probe, waiting).await.is_empty() {
        assert!(
            Instant::now() < deadline && !run.is_finished(),
            "0002 never waited"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    ingest
        .execute(
            "UPDATE event_stream SET last_seq = 1 WHERE stream_id = $1",
            &[&stream],
        )
        .await
        .expect("the ingest goes on");
    insert_audit(&ingest, 1).await.expect("the ingest goes on");
    ingest.batch_execute("COMMIT").await.unwrap();
    assert_eq!(run.await.unwrap().expect("then 0002 runs").applied, [2, 3]);
}

/// `wb_app` only reads and adds CA rows now, and that is all the server needs.
#[tokio::test(flavor = "multi_thread")]
async fn m2_the_app_role_still_creates_and_reads_the_ca_and_cannot_change_it() {
    let db = migrated().await;
    let pool = wb_store::Db::connect(&db.app_url, 2).await.unwrap();
    let mut conn = pool.client().await.unwrap();
    let new = wb_store::nodes::NewPkiCa {
        id: uuid::Uuid::now_v7(),
        cert_pem: "cert",
        fingerprint_sha256: &"f".repeat(64),
        key_ciphertext: &[1],
        wrapped_dek: &[2],
        key_id: "k",
        not_after: time::OffsetDateTime::now_utc() + time::Duration::days(1),
    };
    let tx = wb_store::db::begin(&mut conn).await.unwrap();
    let (first, made) = wb_store::nodes::insert_ca_if_absent(&tx, &new)
        .await
        .unwrap();
    wb_store::db::commit(tx).await.unwrap();
    assert!(made);
    let tx = wb_store::db::begin(&mut conn).await.unwrap();
    let (again, made) = wb_store::nodes::insert_ca_if_absent(&tx, &new)
        .await
        .unwrap();
    wb_store::db::commit(tx).await.unwrap();
    assert!(!made);
    assert_eq!(first.id, again.id);
    let read = wb_store::nodes::get_active_ca(&conn)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(read.id, new.id);

    let app = db.app().await;
    for sql in [
        "UPDATE pki_ca SET retired_at = now()",
        "UPDATE pki_ca SET cert_pem = 'x'",
        "DELETE FROM pki_ca",
    ] {
        expect_db_error(app.batch_execute(sql).await, "42501", sql);
    }
}

#[tokio::test]
async fn m2_a_database_at_version_1_with_rows_is_upgraded_and_its_rows_can_be_redacted() {
    let db = TestDb::create().await;
    migrate_with(&db.owner_url, &embedded()[..1]).await.unwrap();
    let c = db.owner().await;
    seed_redactable(&c, "m2g").await;
    glass(&c, "on").await;
    // At version 1 the exception does not exist.
    for (table, column, row) in REDACTABLE {
        expect_db_error(
            c.batch_execute(&set(table, column, row, &tombstone()))
                .await,
            "23001",
            table,
        );
    }
    let before = all_rows(&c).await;
    let report = migrate(&db.owner_url).await.unwrap();
    assert_eq!(report.applied, [2, 3]);
    assert_eq!(report.already_applied, [1]);
    assert_eq!(all_rows(&c).await, before, "the upgrade changes no row");
    for (table, column, row) in REDACTABLE {
        let sql = set(table, column, row, &tombstone());
        assert_eq!(c.execute(&sql, &[]).await.unwrap(), 1, "{table}");
    }
    let indexes = text_rows(
        &c,
        "SELECT indexname::text FROM pg_indexes WHERE indexname IN
         ('event_stream_node_created_idx', 'execution_node_last_boot_idx') ORDER BY 1",
    )
    .await;
    assert_eq!(indexes.len(), 2);
}

/// 9B-06: `migrate` takes no statement limit from the URL, so it can wait and a long migration can run.
#[tokio::test]
async fn m2_migrate_waits_longer_than_a_statement_timeout_of_the_url() {
    let db = TestDb::create().await;
    let sep = if db.owner_url.contains('?') { '&' } else { '?' };
    let url = format!(
        "{}{sep}options=-c%20statement_timeout%3D200ms",
        db.owner_url
    );
    check_local_url(OWNER_VAR, &url).unwrap_or_else(|why| panic!("{why}"));
    let holder = db.owner().await;
    holder
        .execute("SELECT pg_advisory_lock($1)", &[&LOCK_KEY])
        .await
        .unwrap();
    let mut list = embedded();
    list.push(Migration {
        version: 9999,
        name: "reads_the_limit".into(),
        sql: "DO $$ BEGIN
                IF current_setting('statement_timeout') <> '0' THEN
                  RAISE EXCEPTION 'statement_timeout is %', current_setting('statement_timeout');
                END IF;
              END $$"
            .into(),
    });
    let run = tokio::spawn(async move { migrate_with(&url, &list).await });
    // Well past the limit of the URL.
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(!run.is_finished(), "the wait for the lock was cut");
    holder
        .execute("SELECT pg_advisory_unlock($1)", &[&LOCK_KEY])
        .await
        .unwrap();
    let report = run.await.unwrap().expect("no statement limit");
    assert_eq!(report.applied, [1, 2, 3, 9999]);
}

async fn at_version_1() -> TestDb {
    let db = TestDb::create().await;
    migrate_with(&db.owner_url, &embedded()[..1]).await.unwrap();
    db
}

/// The migrations with `sabotage` run by 0002 in front of its closing check, in its transaction.
fn sabotaged(sabotage: &str) -> Vec<Migration> {
    let mut list = embedded();
    let marker = "-- Closing check:";
    assert_eq!(list[1].sql.matches(marker).count(), 1);
    list[1].sql = list[1]
        .sql
        .replace(marker, &format!("{sabotage};\n{marker}"));
    list
}

/// `db` is at version 1 and stays there, so one database serves every case and then the control.
async fn refused_at_version_2(db: &TestDb, url: &str, sabotage: &str, needle: &str) {
    match migrate_with(url, &sabotaged(sabotage)).await {
        Err(MigrateError::Sql {
            version: 2,
            sqlstate: Some(s),
            message,
        }) if s == "P0001" && message.contains(needle) => {}
        other => panic!("`{sabotage}`: expected a refusal with `{needle}`, got {other:?}"),
    }
    let c = db.owner().await;
    assert_eq!(
        text_rows(&c, "SELECT version::text FROM schema_migration").await,
        ["1"],
        "`{sabotage}`: 0002 is rolled back"
    );
    assert!(
        text_rows(
            &c,
            "SELECT proname::text FROM pg_proc WHERE proname = 'wb_redaction_only'"
        )
        .await
        .is_empty(),
        "`{sabotage}`: 0002 is rolled back"
    );
}

#[tokio::test]
async fn m2_the_closing_check_refuses_a_missing_disabled_or_changed_trigger() {
    let triggers = [
        ("platform_event", "platform_event_immutable"),
        ("audit_record", "audit_record_immutable"),
        ("platform_event", "platform_event_no_truncate"),
        ("audit_record", "audit_record_no_truncate"),
        (
            "execution_policy_snapshot",
            "execution_policy_snapshot_immutable",
        ),
        (
            "execution_policy_snapshot",
            "execution_policy_snapshot_no_truncate",
        ),
    ];
    let mut cases = Vec::new();
    for (table, name) in triggers {
        cases.push((format!("ALTER TABLE {table} DISABLE TRIGGER {name}"), name));
        cases.push((format!("DROP TRIGGER {name} ON {table}"), name));
    }
    cases.push((
        "ALTER TABLE audit_record ENABLE REPLICA TRIGGER audit_record_immutable".to_owned(),
        "audit_record_immutable",
    ));
    cases.push((
        "CREATE OR REPLACE TRIGGER platform_event_immutable BEFORE UPDATE OR DELETE
             ON platform_event FOR EACH ROW EXECUTE FUNCTION wb_forbid_mutation()"
            .to_owned(),
        "platform_event_immutable",
    ));
    let db = at_version_1().await;
    for (sabotage, needle) in cases {
        refused_at_version_2(&db, &db.owner_url, &sabotage, needle).await;
    }
    // Control: `ENABLE ALWAYS` is enabled, and the injection itself breaks nothing.
    let list = sabotaged("ALTER TABLE audit_record ENABLE ALWAYS TRIGGER audit_record_immutable");
    let report = migrate_with(&db.owner_url, &list).await.unwrap();
    assert_eq!(report.applied, [2, 3]);
}

#[tokio::test]
async fn m2_the_closing_check_refuses_update_or_delete_left_to_the_app_role() {
    let db = at_version_1().await;
    for (sabotage, needle) in [
        ("GRANT UPDATE ON platform_event TO wb_app", "platform_event"),
        (
            "GRANT UPDATE (details) ON audit_record TO wb_app",
            "audit_record",
        ),
        ("GRANT DELETE ON audit_record TO PUBLIC", "audit_record"),
        ("GRANT UPDATE (cert_pem) ON pki_ca TO wb_app", "pki_ca"),
        ("GRANT DELETE ON pki_ca TO wb_app", "pki_ca"),
    ] {
        refused_at_version_2(&db, &db.owner_url, sabotage, needle).await;
    }
    assert_eq!(migrate(&db.owner_url).await.unwrap().applied, [2, 3]);
}

/// The owner test of the trigger rests on `wb_app` being a member of no role. The superuser runs
/// 0002, so the membership exists only inside its transaction, which rolls back.
#[tokio::test(flavor = "multi_thread")]
async fn m2_the_closing_check_refuses_an_app_role_that_is_a_member_of_a_role() {
    let mut db = at_version_1().await;
    // Memberships are cluster-wide: should the check let the grant commit, take it back.
    db.super_cleanup("REVOKE pg_monitor FROM wb_app");
    refused_at_version_2(
        &db,
        &super_url_in(&db),
        "GRANT pg_monitor TO wb_app",
        "member of a role",
    )
    .await;
    assert_eq!(migrate(&db.owner_url).await.unwrap().applied, [2, 3]);
}
