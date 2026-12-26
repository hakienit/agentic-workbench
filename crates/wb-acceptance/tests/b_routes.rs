//! WB-003 part B, route table and error answers: 3B-24 (black-box form), 3B-26, 3B-27, 3B-29.
//!
//! `ROUTES` is parsed from the committed `crates/wb-server/openapi.json`, never from code. The planned
//! list is the committed `crates/wb-server/src/api/planned-routes.txt`. Not here, and why:
//! - 3B-25 (a scratch route with no table row makes the route-table test fail) is a test on mutated
//!   input inside `wb-server`; it has no black-box form (task file, section 4).
//! - 3B-24 proper (the mounted router lists exactly the implemented rows, one label each) is the
//!   unit test `mounted_and_planned_routes_are_exactly_the_route_table` in `api/mounts.rs`. The
//!   black-box form here proves the same through the running server: the document it serves equals
//!   the committed one, each operation carries one label, and the rows that answer like a mounted
//!   route are exactly the rows outside the planned list.
//!
//! Guard against a vacuous pass: a test built only from "table minus planned list" is green on a
//! server that mounts nothing of part B, so the 16 part B rows and the size of the planned list
//! (28 since WB-011 part A mounted the four agent routes; 32 before) are asserted by name.

mod a_common;
mod b_common;
mod support;

use std::collections::BTreeSet;
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use b_common::*;
use serde_json::{Value, json};
use support::db::TestDb;
use support::{Client, Response, Server, ServerOpts};

/// 68 rows of the table, 40 mounted: 13 of WB-003 part A, 16 of part B, the 6 node routes of
/// WB-008 (docs/specs/WB-008-tasks.md 2.8) `setNodeRootfulRuntime` (WB-012 3.4) and the
/// 4 agent routes of WB-011 part A.
const MAX_PLANNED: usize = 28;
const ROWS: usize = 68;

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

fn openapi_doc() -> Value {
    let text = std::fs::read_to_string(repo_file("crates/wb-server/openapi.json"))
        .unwrap_or_else(|e| panic!("cannot read crates/wb-server/openapi.json: {e}"));
    serde_json::from_str(&text).expect("openapi.json is JSON")
}

