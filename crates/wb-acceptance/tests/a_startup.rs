//! WB-003 part A, start-up and configuration: 3A-01 to 3A-04, and the reachable half of 3A-06.
//! Each test runs the real `wb-server` binary through the harness. See `a_common/mod.rs` for the
//! commands that build the binary and run these files by hand.

mod a_common;
mod support;

use a_common::*;
use support::db::TestDb;
use support::server::{finish_commands, serve_once};
use support::{Server, ServerOpts};

/// Splits the password out of a database URL (`postgres://user:password@host:port/db`).
fn url_password(url: &str) -> String {
    let cfg: tokio_postgres::Config = url.parse().expect("test database URL parses");
    String::from_utf8(cfg.get_password().expect("URL has a password").to_vec()).unwrap()
}

// ---------------------------------------------------------------------------------------------
// 3A-01
// ---------------------------------------------------------------------------------------------

/// 3A-01: Given `WB_MIGRATION_DATABASE_URL` is set in the environment of `wb-server serve`, when it
/// starts, then it exits non-zero before it binds a listener and its error names that variable.
/// "Before it binds" is read as: a non-zero exit and no `kind: startup` line (written after the bind).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a01_serve_refuses_when_migration_url_is_set() {
    let db = TestDb::create().await;
    let opts = ServerOpts::for_db(&db).env("WB_MIGRATION_DATABASE_URL", &db.owner_url);

    let out = serve_once(&opts).await;
    let text = output_text(&out);
    assert!(
        !out.status.success() && out.status.code().is_some(),
        "serve must exit non-zero, got {:?}",
        out.status
    );
    assert!(
        text.contains("WB_MIGRATION_DATABASE_URL"),
        "the error must name WB_MIGRATION_DATABASE_URL, got: {text}"
    );
    assert!(
        !has_startup_line(&text),
        "serve logged a startup line, so it had bound a listener: {text}"
    );
    assert!(
        !text.contains(&url_password(&db.owner_url)),
        "the refusal must not print the database password"
    );
    finish_commands(&opts).await;
}

// ---------------------------------------------------------------------------------------------
// 3A-02
// ---------------------------------------------------------------------------------------------

/// 3A-02: Given a database whose highest applied migration is lower than the one the binary embeds,
/// or higher than it, or whose applied checksum differs from the embedded file (per case), when
/// `serve` starts, then it exits non-zero before it binds a listener and its error names the
/// versions or the migration.
///
/// Gap: the binary embeds one migration (version 1), so "lower" can only be a database with nothing
/// applied. The refusal for that case says the schema is missing; no version number can be named.
/// This test asserts the refusal, and that the text speaks of migrations.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a02_serve_refuses_a_schema_that_is_not_current() {
    // Case 1: lower. Nothing applied.
    let lower = TestDb::create().await;
    let opts = ServerOpts::for_db(&lower).no_migrate();
    let out = serve_once(&opts).await;
    let text = output_text(&out);
    assert!(!out.status.success(), "lower: serve must exit non-zero");
    assert!(
        text.to_lowercase().contains("migrat"),
        "lower: the error must speak of migrations, got: {text}"
    );
    assert!(!has_startup_line(&text), "lower: a startup line was logged");
    finish_commands(&opts).await;

    // Cases 2 and 3 start from a migrated database and change `schema_migration` as the owner.
    let db = TestDb::create().await;
    let opts = ServerOpts::for_db(&db);
    let migrated = run_migrate(&opts).await;
    assert!(
        migrated.status.success(),
        "migrate: {}",
        output_text(&migrated)
    );
    let opts = opts.no_migrate();
    let owner = db.owner().await;

    // Case 2: higher. The database holds a version the binary does not know.
    owner
        .execute(
            "INSERT INTO schema_migration (version, name, checksum) VALUES (2, 'future', $1)",
            &[&"a".repeat(64)],
        )
        .await
        .unwrap();
    let out = serve_once(&opts).await;
    let text = output_text(&out);
    assert!(!out.status.success(), "higher: serve must exit non-zero");
    let numbers = numbers_in(&text);
    assert!(
        numbers.iter().any(|n| n == "2") && numbers.iter().any(|n| n == "1"),
        "higher: the error must name the database version 2 and the binary version 1, got: {text}"
    );
    assert!(
        !has_startup_line(&text),
        "higher: a startup line was logged"
    );
    owner
        .execute("DELETE FROM schema_migration WHERE version = 2", &[])
        .await
        .unwrap();

    // Case 3: the applied checksum differs from the embedded file.
    owner
        .execute(
            "UPDATE schema_migration SET checksum = $1 WHERE version = 1",
            &[&"0".repeat(64)],
        )
        .await
        .unwrap();
    let out = serve_once(&opts).await;
    let text = output_text(&out);
    assert!(!out.status.success(), "checksum: serve must exit non-zero");
    assert!(
        text.to_lowercase().contains("migration") && numbers_in(&text).iter().any(|n| n == "1"),
        "checksum: the error must name migration 1, got: {text}"
    );
    assert!(
        !has_startup_line(&text),
        "checksum: a startup line was logged"
    );
    finish_commands(&opts).await;
}

