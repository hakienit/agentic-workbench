//! WB-005 part A, static serving of the web build (task Q-03; docs/specs/WB-005-tasks.md 2.3 and 2.8,
//! ADR-0024): criteria 5A-11 to 5A-19.
//!
//! The tests run the real `wb-server` (the failpoints build of `scripts/check.sh`, found through the
//! harness) with `WB_WEB_DIR` on the fixture build `tests/fixtures/web/` (an `index.html` with a marker
//! text, `assets/app-AbCd1234.js` and `assets/readme.txt`). They need no Node and no real build.
//!
//! - 5A-11 to 5A-15, 5A-18: one test per criterion, per case inside.
//! - 5A-16: the 401 sweep and the 404 sweep of `b_routes.rs` repeated with `WB_WEB_DIR` set (the
//!   private helpers of that file are copied here in the least form). The original `t3b24`, `t3b26`
//!   and `t3b27` stay unchanged and run in their own file.
//! - 5A-17: raw paths such as `/assets/../../Cargo.toml` go over a raw TCP socket, because an HTTP
//!   client normalises them. The web directory is a copy of the fixture inside a temp directory that
//!   also holds a canary `Cargo.toml` outside it and another inside it but not under `assets/`: a
//!   server that read the disk by the request path would return a canary.
//! - 5A-19: a start with a bad directory refuses before it opens the database. Every case runs on a
//!   database with no schema (`no_migrate`), so a text that names `WB_WEB_DIR` and not the missing
//!   schema proves the order. A control case (good directory) shows the schema text instead.
//!
//! The CSP string is typed here from `docs/p0/08` section 11, not copied from `web.rs`; a test also
//! reads the document. How to run by hand: see `a_common/mod.rs` (same binary and cluster), then
//! `cargo test -p wb-acceptance --test w_static`.

mod a_common;
mod b_common;
mod support;

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use b_common::*;
use serde_json::Value;
use support::db::TestDb;
use support::{Client, Response, Server, ServerOpts, finish_commands, serve_once};

/// `docs/p0/08` section 11, the CSP of the web UI.
const CSP: &str = "default-src 'self'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'";
const INDEX_MARKER: &str = "wb-fixture-index-marker-7f3a91";
const ASSET_MARKER: &str = "wb-fixture-asset-marker-2c8d40";
const README_MARKER: &str = "wb-fixture-readme-marker-b51e07";
const CLIENT_ROUTE: &str = "/organizations/0190a5b2-4f6e-7c3a-8d11-2b9f0e6a5c77";
const HASHED_ASSET: &str = "/assets/app-AbCd1234.js";
const REFUSAL_TEXT: &str = "WB_WEB_DIR: ";

// ---- helpers ---------------------------------------------------------------------------------

fn fixture_dir() -> PathBuf {
    repo_file("crates/wb-acceptance/tests/fixtures/web")
}

fn fixture_index() -> Vec<u8> {
    std::fs::read(fixture_dir().join("index.html")).expect("fixture index.html")
}

/// A directory under the temp directory, removed on drop.
struct Tmp(PathBuf);

impl Tmp {
    fn new() -> Tmp {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wb-w-static-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp directory");
        Tmp(dir)
    }

    fn join(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create target directory");
    for entry in std::fs::read_dir(from).expect("read fixture directory") {
        let entry = entry.expect("directory entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy fixture file");
        }
    }
}

/// A copy of the fixture build at `<tmp>/<name>` that tests may change.
fn build_copy(tmp: &Tmp, name: &str) -> PathBuf {
    let dir = tmp.join(name);
    copy_dir(&fixture_dir(), &dir);
    dir
}

fn dir_text(dir: &Path) -> &str {
    dir.to_str().expect("temp path is UTF-8")
}

/// A database with no schema and a server on it. `web_dir` `None` leaves `WB_WEB_DIR` unset.
/// Bind as `let (db, server)`: the server drops first.
async fn static_server(web_dir: Option<&Path>) -> (TestDb, Server) {
    let db = TestDb::create().await;
    let mut opts = ServerOpts::for_db(&db);
    if let Some(dir) = web_dir {
        opts = opts.env("WB_WEB_DIR", dir_text(dir));
    }
    let server = Server::start(opts).await;
    (db, server)
}

fn header_values(r: &Response, name: &str) -> Vec<String> {
    r.headers
        .get_all(name)
        .iter()
        .map(|v| v.to_str().expect("header is text").to_string())
        .collect()
}

