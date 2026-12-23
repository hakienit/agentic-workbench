//! WB-003 part C, 3C-06 (CI-10, WS-08): the seed scan on a real server run.
//!
//! The scan itself (`support/scan.rs`) is proved on fixed text in `harness_selftest.rs`. What this file
//! proves is the run of the real `wb-server` through `Server::finish`:
//!
//! - a clean run (a login with the test password, a session cookie, the metrics token used in a request)
//!   passes: none of the three seeds is in the log, in a `pg_dump` of the database or in the artifact
//!   directory;
//! - one seed deliberately printed to the log (per case: the test password, the cookie value, the metrics
//!   token) fails `finish`, naming the label and `file:line`, and never printing the value;
//! - a seed in the database fails `finish`, naming the table; a seed in the artifact directory names the
//!   file and line.
//!
//! The "printed to the log" is a line in the exact JSON shape of 2.16 that the test appends to the
//! server's stdout file after the server has stopped: the server never prints a secret, so the test
//! plays the server that does. The line is valid, so the only problem `finish` reports is 3C-06.
//!
//! How to run by hand: see `a_common/mod.rs` (same binary and cluster as the part A tests).

mod a_common;
mod b_common;
mod n_common;
mod support;

use a_common::*;
use support::server::{sanitize, workspace_root};
use support::{Server, ServerOpts};

/// The text of the panic that a failed `finish` raises.
async fn finish_panic(server: Server) -> String {
    let err = tokio::spawn(async move { server.finish().await })
        .await
        .expect_err("finish must fail: a seed is planted");
    assert!(err.is_panic(), "expected a panic, got {err}");
    let payload = err.into_panic();
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

/// The `server-N.stdout.log` of a stopped server (the one run of the test).
fn stdout_file(server: &Server) -> std::path::PathBuf {
    let mut files: Vec<_> = std::fs::read_dir(server.log_dir())
        .expect("log directory")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("server-") && n.ends_with(".stdout.log"))
        })
        .collect();
    files.sort();
    assert_eq!(files.len(), 1, "one server run, one stdout file: {files:?}");
    files.remove(0)
}

/// Appends one log line of the shape of 2.16 that holds `secret` in `msg`; returns its number.
fn print_seed_to_log(server: &Server, secret: &str) -> (String, usize) {
    let path = stdout_file(server);
    let before = std::fs::read_to_string(&path).expect("stdout is UTF-8");
    assert!(
        before.is_empty() || before.ends_with('\n'),
        "the log ends in a newline"
    );
    let line = serde_json::json!({
        "ts": "2026-12-15T10:00:00.123Z", "level": "info", "service": "wb-server", "version": "0.1.0",
        "instance_id": "0193b5c0-0000-7000-8000-000000000000", "kind": "startup",
        "msg": format!("debug: {secret}"), "target": "wb_server::api::serve"
    });
    std::fs::write(&path, format!("{before}{line}\n")).expect("append");
    (
        path.file_name().unwrap().to_string_lossy().into_owned(),
        before.lines().count() + 1,
    )
}

fn assert_names_place_and_hides_value(
    message: &str,
    kind: &str,
    labels: &[&str],
    place: &str,
    value: &str,
) {
    assert!(
        labels
            .iter()
            .any(|l| message.contains(&format!("3C-06: {kind} seed `{l}` found at {place}"))),
        "wanted `3C-06: {kind} seed `<one of {labels:?}>` found at {place}` in:\n{message}"
    );
    assert!(
        !message.contains(value),
        "the failure text must not hold the seed value"
    );
    assert!(
        !message.contains("3A-32"),
        "the planted line is valid JSON, so only 3C-06 may fire:\n{message}"
    );
}