// ---------------------------------------------------------------------------------------------
// 3A-03
// ---------------------------------------------------------------------------------------------

/// 3A-03: Given `WB_PUBLIC_URL` is `http://` with a host that is not loopback, `https://`, or
/// `http://` with `127.0.0.1` or `localhost` (per case), when `serve` starts, then it refuses the
/// first and starts in the other two.
///
/// Also proves the graceful stop of 2.10 step 4 on every server that started: SIGTERM, exit 0, and
/// the port no longer accepts a connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a03_public_url_must_be_https_or_loopback() {
    let db = TestDb::create().await;

    for refused in ["http://example.com", "http://127.0.0.1.evil.example"] {
        let mut opts = ServerOpts::for_db(&db);
        opts.public_url = Some(refused.to_string());
        let out = serve_once(&opts).await;
        let text = output_text(&out);
        assert!(
            !out.status.success() && out.status.code().is_some(),
            "{refused}: serve must exit non-zero, got {:?}",
            out.status
        );
        assert!(
            text.contains("WB_PUBLIC_URL"),
            "{refused}: the error must name WB_PUBLIC_URL, got: {text}"
        );
        assert!(
            !has_startup_line(&text),
            "{refused}: serve logged a startup line"
        );
        finish_commands(&opts).await;
    }

    for accepted in [
        "https://wb.test",
        "http://127.0.0.1:8080",
        "http://localhost:8080",
    ] {
        let mut opts = ServerOpts::for_db(&db);
        opts.public_url = Some(accepted.to_string());
        let mut server = Server::start(opts).await;
        let r = server.client().get("/healthz").send().await;
        assert_eq!(r.status.as_u16(), 200, "{accepted}: /healthz");
        let port = server.port();
        let status = server.stop().await;
        assert!(
            status.success(),
            "{accepted}: SIGTERM must drain and exit 0, got {status}"
        );
        assert!(
            tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_err(),
            "{accepted}: the port still accepts connections after the server exited"
        );
        server.finish().await;
    }
}

// ---------------------------------------------------------------------------------------------
// 3A-04
// ---------------------------------------------------------------------------------------------

/// 3A-04: Given an empty database and the owner role in `WB_MIGRATION_DATABASE_URL`, when
/// `wb-server migrate` runs, then it exits 0 and `schema_migration` holds version 1 with the
/// checksum of `0001_baseline.sql`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a04_migrate_applies_the_baseline() {
    let db = TestDb::create().await;
    let opts = ServerOpts::for_db(&db).no_migrate();

    let out = run_migrate(&opts).await;
    assert!(
        out.status.success(),
        "migrate must exit 0, got {:?}: {}",
        out.status,
        output_text(&out)
    );
    assert!(
        !output_text(&out).contains(&url_password(&db.owner_url)),
        "migrate printed the owner password"
    );

    let sql = std::fs::read_to_string(repo_file("crates/wb-store/migrations/0001_baseline.sql"))
        .expect("0001_baseline.sql is in the repository");
    let owner = db.owner().await;
    let rows = owner
        .query("SELECT version, checksum FROM schema_migration", &[])
        .await
        .unwrap();
    assert_eq!(rows.len(), 1, "schema_migration must hold one row");
    assert_eq!(rows[0].get::<_, i32>(0), 1);
    assert_eq!(
        rows[0].get::<_, String>(1),
        lower_hex_sha256(&sql),
        "the checksum is the lowercase hex SHA-256 of 0001_baseline.sql"
    );
    finish_commands(&opts).await;
}

// ---------------------------------------------------------------------------------------------
// 3A-06, first case
// ---------------------------------------------------------------------------------------------

/// 3A-06, case 1: Given Postgres reachable with the current schema, when `GET /readyz` is called,
/// then it answers 200. The stopped-Postgres case is in `a_postgres_down.rs`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a06_readyz_answers_200_when_the_database_is_reachable() {
    let db = TestDb::create().await;
    let server = Server::start(ServerOpts::for_db(&db)).await;
    let r = server.client().get("/readyz").send().await;
    assert_eq!(r.status.as_u16(), 200, "/readyz: {}", r.text());
    assert_eq!(r.json()["status"], "ok");
    server.finish().await;
}