fn content_type(r: &Response) -> String {
    r.header("content-type").unwrap_or("").to_string()
}

/// The shape of the JSON 404 of C5, and none of the headers of a static answer.
fn assert_json_404(r: &Response, what: &str) {
    assert_eq!(status(r), 404, "{what}: {}", r.text());
    assert_eq!(content_type(r), "application/json", "{what}");
    assert_eq!(
        error_of(r),
        ("not_found".to_string(), None),
        "{what}: {}",
        r.text()
    );
    for h in [
        "content-security-policy",
        "x-content-type-options",
        "referrer-policy",
    ] {
        assert!(
            r.headers.get(h).is_none(),
            "{what}: a JSON 404 must not carry the static header {h}"
        );
    }
    // 5A-69: an API answer is never cached when no value was set.
    assert_eq!(
        header_values(r, "cache-control"),
        vec!["no-store".to_string()],
        "{what}: a JSON 404 carries Cache-Control: no-store, once"
    );
    assert!(
        !r.text().contains(INDEX_MARKER),
        "{what}: the body is index.html, not the JSON error"
    );
}

/// One GET over a raw TCP socket, so the path reaches the server as written (an HTTP client
/// normalises `..` and rewrites escapes). Returns the status code and the body.
fn raw_get(port: u16, path: &str) -> (u16, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to the server");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("read timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .expect("write timeout");
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .expect("send the request");
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .unwrap_or_else(|e| panic!("GET {path}: no complete answer: {e}"));
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or_else(|| panic!("GET {path}: no end of headers in {} bytes", raw.len()));
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let code = head
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("GET {path}: bad status line: {head}"));
    (code, raw[split + 4..].to_vec())
}

// ---------------------------------------------------------------------------------------------
// 5A-11
// ---------------------------------------------------------------------------------------------

/// 5A-11: Given `WB_WEB_DIR` names the fixture directory, when `GET /` and `GET /organizations/<uuid>`
/// are called with an accepted `Host` and no session (per path), then the answer is 200 with
/// `Content-Type: text/html` and the body of `index.html`. Extra cases of the same rule: HEAD answers
/// 200 with no body, and `/assets` without a trailing slash is the index (by contract, 2.3 step 4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t5a11_get_root_and_a_client_route_answer_the_index_without_a_session() {
    let (_db, server) = static_server(Some(&fixture_dir())).await;
    let index = fixture_index();
    assert!(
        String::from_utf8_lossy(&index).contains(INDEX_MARKER),
        "the fixture index.html holds its marker"
    );
    let c = server.client();
    assert_eq!(c.session(), None, "no session");
    for path in ["/", CLIENT_ROUTE, "/login?next=%2F", "/assets"] {
        let r = c.get(path).send().await;
        assert_eq!(status(&r), 200, "GET {path}: {}", r.text());
        assert!(
            content_type(&r).starts_with("text/html"),
            "GET {path}: content type {}",
            content_type(&r)
        );
        assert_eq!(
            &r.body[..],
            &index[..],
            "GET {path}: not the body of index.html"
        );
    }
    // The accepted local `Host` forms, both.
    let port = server.port();
    for host in [format!("127.0.0.1:{port}"), format!("localhost:{port}")] {
        let r = c.get("/").header("host", &host).send().await;
        assert_eq!(status(&r), 200, "GET / with Host {host}");
        assert_eq!(&r.body[..], &index[..], "Host {host}");
    }
    for path in ["/", CLIENT_ROUTE] {
        let r = c.request("HEAD", path).send().await;
        assert_eq!(status(&r), 200, "HEAD {path}");
        assert!(content_type(&r).starts_with("text/html"), "HEAD {path}");
        assert!(r.body.is_empty(), "HEAD {path}: the body must be empty");
    }
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 5A-12
// ---------------------------------------------------------------------------------------------

