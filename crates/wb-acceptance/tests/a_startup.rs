//! WB-003 part A, start-up and configuration: 3A-01 to 3A-04, and the reachable half of 3A-06.
//! Each test runs the real `wb-server` binary through the harness. See `a_common/mod.rs` for the
//! commands that build the binary and run these files by hand.

mod a_common;
mod support;

use a_common::*;
use support::db::TestDb;
use support::server::{
    admin_env, check_bin, finish_commands, master_key_file, master_key_hex, migrate_env,
    resolve_bin, serve_env, serve_env_for, serve_once, wait_or_kill, workspace_root,
};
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
/// The binary embeds versions 1 to 3. A database with nothing applied is refused with "the schema
/// is missing", which can name no version; a database at version 2 is refused with both numbers.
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

    // The other cases start from a migrated database and change `schema_migration` as the owner.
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
            "INSERT INTO schema_migration (version, name, checksum) VALUES (9999, 'future', $1)",
            &[&"a".repeat(64)],
        )
        .await
        .unwrap();
    let out = serve_once(&opts).await;
    let text = output_text(&out);
    assert!(!out.status.success(), "higher: serve must exit non-zero");
    assert!(
        text.contains("at migration 9999") && text.contains("knows up to 3"),
        "higher: the error must name the database version 9999 and the binary version 3, got: {text}"
    );
    assert!(
        !has_startup_line(&text),
        "higher: a startup line was logged"
    );
    owner
        .execute("DELETE FROM schema_migration WHERE version = 9999", &[])
        .await
        .unwrap();

    // Case 2b: lower, one version behind. The row of version 3 goes and comes back.
    owner
        .batch_execute(
            "CREATE TEMP TABLE kept AS SELECT * FROM schema_migration WHERE version = 3; \
             DELETE FROM schema_migration WHERE version = 3",
        )
        .await
        .unwrap();
    let out = serve_once(&opts).await;
    let text = output_text(&out);
    assert!(!out.status.success(), "behind: serve must exit non-zero");
    assert!(
        text.contains("at migration 2") && text.contains("needs 3"),
        "behind: the error must name the database version 2 and the binary version 3, got: {text}"
    );
    assert!(
        !has_startup_line(&text),
        "behind: a startup line was logged"
    );
    owner
        .batch_execute("INSERT INTO schema_migration SELECT * FROM kept")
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
/// `wb-server migrate` runs, then it exits 0 and `schema_migration` holds versions 1 to 3 with the
/// checksums of `0001_baseline.sql` and `0002_break_glass_redaction.sql`.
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

    let owner = db.owner().await;
    let rows = owner
        .query(
            "SELECT version, checksum FROM schema_migration ORDER BY version",
            &[],
        )
        .await
        .unwrap();
    let applied: Vec<(i32, String)> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
    let file = |name: &str| {
        let path = format!("crates/wb-store/migrations/{name}");
        let sql = std::fs::read_to_string(repo_file(&path)).expect("the migration file");
        lower_hex_sha256(&sql)
    };
    assert_eq!(
        applied,
        [
            (1, file("0001_baseline.sql")),
            (2, file("0002_break_glass_redaction.sql")),
            (3, file("0003_node_rootful_acceptance.sql")),
        ],
        "each checksum is the lowercase hex SHA-256 of its file"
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

// ---------------------------------------------------------------------------------------------
// Contract 2.3 (R-h): the default of WB_HTTP_ADDR
// ---------------------------------------------------------------------------------------------

/// Kills the child on every exit path of the test below, a panic included.
struct Running(std::process::Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Contract 2.3 (R-h, 2026-12-15): Given `WB_HTTP_ADDR` is not set, when `serve` starts, then it
/// listens on `127.0.0.1:8080` and on no other interface (the old default `0.0.0.0:8080` exposed a
/// native run on every interface). The startup line names the bound address, and `/healthz`
/// answers on loopback port 8080.
///
/// The harness always sets `WB_HTTP_ADDR`, so this test starts the binary by hand, from the same
/// environment as every other test minus that one variable. It needs port 8080 on loopback: when
/// something else holds it, the test prints `SKIPPED` and ends without failing, since the default
/// cannot be observed then. Check the default through the pure function `Config::from_env` in
/// `crates/wb-server/src/config.rs` as well.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c2_3_default_http_addr_is_loopback_8080() {
    if std::net::TcpListener::bind("127.0.0.1:8080").is_err() {
        eprintln!(
            "SKIPPED c2_3_default_http_addr_is_loopback_8080: 127.0.0.1:8080 is not free, so the \
             default address cannot be observed"
        );
        return;
    }
    let db = TestDb::create().await;
    migrate_db(&db).await;
    let opts = ServerOpts::for_db(&db);
    let mut env = serve_env(&opts, 8080, "http://127.0.0.1:8080");
    assert!(env.remove("WB_HTTP_ADDR").is_some(), "the harness sets it");

    let bin = resolve_bin(|k| std::env::var(k).ok(), &workspace_root());
    check_bin(&bin).unwrap_or_else(|why| panic!("{why}"));
    let dir = repo_file("target/wb-acceptance/logs/c2_3_default_http_addr_is_loopback_8080");
    std::fs::create_dir_all(&dir).unwrap();
    let (stdout, stderr) = (dir.join("serve.stdout.log"), dir.join("serve.stderr.log"));
    let child = std::process::Command::new(&bin)
        .arg("serve")
        .env_clear()
        .envs(&env)
        .stdin(std::process::Stdio::null())
        .stdout(std::fs::File::create(&stdout).unwrap())
        .stderr(std::fs::File::create(&stderr).unwrap())
        .spawn()
        .unwrap_or_else(|e| panic!("cannot run {}: {e}", bin.display()));
    let mut running = Running(child);

    // Wait for the startup line (the bind has happened) or for an exit.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let startup = loop {
        let text = std::fs::read_to_string(&stdout).unwrap_or_default();
        if let Some(line) = text.lines().find(|l| {
            serde_json::from_str::<serde_json::Value>(l).is_ok_and(|v| v["kind"] == "startup")
        }) {
            break serde_json::from_str::<serde_json::Value>(line).unwrap();
        }
        if let Some(exit) = running.0.try_wait().unwrap() {
            let err = std::fs::read_to_string(&stderr).unwrap_or_default();
            let all = format!("{text}\n{err}");
            if all.contains("cannot bind") {
                eprintln!(
                    "SKIPPED c2_3_default_http_addr_is_loopback_8080: lost the race for 8080"
                );
                return;
            }
            panic!("serve exited with {exit} before it started: {all}");
        }
        assert!(
            std::time::Instant::now() < deadline,
            "serve printed no startup line within 20 s"
        );
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    };
    assert_eq!(
        startup["addr"], "127.0.0.1:8080",
        "the default WB_HTTP_ADDR is loopback port 8080, got: {startup}"
    );
    let probe = support::Client::new(
        std::net::SocketAddr::from(([127, 0, 0, 1], 8080)),
        "http://127.0.0.1:8080",
        support::Seeds::new(),
    );
    let r = probe.get("/healthz").send().await;
    assert_eq!(r.status.as_u16(), 200, "/healthz on 127.0.0.1:8080");

    let _ = std::process::Command::new("kill")
        .args(["-TERM", &running.0.id().to_string()])
        .status();
    let exit = wait_or_kill(
        "wb-server after SIGTERM",
        &mut running.0,
        std::time::Duration::from_secs(10),
    )
    .await
    .unwrap_or_else(|why| panic!("{why}"));
    assert!(
        exit.success(),
        "SIGTERM must end the server with exit 0, got {exit}"
    );
}