/// `ROUTES`, from the committed OpenAPI document. A row has exactly one `x-permission` label.
fn routes() -> Vec<Row> {
    let doc = openapi_doc();
    let mut rows = Vec::new();
    for (path, ops) in doc["paths"].as_object().expect("paths") {
        for (method, op) in ops.as_object().expect("operations") {
            let label = op["x-permission"]
                .as_str()
                .unwrap_or_else(|| panic!("{method} {path}: no x-permission label"))
                .to_string();
            assert!(!label.is_empty(), "{method} {path}: empty label");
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

/// The committed planned list: `METHOD /path` per line; blank and `#` lines are skipped.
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

/// The 16 rows part B mounts (contract 2.14), as `(method, path)` of the table.
fn part_b_keys() -> Vec<(String, String)> {
    let mut keys: Vec<(&str, String)> = vec![
        ("GET", "/api/v1/organizations".into()),
        ("POST", "/api/v1/organizations".into()),
        ("GET", "/api/v1/organizations/{orgId}/workspaces".into()),
        ("POST", "/api/v1/organizations/{orgId}/workspaces".into()),
        ("GET", "/api/v1/workspaces/{wsId}/projects".into()),
        ("POST", "/api/v1/workspaces/{wsId}/projects".into()),
        ("GET", "/api/v1/projects/{projectId}".into()),
    ];
    for scope in ["organizations", "workspaces", "projects"] {
        keys.push(("GET", format!("/api/v1/{scope}/{{id}}/members")));
        keys.push(("PUT", format!("/api/v1/{scope}/{{id}}/members/{{userId}}")));
        keys.push((
            "DELETE",
            format!("/api/v1/{scope}/{{id}}/members/{{userId}}"),
        ));
    }
    assert_eq!(keys.len(), 16);
    keys.into_iter().map(|(m, p)| (m.to_string(), p)).collect()
}

async fn call(c: &Client, row: &Row) -> Response {
    c.request(&row.method, &row.url()).send().await
}

/// A server for the sweeps: the metrics token is set, so `GET /metrics` is 401 and not the 404 of
/// "no token configured" (which would look like a planned row).
async fn sweep_world() -> World {
    world_with(|o| o.metrics_token(METRICS_TOKEN)).await
}

// ---------------------------------------------------------------------------------------------
// 3B-24 (black-box form)
// ---------------------------------------------------------------------------------------------

/// 3B-24, black-box form: the server serves the committed document, each operation carries exactly
/// one rule label, and the rows that answer like a mounted route (anything but 404, without a
/// session) are exactly the rows outside the planned list, with all 16 part B rows among them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b24_the_served_table_and_the_mounted_set_match_the_committed_files() {
    let w = sweep_world().await;
    let rows = routes();
    assert_eq!(rows.len(), ROWS, "rows in the committed table");
    let keys: BTreeSet<_> = rows.iter().map(Row::key).collect();
    assert_eq!(keys.len(), ROWS, "a (method, path) is listed twice");

    // The document served equals the committed one.
    let r = get(&w.admin, &format!("{API}/openapi.json")).await;
    assert_eq!(status(&r), 200, "GET /openapi.json: {}", r.text());
    assert_eq!(
        r.json(),
        openapi_doc(),
        "the served document differs from the committed one"
    );

    let planned = planned_keys();
    assert!(
        planned.len() <= MAX_PLANNED,
        "the planned list grew: {} rows, at most {MAX_PLANNED}",
        planned.len()
    );
    for key in &planned {
        assert!(
            keys.contains(key),
            "planned row {key:?} is not a row of the table"
        );
    }
    for key in part_b_keys() {
        assert!(
            keys.contains(&key),
            "part B row {key:?} is missing from the table"
        );
        assert!(
            !planned.contains(&key),
            "part B row {key:?} is still in planned-routes.txt"
        );
    }

    // Probe every row without a session. Public rows and the metrics row are mounted by design;
    // every other row answers 401 when mounted and 404 when planned.
    let nobody = w.server.client();
    let mut probed_planned = BTreeSet::new();
    for row in &rows {
        let r = call(&nobody, row).await;
        if row.needs_session() {
            match status(&r) {
                401 => {}
                404 => {
                    probed_planned.insert(row.key());
                }
                other => panic!(
                    "{} {}: unexpected {other} without a session: {}",
                    row.method,
                    row.path,
                    r.text()
                ),
            }
        } else {
            assert_ne!(
                status(&r),
                404,
                "{} {} ({}) is not mounted: {}",
                row.method,
                row.path,
                row.label,
                r.text()
            );
        }
    }
    assert_eq!(
        probed_planned, planned,
        "the rows that answer 404 without a session differ from planned-routes.txt"
    );
    assert_eq!(rows.len() - planned.len(), 40, "mounted rows");
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-26
// ---------------------------------------------------------------------------------------------

/// 3B-26: Given no session, when every mounted route whose label is not `public` or `metrics.bearer`
/// is called (per route), then the answer is 401. Mounted means outside the planned list. A garbage
/// cookie is the same as no cookie. The 16 part B rows are named, so the test fails on a server
/// that has not mounted them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b26_every_mounted_route_that_needs_a_session_answers_401_without_one() {
    let w = sweep_world().await;
    let planned = planned_keys();
    let part_b: BTreeSet<_> = part_b_keys().into_iter().collect();
    let nobody = w.server.client();
    let garbage = w.server.client();
    garbage.set_session(Some("not-a-session-value"));

    let mut checked = BTreeSet::new();
    for row in routes() {
        if planned.contains(&row.key()) || !row.needs_session() {
            continue;
        }
        for (who, c) in [("no cookie", &nobody), ("garbage cookie", &garbage)] {
            let r = call(c, &row).await;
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
        }
        checked.insert(row.key());
    }
    for key in &part_b {
        assert!(
            checked.contains(key),
            "part B row {key:?} was not swept: it is not mounted"
        );
    }
    // 13 rows of part A that need a session or are public: 9 need one; plus the 16 of part B.
    assert!(checked.len() >= 25, "only {} rows swept", checked.len());

    // The metrics row: 401 without the bearer token, never 404 once a token is configured.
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
// 3B-27
// ---------------------------------------------------------------------------------------------

/// 3B-27: Given the 66 routes of C5 (68 with `POST /me/password` and `setNodeRootfulRuntime`), when the not-yet-implemented ones
/// are called (T-4), then they answer 404, and the set of rows without a mounted route equals the
/// committed list `planned-routes.txt`, which can only shrink. Each planned row is called with and
/// without a session: a signed-in caller gets the 404 as well, so the session layer does not turn a
/// planned row into 401 or 403 (contract 2.10 step 6).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b27_planned_routes_answer_404_and_the_planned_list_is_the_unmounted_set() {
    let w = sweep_world().await;
    let rows = routes();
    let planned = planned_keys();
    assert!(
        planned.len() <= MAX_PLANNED,
        "the planned list grew: {} rows, at most {MAX_PLANNED}",
        planned.len()
    );
    assert_eq!(
        planned.len(),
        rows.len() - 40,
        "after part B the planned list holds the {} rows that are not mounted",
        rows.len() - 40
    );
    let nobody = w.server.client();

    let mut unmounted = BTreeSet::new();
    for row in &rows {
        let anonymous = call(&nobody, row).await;
        if planned.contains(&row.key()) {
            for (who, r) in [
                ("no session", anonymous),
                ("admin session", call(&w.admin, row).await),
            ] {
                assert_eq!(
                    status(&r),
                    404,
                    "planned {} {} with {who}: {}",
                    row.method,
                    row.path,
                    r.text()
                );
                assert_eq!(
                    error_of(&r),
                    ("not_found".to_string(), None),
                    "{} {}",
                    row.method,
                    row.path
                );
            }
        } else if row.needs_session() && status(&anonymous) == 404 {
            unmounted.insert(row.key());
        }
    }
    assert!(
        unmounted.is_empty(),
        "rows that are not in planned-routes.txt but are not mounted: {unmounted:?}"
    );
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-29
// ---------------------------------------------------------------------------------------------

/// Checks the answer against the C5 `ErrorResponse` of the committed document: `error` object with
/// the required `code` and `message` strings, `field` a string when present, no other key, a JSON
/// content type, and a UUID in `X-Request-Id`. Returns `(code, field, request id)`.
fn check_error(r: &Response, doc: &Value, what: &str) -> (String, Option<String>, String) {
    let schemas = &doc["components"]["schemas"];
    let response_schema = &schemas["ErrorResponse"];
    let body_schema = &schemas["ErrorBody"];
    let ct = r.header("content-type").unwrap_or("");
    assert!(
        ct.starts_with("application/json"),
        "{what}: content-type is `{ct}`"
    );
    let id = r
        .header("x-request-id")
        .unwrap_or_else(|| panic!("{what}: no X-Request-Id header"));
    assert!(is_uuid(id), "{what}: X-Request-Id is not a UUID: {id}");

    let body = r.json();
    let top = body
        .as_object()
        .unwrap_or_else(|| panic!("{what}: body is not an object"));
    for key in response_schema["required"].as_array().unwrap() {
        assert!(
            top.contains_key(key.as_str().unwrap()),
            "{what}: body lacks `{key}`: {body}"
        );
    }
    assert_eq!(top.len(), 1, "{what}: extra top-level keys: {body}");
    let error = top["error"]
        .as_object()
        .unwrap_or_else(|| panic!("{what}: `error` is not an object"));
    for key in body_schema["required"].as_array().unwrap() {
        assert!(
            error.contains_key(key.as_str().unwrap()),
            "{what}: error lacks `{key}`: {body}"
        );
    }
    let allowed = body_schema["properties"].as_object().unwrap();
    for (key, value) in error {
        assert!(
            allowed.contains_key(key),
            "{what}: unknown error key `{key}`: {body}"
        );
        assert!(value.is_string(), "{what}: `{key}` is not a string: {body}");
    }
    let code = error["code"].as_str().unwrap().to_string();
    assert!(
        !code.is_empty() && !error["message"].as_str().unwrap().is_empty(),
        "{what}: empty code or message"
    );
    (
        code,
        error.get("field").map(|f| f.as_str().unwrap().to_string()),
        id.to_string(),
    )
}

/// (what, response, status, code, field, a request value the message must not repeat).
type ErrorCase<'a> = (&'a str, Response, u16, &'a str, Option<&'a str>, &'a str);

/// 3B-29: Given any 4xx or 5xx answer of Part A or B (per status code), when its body and headers are
/// read, then the body is `{"error":{"code","message"}}` with `field` only when a field is at fault,
/// validates against the C5 `ErrorResponse`, and `X-Request-Id` holds a UUID. This test covers 400,
/// 401, 403 (two codes), 404 (six ways), 409 (two codes), 413, 415 and 421; 429, 500 and 503 need
/// their own server and follow below. Messages are fixed text: none carries a value of the request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b29_error_bodies_and_request_ids_for_each_status() {
    let w = world().await;
    let doc = openapi_doc();
    let org = mk_org(&w.admin, "errors-org").await;
    let (_plain, plain_client) = w.user("plain").await;
    let nobody = w.server.client();

    // (what, response, status, code, field, a request value the message must not repeat)
    seed(&w.server, "wrong login password", "wrong-password-value");
    let mut cases: Vec<ErrorCase> = Vec::new();
    let org_path = format!("{API}/organizations");
    cases.push((
        "400 bad slug",
        send(
            &w.admin,
            "POST",
            &org_path,
            Some(json!({"slug": "BAD-SLUG-VALUE", "name": "X"})),
        )
        .await,
        400,
        "input.invalid",
        Some("slug"),
        "BAD-SLUG-VALUE",
    ));
    cases.push((
        "400 not JSON",
        w.admin
            .request("POST", &org_path)
            .header("content-type", "application/json")
            .body(b"{oops")
            .send()
            .await,
        400,
        "input.invalid",
        None,
        "oops",
    ));
    cases.push((
        "400 bad limit",
        get(&w.admin, &format!("{org_path}?limit=0")).await,
        400,
        "input.invalid",
        Some("limit"),
        "",
    ));
    cases.push((
        "401 no session",
        get(&nobody, &format!("{API}/me")).await,
        401,
        "auth.unauthenticated",
        None,
        "",
    ));
    cases.push((
        "401 wrong password",
        nobody
            .request("POST", &format!("{API}/auth/login"))
            .json(&json!({"email": ADMIN_EMAIL, "password": "wrong-password-value"}))
            .send()
            .await,
        401,
        "auth.unauthenticated",
        None,
        "wrong-password-value",
    ));
    cases.push((
        "403 forbidden",
        create_org(&plain_client, "forbidden-slug").await,
        403,
        "auth.forbidden",
        None,
        "forbidden-slug",
    ));
    cases.push((
        "403 origin",
        w.admin
            .request("POST", &org_path)
            .header("origin", "https://evil.example")
            .json(&json!({"slug": "origin-slug", "name": "X"}))
            .send()
            .await,
        403,
        "request.origin_mismatch",
        None,
        "evil.example",
    ));
    cases.push((
        "404 unknown project",
        get(&w.admin, &format!("{API}/projects/{UNKNOWN_ID}")).await,
        404,
        "not_found",
        None,
        UNKNOWN_ID,
    ));
    cases.push((
        "404 id that is not a UUID",
        get(&w.admin, &format!("{API}/projects/not-a-uuid-value")).await,
        404,
        "not_found",
        None,
        "not-a-uuid-value",
    ));
    cases.push((
        "404 unmounted path",
        get(&w.admin, &format!("{API}/no-such-route-value")).await,
        404,
        "not_found",
        None,
        "no-such-route-value",
    ));
    cases.push((
        "404 planned route",
        get(&w.admin, &format!("{API}/approvals")).await,
        404,
        "not_found",
        None,
        "",
    ));
    cases.push((
        "404 method not mounted",
        send(&w.admin, "DELETE", &format!("{API}/me"), None).await,
        404,
        "not_found",
        None,
        "",
    ));
    cases.push((
        "404 unknown user",
        put_member(&w.admin, "organizations", &org, UNKNOWN_ID, "viewer").await,
        404,
        "not_found",
        Some("userId"),
        UNKNOWN_ID,
    ));
    cases.push((
        "409 duplicate slug",
        create_org(&w.admin, "errors-org").await,
        409,
        "conflict.duplicate",
        Some("slug"),
        "",
    ));
    cases.push((
        "409 last admin",
        delete_member(&w.admin, "organizations", &org, &w.admin_id).await,
        409,
        "conflict.last_admin",
        None,
        &w.admin_id,
    ));
    let big = vec![b' '; 65537];
    cases.push((
        "413",
        w.admin
            .request("POST", &org_path)
            .header("content-type", "application/json")
            .body(&big)
            .send()
            .await,
        413,
        "request.too_large",
        None,
        "",
    ));
    cases.push((
        "415",
        w.admin
            .request("POST", &org_path)
            .header("content-type", "text/plain")
            .body(b"{}")
            .send()
            .await,
        415,
        "request.unsupported_media_type",
        None,
        "text/plain",
    ));
    cases.push((
        "421",
        nobody
            .get("/healthz")
            .header("host", "evil-host.example")
            .send()
            .await,
        421,
        "request.misdirected",
        None,
        "evil-host",
    ));

    let mut ids = BTreeSet::new();
    let mut statuses = BTreeSet::new();
    for (what, r, expected_status, code, field, leak) in &cases {
        assert_eq!(status(r), *expected_status, "{what}: {}", r.text());
        let (got_code, got_field, id) = check_error(r, &doc, what);
        assert_eq!(&got_code, code, "{what}: code");
        assert_eq!(
            got_field.as_deref(),
            *field,
            "{what}: field only when a field is at fault"
        );
        if !leak.is_empty() {
            assert!(
                !r.text().contains(leak),
                "{what}: the body repeats a request value: {}",
                r.text()
            );
        }
        assert!(
            ids.insert(id),
            "{what}: X-Request-Id repeats an earlier one"
        );
        statuses.insert(*expected_status);
    }
    assert_eq!(
        statuses.into_iter().collect::<Vec<_>>(),
        vec![400, 401, 403, 404, 409, 413, 415, 421]
    );
    w.server.finish().await;
}

/// 3B-29, status 429: a throttled login. The body and `X-Request-Id` are as above, and the
/// `Retry-After` header is a number of seconds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b29_429_error_body_request_id_and_retry_after() {
    let (_db, server) = admin_server(|o| o.env("WB_LOGIN_FAIL_LIMIT", "1")).await;
    let doc = openapi_doc();
    let c = server.client();
    let r = login(&server, &c, ADMIN_EMAIL, "wrong-password-one").await;
    assert_eq!(status(&r), 401, "the first failure: {}", r.text());
    let r = login(&server, &c, ADMIN_EMAIL, ADMIN_PW).await;
    assert_eq!(
        status(&r),
        429,
        "the next attempt is throttled: {}",
        r.text()
    );
    let (code, field, _) = check_error(&r, &doc, "429");
    assert_eq!((code.as_str(), field), ("rate.limited", None));
    let retry: u64 = r
        .header("retry-after")
        .unwrap_or_else(|| panic!("429 without Retry-After"))
        .parse()
        .expect("Retry-After is a number of seconds");
    assert!(retry >= 1, "Retry-After: {retry}");
    server.finish().await;
}

/// 3B-29, status 500: needs the `failpoints` build (see `b_common/mod.rs`). `store.audit_fail` makes
/// the audit append of a login fail, so the login answers 500 with the fixed body. The first server
/// writes the start-up audit record, so the armed one, on the same database, writes none and starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b29_500_error_body_and_request_id() {
    let (db, first) = admin_server(|o| o).await;
    first.finish().await;
    let doc = openapi_doc();
    let armed = Server::start(ServerOpts::for_db(&db).failpoints("store.audit_fail")).await;
    let r = login(&armed, &armed.client(), ADMIN_EMAIL, ADMIN_PW).await;
    assert_ne!(
        status(&r),
        200,
        "login succeeded, so the failpoint is not armed: the binary is not a `--features failpoints` \
         build. Build it with `cargo build -p wb-server --features failpoints --target-dir \
         target/wb-acceptance` and set WB_SERVER_BIN"
    );
    assert_eq!(status(&r), 500, "{}", r.text());
    let (code, field, _) = check_error(&r, &doc, "500");
    assert_eq!((code.as_str(), field), ("internal.error", None));
    let text = r.text().to_lowercase();
    for detail in ["audit_fail", "failpoint", "sqlstate", "postgres"] {
        assert!(
            !text.contains(detail),
            "the 500 body gives detail `{detail}`: {text}"
        );
    }
    armed.finish().await;
}