/// 5A-12: Given the same setup, when `GET /` and `GET /organizations/<uuid>` are called (per path),
/// then the `Content-Security-Policy` header equals the string of `docs/p0/08` section 11 (one
/// header, no other value). The assets carry it too (2.3). The document is read: the string typed
/// here must be the one in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t5a12_the_csp_header_equals_the_string_of_the_security_document() {
    let doc = std::fs::read_to_string(repo_file("docs/p0/08-security-sandbox.md"))
        .expect("docs/p0/08-security-sandbox.md");
    assert!(
        doc.contains(&format!("`Content-Security-Policy: {CSP}`")),
        "docs/p0/08 section 11 no longer holds the CSP string of this test"
    );
    let (_db, server) = static_server(Some(&fixture_dir())).await;
    let c = server.client();
    for path in ["/", CLIENT_ROUTE, HASHED_ASSET, "/assets/readme.txt"] {
        let r = c.get(path).send().await;
        assert_eq!(status(&r), 200, "GET {path}");
        assert_eq!(
            header_values(&r, "content-security-policy"),
            vec![CSP.to_string()],
            "GET {path}"
        );
    }
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 5A-13
// ---------------------------------------------------------------------------------------------

/// 5A-13: Given the same setup, when `GET /` is called, then the answer carries
/// `X-Content-Type-Options: nosniff`. Also the rest of the header list of 2.3 (T-W11): the referrer
/// policy, `no-cache` for the index and the unhashed asset, `immutable` for the hashed asset, and the
/// content types by extension.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t5a13_static_answers_carry_nosniff_and_the_cache_and_type_rules() {
    let (_db, server) = static_server(Some(&fixture_dir())).await;
    let c = server.client();
    for (path, ctype, cache, marker) in [
        ("/", "text/html; charset=utf-8", "no-cache", INDEX_MARKER),
        (
            HASHED_ASSET,
            "text/javascript; charset=utf-8",
            "public, max-age=31536000, immutable",
            ASSET_MARKER,
        ),
        (
            "/assets/readme.txt",
            "text/plain; charset=utf-8",
            "no-cache",
            README_MARKER,
        ),
    ] {
        let r = c.get(path).send().await;
        assert_eq!(status(&r), 200, "GET {path}");
        assert_eq!(
            header_values(&r, "x-content-type-options"),
            vec!["nosniff".to_string()],
            "GET {path}"
        );
        assert_eq!(
            header_values(&r, "referrer-policy"),
            vec!["no-referrer".to_string()],
            "GET {path}"
        );
        assert_eq!(content_type(&r), ctype, "GET {path}");
        assert_eq!(
            header_values(&r, "cache-control"),
            vec![cache.to_string()],
            "GET {path}"
        );
        assert!(r.text().contains(marker), "GET {path}: wrong body");
    }
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 5A-14
// ---------------------------------------------------------------------------------------------

/// 5A-14: Given the web directory configured, when `GET /` and `GET /assets/<file>` are called with a
/// `Host` that is not accepted (per path), then the answer is 421 (the `Host` rule wraps the static
/// fallback, 3A-07). The 421 is the JSON error, not a page, and holds no static header. Accepted
/// hosts are the control.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t5a14_a_host_that_is_not_accepted_gets_421_on_static_paths() {
    let (_db, server) = static_server(Some(&fixture_dir())).await;
    let port = server.port();
    let c = server.client();
    for host in [
        "evil.example".to_string(),
        format!("evil.example:{port}"),
        "127.0.0.1".to_string(),
        format!("127.0.0.1:{}", port.wrapping_add(1)),
        "wb.test".to_string(),
    ] {
        for path in ["/", HASHED_ASSET] {
            let r = c.get(path).header("host", &host).send().await;
            assert_eq!(status(&r), 421, "GET {path} with Host {host}: {}", r.text());
            assert!(
                !r.text().contains(INDEX_MARKER) && !r.text().contains(ASSET_MARKER),
                "GET {path} with Host {host}: the body is a file"
            );
            assert!(
                r.headers.get("content-security-policy").is_none(),
                "GET {path} with Host {host}: a 421 is not a static answer"
            );
        }
    }
    for path in ["/", HASHED_ASSET] {
        let r = c.get(path).send().await;
        assert_eq!(status(&r), 200, "control: GET {path} with the right Host");
    }
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 5A-15
// ---------------------------------------------------------------------------------------------