// ---------------------------------------------------------------------------------------------
// WB-008 part A, harness for the node channel configuration (tasks 2.1 and 2.15)
// ---------------------------------------------------------------------------------------------

const NODE_VARS: [&str; 6] = [
    "WB_NODE_GATEWAY_URL",
    "WB_MASTER_KEY_FILE",
    "WB_GRPC_ADDR",
    "WB_HEARTBEAT_MS",
    "WB_LEASE_HEARTBEATS",
    "WB_RECONNECT_BACKOFF_MAX_MS",
];

/// 2.15: `serve` gets the gateway URL and the gRPC address on the node port, the master key file,
/// and the timings 1000, 3 and 4000. `migrate` and `admin create` get none of them (2.1: they
/// neither read nor require them, and the owner role never sees the key). A test's own variable
/// wins, and `unset` removes one, a harness default included.
#[test]
fn t8a_harness_gives_only_serve_the_node_configuration() {
    let opts = ServerOpts::from_urls(
        "postgres://o:ownerpw@127.0.0.1:1/d",
        "postgres://a:apppw@127.0.0.1:1/d",
        "t8a_env",
    );
    let key = std::path::Path::new("/k/t8a_env.key");
    let env = serve_env_for(&opts, 4000, 4001, key, "http://127.0.0.1:4000");
    assert_eq!(env["WB_NODE_GATEWAY_URL"], "https://127.0.0.1:4001");
    assert_eq!(env["WB_GRPC_ADDR"], "127.0.0.1:4001");
    assert_eq!(env["WB_MASTER_KEY_FILE"], "/k/t8a_env.key");
    assert_eq!(env["WB_HEARTBEAT_MS"], "1000");
    assert_eq!(env["WB_LEASE_HEARTBEATS"], "3");
    assert_eq!(env["WB_RECONNECT_BACKOFF_MAX_MS"], "4000");
    assert_eq!(
        env["WB_HTTP_ADDR"], "127.0.0.1:4000",
        "the HTTP side is as before"
    );

    for name in NODE_VARS {
        assert!(
            !migrate_env(&opts).contains_key(name) && !admin_env(&opts).contains_key(name),
            "{name} must not reach `migrate` or `admin create`"
        );
    }

    let tweaked = ServerOpts::from_urls("o", "a", "t8a_env")
        .env("WB_HEARTBEAT_MS", "2000")
        .unset("WB_MASTER_KEY_FILE")
        .unset("WB_NODE_GATEWAY_URL");
    let env = serve_env_for(&tweaked, 4000, 4001, key, "http://127.0.0.1:4000");
    assert_eq!(env["WB_HEARTBEAT_MS"], "2000", "a test's variable wins");
    assert!(!env.contains_key("WB_MASTER_KEY_FILE") && !env.contains_key("WB_NODE_GATEWAY_URL"));
    assert_eq!(
        env["WB_GRPC_ADDR"], "127.0.0.1:4001",
        "only the named ones go"
    );

    // The wrapper picks a second port of its own: never the HTTP port.
    for _ in 0..20 {
        let env = serve_env(&opts, 4000, "http://127.0.0.1:4000");
        let node: u16 = env["WB_GRPC_ADDR"]
            .rsplit(':')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert_ne!(node, 4000);
        assert_eq!(
            env["WB_NODE_GATEWAY_URL"],
            format!("https://127.0.0.1:{node}")
        );
    }
}