// The 503 case: the shared cluster behind a TCP forwarder that "stops Postgres" (as in
// `a_postgres_down.rs`; that file cannot be imported). No cluster is started or stopped.

struct Proxy {
    port: u16,
    stop: Arc<AtomicBool>,
    conns: Arc<Mutex<Vec<TcpStream>>>,
    accept: Option<std::thread::JoinHandle<()>>,
}

impl Proxy {
    fn start(upstream: SocketAddr) -> Proxy {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free loopback port");
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let conns: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
        let (stop2, conns2) = (Arc::clone(&stop), Arc::clone(&conns));
        let accept = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop2.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(client) = incoming else { continue };
                let Ok(server) = TcpStream::connect(upstream) else {
                    continue;
                };
                {
                    let mut held = conns2.lock().unwrap();
                    held.extend(client.try_clone());
                    held.extend(server.try_clone());
                }
                for (mut from, mut to) in [
                    (client.try_clone().unwrap(), server.try_clone().unwrap()),
                    (server, client),
                ] {
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut from, &mut to);
                        let _ = to.shutdown(Shutdown::Both);
                        let _ = from.shutdown(Shutdown::Both);
                    });
                }
            }
        });
        Proxy {
            port,
            stop,
            conns,
            accept: Some(accept),
        }
    }

    fn cut(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.accept.take() {
            let _ = handle.join();
        }
        for conn in self.conns.lock().unwrap().iter() {
            let _ = conn.shutdown(Shutdown::Both);
        }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        if self.accept.is_some() {
            self.cut();
        }
    }
}