/// 5A-15: Given the web directory configured, when `GET /api/v1/does-not-exist` and
/// `GET /assets/missing.js` are called (per path), then the answer is 404 and the body of the first is
/// the JSON `ErrorResponse`, not `index.html`. More cases of the same rule: the `/api` prefix itself,
/// a planned route, the metrics route with no token configured (a mounted route that answers 404, and
/// must not fall through to the index), and a method other than GET and HEAD on a static path.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t5a15_api_paths_and_missing_assets_answer_the_json_404_and_never_the_index() {
    let (_db, server) = static_server(Some(&fixture_dir())).await;
    let c = server.client();
    // The control: the build is served on this server, so the 404s below are the rule at work and
    // not a server that serves nothing.
    let r = c.get("/").send().await;
    assert_eq!(status(&r), 200, "control: GET /");
    assert!(
        r.text().contains(INDEX_MARKER),
        "control: GET / is not the index"
    );
    for path in [
        "/api/v1/does-not-exist",
        "/api",
        "/api/",
        "/api/v1",
        "/api/v1/nodes",
        "/assets/missing.js",
        "/assets/",
        "/assets/sub/app.js",
        "/metrics",
    ] {
        let r = c.get(path).send().await;
        assert_json_404(&r, &format!("GET {path}"));
        let r = c.request("HEAD", path).send().await;
        assert_eq!(status(&r), 404, "HEAD {path}");
        assert!(r.body.is_empty(), "HEAD {path}: the body must be empty");
    }
    for (method, path) in [
        ("POST", "/"),
        ("PUT", CLIENT_ROUTE),
        ("DELETE", HASHED_ASSET),
        ("PATCH", "/"),
    ] {
        let r = c.request(method, path).send().await;
        assert_json_404(&r, &format!("{method} {path}"));
    }
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 5A-16
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Row {
    method: String,
    path: String,
    label: String,
}

impl Row {
    fn key(&self) -> (String, String) {
        (self.method.clone(), self.path.clone())
    }

    /// The URL of the row with every `{param}` replaced by an id that exists nowhere.
    fn url(&self) -> String {
        self.path
            .split('/')
            .map(|seg| {
                if seg.starts_with('{') {
                    UNKNOWN_ID
                } else {
                    seg
                }
            })
            .collect::<Vec<_>>()
            .join("/")
    }

    /// Public rows and the metrics row answer without a session by design.
    fn needs_session(&self) -> bool {
        self.label != "public" && self.label != "metrics.bearer"
    }
}

/// `ROUTES`, from the committed OpenAPI document (as `b_routes.rs` does).
fn routes() -> Vec<Row> {
    let text = std::fs::read_to_string(repo_file("crates/wb-server/openapi.json"))
        .expect("crates/wb-server/openapi.json");
    let doc: Value = serde_json::from_str(&text).expect("openapi.json is JSON");
    let mut rows = Vec::new();
    for (path, ops) in doc["paths"].as_object().expect("paths") {
        for (method, op) in ops.as_object().expect("operations") {
            let label = op["x-permission"]
                .as_str()
                .unwrap_or_else(|| panic!("{method} {path}: no x-permission label"))
                .to_string();
            rows.push(Row {
                method: method.to_uppercase(),
                path: path.clone(),
                label,
            });
        }
    }
    rows.sort();
    rows
}

fn planned_keys() -> BTreeSet<(String, String)> {
    let text = std::fs::read_to_string(repo_file("crates/wb-server/src/api/planned-routes.txt"))
        .expect("planned-routes.txt");
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (m, p) = l
                .split_once(' ')
                .unwrap_or_else(|| panic!("bad planned line: {l}"));
            (m.to_string(), p.to_string())
        })
        .collect()
}

async fn call(c: &Client, row: &Row) -> Response {
    c.request(&row.method, &row.url()).send().await
}