/// 2.1: the key file holds exactly 64 lower-case hex characters (at most one final LF), is a
/// regular file and is not writable by group or others. The same database always gets the same
/// key (a restart, or a second server, must unseal the CA the first one made, ADR-0026), and two
/// databases get two keys.
#[test]
fn t8a_master_key_file_is_valid_stable_and_private() {
    use std::os::unix::fs::PermissionsExt;
    let (a, b) = ("t8a_key_one", "t8a_key_two");
    let path = master_key_file(a);
    let text = std::fs::read_to_string(&path).unwrap();
    let hex = text.strip_suffix('\n').unwrap_or(&text);
    assert_eq!(hex.len(), 64, "32 bytes as hex");
    assert!(
        hex.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
        "lower-case hex only"
    );
    assert!(
        std::fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_file()
    );
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        mode & 0o077,
        0,
        "no access for group or others, got {mode:o}"
    );
    assert_eq!(hex, master_key_hex(a));

    assert_eq!(master_key_file(a), path, "same file");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text, "same key");
    assert_ne!(master_key_hex(a), master_key_hex(b));
    assert!(
        !path.starts_with(repo_file("target/wb-acceptance/logs"))
            && !path.starts_with(repo_file("target/wb-acceptance/artifacts")),
        "the key file lies outside the directories the seed scan reads"
    );
}

/// 2.15: a server on a database gets a node port that is not its HTTP port and stays the same over
/// a restart; the master key is a seed of the run, so `finish` fails if a log, a dump or an
/// artifact holds it (3C-06). The same database is used twice: the second start must accept the
/// CA of the first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a_server_starts_on_two_ports_and_keeps_the_master_key_out_of_the_run() {
    let db = TestDb::create().await;
    let mut server = Server::start(ServerOpts::for_db(&db)).await;
    let (http, node) = (server.port(), server.node_port());
    assert!(node != 0 && node != http, "http {http}, node {node}");
    assert_eq!(
        server.client().get("/healthz").send().await.status.as_u16(),
        200
    );
    server.restart().await;
    assert_eq!((server.port(), server.node_port()), (http, node));
    assert_eq!(
        server.client().get("/healthz").send().await.status.as_u16(),
        200
    );
    server.finish().await;

    let again = Server::start(ServerOpts::for_db(&db)).await;
    assert_eq!(
        again.client().get("/healthz").send().await.status.as_u16(),
        200
    );
    again.finish().await;
}