// ---- 3C-06 ----------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3c06_a_clean_run_with_password_cookie_and_metrics_token_passes_the_scan() {
    let (_db, server) = admin_server(|o| o.metrics_token(METRICS_TOKEN)).await;
    let c = admin_client(&server).await;
    let cookie = c.session().expect("the login set a session cookie");
    assert!(
        cookie.len() >= support::scan::MIN_SEED_LEN,
        "the cookie is long enough to be scanned"
    );
    let r = c
        .get("/metrics")
        .header("authorization", &format!("Bearer {METRICS_TOKEN}"))
        .send()
        .await;
    assert_eq!(r.status.as_u16(), 200, "{}", r.text());
    // The three seeds are in the log directory's reach: nothing of them is in any file. `finish`
    // runs the scan of the log, the dump and the artifact directory and fails on a hit.
    server.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3c06_a_password_printed_to_the_log_fails_the_scan_naming_file_and_line() {
    let (_db, mut server) = admin_server(|o| o).await;
    let _ = admin_client(&server).await;
    server.stop().await;
    let (file, line) = print_seed_to_log(&server, ADMIN_PW);
    let message = finish_panic(server).await;
    assert_names_place_and_hides_value(
        &message,
        "log",
        &["admin password", "login password"],
        &format!("{file}:{line}"),
        ADMIN_PW,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3c06_a_session_cookie_printed_to_the_log_fails_the_scan_naming_file_and_line() {
    let (_db, mut server) = admin_server(|o| o).await;
    let c = admin_client(&server).await;
    let cookie = c.session().expect("a session cookie");
    server.stop().await;
    let (file, line) = print_seed_to_log(&server, &cookie);
    let message = finish_panic(server).await;
    assert_names_place_and_hides_value(
        &message,
        "log",
        &["session cookie"],
        &format!("{file}:{line}"),
        &cookie,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3c06_the_metrics_token_printed_to_the_log_fails_the_scan_naming_file_and_line() {
    let (_db, mut server) = admin_server(|o| o.metrics_token(METRICS_TOKEN)).await;
    server.stop().await;
    let (file, line) = print_seed_to_log(&server, METRICS_TOKEN);
    let message = finish_panic(server).await;
    assert_names_place_and_hides_value(
        &message,
        "log",
        &["metrics token"],
        &format!("{file}:{line}"),
        METRICS_TOKEN,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3c06_a_seed_in_the_database_fails_the_scan_naming_the_table() {
    const PLANTED: &str = "Planted-Db-Seed-5d2b7e41";
    let (db, server) = admin_server(|o| o).await;
    seed(&server, "planted database seed", PLANTED);
    let owner = db.owner().await;
    let n = owner
        .execute(
            "UPDATE app_user SET display_name = $1 WHERE email = $2",
            &[&PLANTED, &ADMIN_EMAIL],
        )
        .await
        .expect("update display_name");
    assert_eq!(n, 1);
    drop(owner);
    let message = finish_panic(server).await;
    assert_names_place_and_hides_value(
        &message,
        "database",
        &["planted database seed"],
        "table public.app_user",
        PLANTED,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3c06_a_seed_in_the_artifact_directory_fails_the_scan_naming_file_and_line() {
    const PLANTED: &str = "Planted-Artifact-Seed-8c14a9f0";
    let name = "t3c06_artifact_seed_run";
    let (_db, server) = admin_server(|o| ServerOpts {
        test_name: Some(name.to_string()),
        ..o
    })
    .await;
    seed(&server, "planted artifact seed", PLANTED);
    let dir = workspace_root()
        .join("target/wb-acceptance/artifacts")
        .join(sanitize(name));
    assert!(
        dir.is_dir(),
        "the harness made the artifact directory {}",
        dir.display()
    );
    std::fs::write(
        dir.join("evidence.txt"),
        format!("first line\nresult: {PLANTED}\n"),
    )
    .unwrap();
    let message = finish_panic(server).await;
    assert_names_place_and_hides_value(
        &message,
        "artifact",
        &["planted artifact seed"],
        "evidence.txt:2",
        PLANTED,
    );
}

// ---- 8A-27: the node channel --------------------------------------------------------------

/// 8A-27: after registrations (stdin and `--token-file`, a refused second use, a status), no token
/// secret and no private key is in the logs of the server or the daemon, in the database dump (the
/// audit records included) or in the artifacts. The tests of `n_enroll` and `n_gateway` end with
/// the same scan over the same seeds: `Server::finish` or `finish_commands`, and for the tests
/// without a server (8A-12, 17, 31, 35) `Daemon::assert_clean_logs` over their logs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a27_no_token_secret_and_no_private_key_appears_in_clear() {
    let w = b_common::world().await;
    let org = n_common::org(&w, "a27").await;
    let token = n_common::mint(&w, &w.admin, "personal", &org).await;
    let (d, _) = n_common::enrolled_daemon(&w, &token).await;
    assert_eq!(d.status().await.status.code(), Some(0));
    let again = n_common::daemon(&w);
    assert_eq!(again.enroll(&token).await.status.code(), Some(1), "used");
    let shared = n_common::mint(&w, &w.admin, "shared", &org).await;
    let from_file = n_common::daemon(&w);
    assert_eq!(
        from_file.enroll_from_file(&shared).await.status.code(),
        Some(0)
    );

    // The private keys: of both daemons (seeded by the harness) and of the CA.
    let stored = n_common::unsealed(&w).await;
    let der_hex: String = stored.key_der.iter().map(|b| format!("{b:02x}")).collect();
    w.server
        .seed("CA private key, DER in hex", &der_hex[72..136]);
    let ca_key = rcgen::KeyPair::try_from(stored.key_der.as_slice()).expect("PKCS#8");
    for line in ca_key.serialize_pem().lines() {
        if !line.starts_with("-----") && line.len() >= 16 {
            w.server.seed("CA private key, PEM", line);
        }
    }
    // Control: the key of a daemon is a seed, so the scan below would find it.
    let seeds = n_common::seeds(&w);
    for daemon in [&d, &from_file] {
        let found = support::scan::scan_bytes(
            "key.pem",
            daemon.read_identity("key.pem").as_bytes(),
            &seeds,
        );
        assert!(!found.is_empty(), "the daemon key is not registered");
    }
    let token_found = support::scan::scan_bytes("token", token.as_bytes(), &seeds);
    assert!(!token_found.is_empty(), "the token is not registered");

    // No private key of any kind, also none this test does not know.
    let dump = support::scan::pg_dump_data(&w.db.owner_url)
        .await
        .expect("pg_dump");
    assert!(
        dump.contains("node.enrolled"),
        "the dump holds the audit records"
    );
    assert!(
        !dump.contains("PRIVATE KEY"),
        "a private key in the database"
    );
    for file in std::fs::read_dir(w.server.log_dir()).expect("logs") {
        let path = file.expect("entry").path();
        let data = std::fs::read(&path).expect("log file");
        assert!(
            !String::from_utf8_lossy(&data).contains("PRIVATE KEY"),
            "a private key in {}",
            path.display()
        );
    }
    w.server.finish().await;
}