/// 5A-16: Given the static handler mounted, when the route-table sweeps of `t3b24`, `t3b26` and
/// `t3b27` run, then they pass. Here they run again with `WB_WEB_DIR` set (the originals run in
/// `b_routes.rs`, unchanged, with it unset):
/// - every mounted route that needs a session answers 401 with no cookie and with a garbage cookie
///   (the static fallback does not swallow it, 3B-26);
/// - every planned route answers the JSON 404 `not_found`, with and without a session, and never the
///   index (3B-27);
/// - the rows that answer 404 without a session are exactly the planned list, and the public rows
///   and the metrics row are mounted (3B-24, black-box form).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t5a16_the_route_table_sweeps_hold_with_the_web_dir_set() {
    let w = world_with(|o| {
        o.metrics_token(METRICS_TOKEN)
            .env("WB_WEB_DIR", dir_text(&fixture_dir()))
    })
    .await;
    // The web build is really served on this server (the sweep is not vacuous).
    let index = w.server.client().get("/").send().await;
    assert_eq!(status(&index), 200, "GET /");
    assert!(
        index.text().contains(INDEX_MARKER),
        "GET / is not the index"
    );

    let rows = routes();
    assert_eq!(rows.len(), 67, "rows in the committed table");
    let planned = planned_keys();
    assert_eq!(planned.len(), 38, "planned rows after part B");
    for key in &planned {
        assert!(
            rows.iter().any(|r| &r.key() == key),
            "planned row {key:?} is not a row of the table"
        );
    }
    let nobody = w.server.client();
    let garbage = w.server.client();
    garbage.set_session(Some("not-a-session-value"));

    let (mut swept, mut answered_404) = (BTreeSet::new(), BTreeSet::new());
    for row in &rows {
        let is_planned = planned.contains(&row.key());
        if is_planned {
            for (who, r) in [
                ("no session", call(&nobody, row).await),
                ("admin session", call(&w.admin, row).await),
            ] {
                assert_json_404(
                    &r,
                    &format!("planned {} {} with {who}", row.method, row.path),
                );
            }
            answered_404.insert(row.key());
        } else if row.needs_session() {
            for (who, c) in [("no cookie", &nobody), ("garbage cookie", &garbage)] {
                let r = call(c, row).await;
                assert_eq!(
                    status(&r),
                    401,
                    "{} {} with {who}: {}",
                    row.method,
                    row.path,
                    r.text()
                );
                assert_eq!(
                    error_of(&r),
                    ("auth.unauthenticated".to_string(), None),
                    "{} {} with {who}",
                    row.method,
                    row.path
                );
                assert!(
                    r.headers.get("content-security-policy").is_none(),
                    "{} {}: a 401 is not a static answer",
                    row.method,
                    row.path
                );
            }
            swept.insert(row.key());
        } else {
            let r = call(&nobody, row).await;
            assert_ne!(
                status(&r),
                404,
                "{} {} ({}) is not mounted: {}",
                row.method,
                row.path,
                row.label,
                r.text()
            );
            assert!(
                !r.text().contains(INDEX_MARKER),
                "{} {}: the index answered a mounted route",
                row.method,
                row.path
            );
        }
    }
    assert_eq!(
        answered_404, planned,
        "rows that answer 404 vs the planned list"
    );
    assert_eq!(rows.len() - planned.len(), 29, "mounted rows after part B");
    assert!(swept.len() >= 25, "only {} session rows swept", swept.len());
    let r = nobody.get("/metrics").send().await;
    assert_eq!(
        status(&r),
        401,
        "GET /metrics without a token: {}",
        r.text()
    );
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 5A-17
// ---------------------------------------------------------------------------------------------

/// 5A-17: Given the web directory configured, when `GET /assets/../../Cargo.toml`,
/// `GET /assets/%2e%2e/%2e%2e/Cargo.toml` and `GET /assets/..%2f..%2fCargo.toml` are called over a raw
/// socket (per case), then the answer is 404 or 400 and no file outside the directory is returned.
/// The directory is a copy of the fixture with two canary files: `<tmp>/x/Cargo.toml` (outside) and
/// `<tmp>/x/web/Cargo.toml` (inside, not under `assets/`). The raw helper is proved by a control GET
/// that must answer the real asset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t5a17_traversal_paths_never_return_a_file_outside_the_directory() {
    const OUTSIDE: &str = "canary-outside-the-web-dir-4be19a";
    const INSIDE: &str = "canary-inside-the-web-dir-90c2f7";
    let tmp = Tmp::new();
    let web = build_copy(&tmp, "x/web");
    std::fs::write(tmp.join("x/Cargo.toml"), OUTSIDE).unwrap();
    std::fs::write(web.join("Cargo.toml"), INSIDE).unwrap();
    std::fs::write(tmp.join("x/passwd"), OUTSIDE).unwrap();
    let (_db, server) = static_server(Some(&web)).await;
    let port = server.port();

    let (code, body) = raw_get(port, HASHED_ASSET);
    assert_eq!(code, 200, "control: the raw socket reaches the asset");
    assert!(String::from_utf8_lossy(&body).contains(ASSET_MARKER));

    for path in [
        "/assets/../../Cargo.toml",
        "/assets/%2e%2e/%2e%2e/Cargo.toml",
        "/assets/..%2f..%2fCargo.toml",
        // the same forms, one level up and in other spellings
        "/assets/../Cargo.toml",
        "/assets/%2e%2e/Cargo.toml",
        "/assets/%2E%2E/%2E%2E/Cargo.toml",
        "/assets/..%2F..%2FCargo.toml",
        "/assets/%2e%2e%2f%2e%2e%2fCargo.toml",
        "/assets/..%5c..%5cCargo.toml",
        "/assets/%252e%252e/%252e%252e/Cargo.toml",
        "/assets/....//....//Cargo.toml",
        "/assets/../../passwd",
        "/assets/..;/..;/Cargo.toml",
    ] {
        let (code, body) = raw_get(port, path);
        let text = String::from_utf8_lossy(&body);
        assert!(
            code == 404 || code == 400,
            "GET {path}: answered {code}, wanted 404 or 400: {text}"
        );
        assert!(
            !text.contains(OUTSIDE) && !text.contains(INSIDE),
            "GET {path}: a file outside assets/ was returned"
        );
        assert!(
            !text.contains(INDEX_MARKER),
            "GET {path}: a traversal path must not fall back to the index"
        );
    }
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 5A-18
// ---------------------------------------------------------------------------------------------