fn through_proxy(db: &TestDb) -> (String, Proxy) {
    let cfg: tokio_postgres::Config = db.app_url.parse().unwrap();
    let host = match cfg.get_hosts().first() {
        Some(tokio_postgres::config::Host::Tcp(h)) => h.clone(),
        _ => panic!("the test database URL needs a TCP host"),
    };
    let port = cfg.get_ports().first().copied().unwrap();
    let upstream = (host.as_str(), port)
        .to_socket_addrs()
        .unwrap()
        .next()
        .expect("the host resolves");
    let proxy = Proxy::start(upstream);
    let original = format!("@{host}:{port}/");
    assert!(
        db.app_url.contains(&original),
        "unexpected test database URL shape"
    );
    let url = db
        .app_url
        .replacen(&original, &format!("@127.0.0.1:{}/", proxy.port), 1);
    (url, proxy)
}

/// 3B-29, status 503: `GET /readyz` with the database unreachable names the failed check and
/// carries the error body and a request id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b29_503_error_body_and_request_id() {
    let db = TestDb::create().await;
    migrate_db(&db).await;
    let out = support::admin_create(&db, ADMIN_EMAIL, ADMIN_PW).await;
    assert!(out.status.success(), "admin create: {}", output_text(&out));
    let (app_url, mut proxy) = through_proxy(&db);
    let server = Server::start(ServerOpts::from_urls(&db.owner_url, &app_url, &db.name)).await;
    let doc = openapi_doc();
    let c = server.client();
    assert_eq!(
        status(&c.get("/readyz").send().await),
        200,
        "ready while the database is reachable"
    );

    proxy.cut();
    poll("readyz answers 503", Duration::from_secs(20), || {
        let c = &c;
        async move { status(&c.get("/readyz").send().await) == 503 }
    })
    .await;
    let r = c.get("/readyz").send().await;
    assert_eq!(status(&r), 503, "{}", r.text());
    let (code, field, _) = check_error(&r, &doc, "503");
    assert_eq!((code.as_str(), field), ("service.not_ready", None));
    assert!(
        r.text().contains("database"),
        "the failed check is named: {}",
        r.text()
    );
    server.finish().await;
}