/// 5A-18: Given `WB_WEB_DIR` unset, when `GET /` is called, then the answer is 404 with the JSON error
/// body as before. Also a client route and an asset path. This test passes on the binary from before
/// the change as well: it is the regression guard (the 3A and 3B suites are the rest of it).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t5a18_without_a_web_dir_every_unknown_path_is_still_the_json_404() {
    let (_db, server) = static_server(None).await;
    let c = server.client();
    for path in ["/", CLIENT_ROUTE, HASHED_ASSET, "/assets", "/index.html"] {
        let r = c.get(path).send().await;
        assert_json_404(&r, &format!("GET {path}"));
    }
    let r = c.get("/healthz").send().await;
    assert_eq!(status(&r), 200, "the API still answers");
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 5A-19
// ---------------------------------------------------------------------------------------------

fn write_file(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// A file of `len` bytes that takes no disk (a sparse file); the size check reads only the metadata.
fn sparse_file(path: &Path, len: u64) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let f = std::fs::File::create(path).unwrap();
    f.set_len(len).unwrap();
}

fn mkfifo(path: &Path) {
    let status = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .expect("mkfifo runs");
    assert!(status.success(), "mkfifo {}", path.display());
}

/// One refused start. `serve` runs on a database with no schema, so only a refusal that comes before
/// the database is opened can name `WB_WEB_DIR`.
async fn assert_refused(db: &TestDb, web_dir: &str, case: &str, wanted: &str) {
    let opts = ServerOpts::for_db(db)
        .no_migrate()
        .env("WB_WEB_DIR", web_dir);
    let out = serve_once(&opts).await;
    let text = output_text(&out);
    assert!(
        !out.status.success() && out.status.code() == Some(1),
        "{case}: serve must exit 1, got {:?}: {text}",
        out.status
    );
    assert!(
        text.contains("WB_WEB_DIR"),
        "{case}: the error must name WB_WEB_DIR, got: {text}"
    );
    assert!(
        text.contains(wanted),
        "{case}: the error must hold `{wanted}`, got: {text}"
    );
    assert!(
        !text.to_lowercase().contains("schema"),
        "{case}: the database was opened before the refusal: {text}"
    );
    assert!(
        !has_startup_line(&text),
        "{case}: serve logged a startup line, so it had bound a listener: {text}"
    );
}

/// 5A-19: Given `WB_WEB_DIR` names a directory with no `index.html` (or a path that does not exist),
/// when `wb-server serve` starts, then it exits non-zero before it binds a listener and its error
/// names the variable. The other refusals of 2.3 are cases of the same rule: an `index.html` that is a
/// directory, a symlink or over 1 MiB; in `assets/` a symlink, a subdirectory, a FIFO, a name outside
/// the pattern (a space, a dotfile), an extension not served (`.map`, `.html`), more than 2000 files,
/// more than 64 MiB together; `assets` itself a symlink. A relative and an empty value are refused by
/// the configuration with its own text. The control: a good directory on the same database gets as far
/// as the schema.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t5a19_a_web_dir_that_cannot_load_refuses_the_start_before_the_database() {
    let db = TestDb::create().await;
    let tmp = Tmp::new();

    // The control: the fixture on a database with no schema is refused for the schema.
    let control = ServerOpts::for_db(&db)
        .no_migrate()
        .env("WB_WEB_DIR", dir_text(&fixture_dir()));
    let out = serve_once(&control).await;
    let text = output_text(&out);
    assert!(
        !out.status.success(),
        "control: no schema, serve must exit non-zero"
    );
    assert!(
        text.to_lowercase().contains("migrat") && !text.contains("WB_WEB_DIR"),
        "control: a good directory must pass the load and stop at the schema, got: {text}"
    );

    // The two cases of the criterion.
    let missing = tmp.join("does-not-exist");
    assert_refused(
        &db,
        dir_text(&missing),
        "path that does not exist",
        REFUSAL_TEXT,
    )
    .await;
    let empty = tmp.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    assert_refused(&db, dir_text(&empty), "no index.html", REFUSAL_TEXT).await;
    let file_as_dir = tmp.join("a-file");
    std::fs::write(&file_as_dir, "x").unwrap();
    assert_refused(
        &db,
        dir_text(&file_as_dir),
        "a file, not a directory",
        REFUSAL_TEXT,
    )
    .await;

    // Configuration refusals: the shape of the value.
    for (case, value) in [("relative path", "relative/dir"), ("empty value", "")] {
        assert_refused(
            &db,
            value,
            case,
            "WB_WEB_DIR: must be an absolute path to the web build (or unset)",
        )
        .await;
    }

    // index.html cases.
    let d = build_copy(&tmp, "index-dir");
    std::fs::remove_file(d.join("index.html")).unwrap();
    std::fs::create_dir(d.join("index.html")).unwrap();
    assert_refused(&db, dir_text(&d), "index.html is a directory", REFUSAL_TEXT).await;

    let d = build_copy(&tmp, "index-link");
    std::fs::remove_file(d.join("index.html")).unwrap();
    std::os::unix::fs::symlink(fixture_dir().join("index.html"), d.join("index.html")).unwrap();
    assert_refused(&db, dir_text(&d), "index.html is a symlink", REFUSAL_TEXT).await;

    let d = build_copy(&tmp, "index-big");
    sparse_file(&d.join("index.html"), (1 << 20) + 1);
    assert_refused(&db, dir_text(&d), "index.html over 1 MiB", REFUSAL_TEXT).await;

    // assets/ cases: each is the good build plus one bad entry.
    let d = build_copy(&tmp, "asset-link");
    std::os::unix::fs::symlink(fixture_dir().join("index.html"), d.join("assets/link.txt"))
        .unwrap();
    assert_refused(&db, dir_text(&d), "symlink in assets/", REFUSAL_TEXT).await;

    let d = build_copy(&tmp, "asset-dir");
    std::fs::create_dir(d.join("assets/sub")).unwrap();
    assert_refused(&db, dir_text(&d), "subdirectory in assets/", REFUSAL_TEXT).await;

    let d = build_copy(&tmp, "asset-fifo");
    mkfifo(&d.join("assets/pipe.txt"));
    assert_refused(&db, dir_text(&d), "FIFO in assets/", REFUSAL_TEXT).await;

    for (case, name) in [
        ("name with a space", "a b.js"),
        ("dotfile with an extension", ".hidden.js"),
        ("dotfile without one", ".DS_Store"),
        ("name with two dots in a row", "a..b.js"),
        (
            "name over 200 characters",
            &format!("{}.js", "a".repeat(200)),
        ),
        ("extension .map", "app-AbCd1234.js.map"),
        ("extension .html", "page.html"),
        ("no extension", "LICENSE"),
    ] {
        let d = build_copy(&tmp, &format!("asset-{}", sanitize_label(case)));
        write_file(&d.join("assets").join(name), b"x");
        assert_refused(&db, dir_text(&d), case, REFUSAL_TEXT).await;
    }

    let d = build_copy(&tmp, "assets-link");
    std::fs::rename(d.join("assets"), d.join("real-assets")).unwrap();
    std::os::unix::fs::symlink(d.join("real-assets"), d.join("assets")).unwrap();
    assert_refused(&db, dir_text(&d), "assets is a symlink", REFUSAL_TEXT).await;

    // Size limits: limit plus one is refused.
    let d = build_copy(&tmp, "assets-count");
    for i in 0..1999 {
        write_file(&d.join(format!("assets/f{i}.txt")), b"x");
    }
    // the build already holds two assets, so 2001 files in all: the limit plus one
    assert_refused(&db, dir_text(&d), "more than 2000 files", REFUSAL_TEXT).await;

    let d = build_copy(&tmp, "assets-bytes");
    sparse_file(&d.join("assets/big.js"), (64 << 20) + 1);
    assert_refused(
        &db,
        dir_text(&d),
        "assets over 64 MiB together",
        REFUSAL_TEXT,
    )
    .await;

    finish_commands(&ServerOpts::for_db(&db).no_migrate()).await;
}

fn sanitize_label(case: &str) -> String {
    support::server::sanitize(case)
}

/// The limits are inclusive: an `index.html` of exactly 1 MiB and exactly 2000 asset files load, and
/// the server answers them. (Limit plus one is refused in the test above.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t5a19_a_build_at_the_limits_loads_and_is_served() {
    let tmp = Tmp::new();
    let d = build_copy(&tmp, "at-limits");
    let mut big = b"<!doctype html><title>wb-big-index</title>".to_vec();
    big.resize(1 << 20, b' ');
    std::fs::write(d.join("index.html"), &big).unwrap();
    for i in 0..1998 {
        write_file(&d.join(format!("assets/f{i}.txt")), b"x");
    }
    // the build holds two assets of its own: 2000 files in all
    let (_db, server) = static_server(Some(&d)).await;
    let c = server.client();
    let r = c.get("/").send().await;
    assert_eq!(status(&r), 200);
    assert_eq!(r.body.len(), 1 << 20, "the whole index.html is served");
    let r = c.get("/assets/f1997.txt").send().await;
    assert_eq!(status(&r), 200);
    assert_eq!(r.text(), "x");
    let r = c.get(HASHED_ASSET).send().await;
    assert_eq!(status(&r), 200);
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 5A-69
// ---------------------------------------------------------------------------------------------

/// 5A-69: Given the web directory configured, when an API answer is read (a JSON 200 with and
/// without a session, a 401, a JSON 404, a 421 for a bad `Host`, a 201 and a 401 to a POST, and HEAD
/// of a JSON route), then it carries `Cache-Control: no-store` exactly once; static answers keep their
/// own value (`no-cache` for the index and an unhashed asset, `public, max-age=31536000, immutable`
/// for a hashed asset), on GET and on HEAD, and a static answer never carries `no-store`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t5a69_api_answers_are_no_store_and_static_answers_keep_their_cache_rule() {
    let w = world_with(|o| o.env("WB_WEB_DIR", dir_text(&fixture_dir()))).await;
    let anonymous = w.server.client();
    let no_store = vec!["no-store".to_string()];

    let me = w.admin.get(&format!("{API}/me")).send().await;
    let healthz = anonymous.get("/healthz").send().await;
    let no_session = anonymous.get(&format!("{API}/me")).send().await;
    let missing = anonymous.get(&format!("{API}/does-not-exist")).send().await;
    let bad_host = anonymous
        .get("/healthz")
        .header("host", "evil.example")
        .send()
        .await;
    let created = create_org(&w.admin, "t5a69-org").await;
    let bad_login = anonymous
        .request("POST", &format!("{API}/auth/login"))
        .json(
            &serde_json::json!({"email": "nobody@example.test", "password": "not-the-password-0"}),
        )
        .send()
        .await;
    let head_api = anonymous.request("HEAD", "/healthz").send().await;
    for (what, r, code) in [
        ("GET /me with a session", &me, 200),
        ("GET /healthz", &healthz, 200),
        ("GET /me without a session", &no_session, 401),
        ("GET an unknown API path", &missing, 404),
        ("GET /healthz with a bad Host", &bad_host, 421),
        ("POST /organizations", &created, 201),
        ("POST /auth/login, wrong password", &bad_login, 401),
        ("HEAD /healthz", &head_api, 200),
    ] {
        assert_eq!(status(r), code, "{what}: {}", r.text());
        assert_eq!(header_values(r, "cache-control"), no_store, "{what}");
    }

    for (path, cache) in [
        ("/", "no-cache"),
        (CLIENT_ROUTE, "no-cache"),
        ("/assets/readme.txt", "no-cache"),
        (HASHED_ASSET, "public, max-age=31536000, immutable"),
    ] {
        for method in ["GET", "HEAD"] {
            let r = anonymous.request(method, path).send().await;
            assert_eq!(status(&r), 200, "{method} {path}");
            assert_eq!(
                header_values(&r, "cache-control"),
                vec![cache.to_string()],
                "{method} {path}"
            );
        }
    }
    // A static answer that is a refusal at the edge: the missing asset is a JSON 404 (no-store).
    let r = anonymous.get("/assets/missing.js").send().await;
    assert_eq!(status(&r), 404);
    assert_eq!(
        header_values(&r, "cache-control"),
        no_store,
        "missing asset"
    );
    w.server.finish().await;
}
