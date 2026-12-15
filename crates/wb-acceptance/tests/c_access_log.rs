//! WB-003 part C, 3C-07 (WS-08, SEC-11): the access line holds the route pattern and neither the raw
//! path nor the query (docs/p0/09 section 6).
//!
//! `check_line` is a pure function over one access line (the JSON text) and the request that made it:
//! the pattern must be the `route`, and no secret of the request (the query value, the query itself,
//! the raw id of the path) may be anywhere in the line. The live test runs the real server through the
//! harness, asks `/api/v1/projects/<id>?token=secret-value` with a valid session, and reads the line
//! whose `request_id` is the one the answer carries (`X-Request-Id`). The mutation tests feed
//! `check_line` a line that holds the raw path, the query, or another route.
//!
//! How to run by hand: see `b_common/mod.rs` (the same binary and cluster as the part A and B tests).

mod a_common;
mod b_common;
mod support;

use b_common::*;
use serde_json::Value;

/// What a request put into the line must not show, and the route it must show.
struct Request<'a> {
    route: &'a str,
    /// Strings that must not appear anywhere in the line: the query, its value, the raw path, the id.
    secrets: Vec<String>,
}

/// Problems of one access line. Empty = pass. The text of a problem names the rule and the field,
/// never the line.
fn check_line(line: &str, req: &Request<'_>) -> Vec<String> {
    let mut out = Vec::new();
    let v: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => return vec![format!("the line is not JSON ({e})")],
    };
    if v["kind"] != "access" {
        out.push("the line is not an `access` line".to_string());
    }
    match v["route"].as_str() {
        Some(r) if r == req.route => {}
        Some(_) => out.push(format!("`route` is not the pattern `{}`", req.route)),
        None => out.push("`route` is missing".to_string()),
    }
    for (i, secret) in req.secrets.iter().enumerate() {
        if line.contains(secret.as_str()) {
            out.push(format!(
                "the line holds request secret #{i} (the raw path or the query)"
            ));
        }
    }
    for needle in ["?", "token", "path", "query", "uri", "url"] {
        // A key or text that would carry the raw request target. (`token` as a word of the query.)
        if v.as_object()
            .is_some_and(|o| o.keys().any(|k| k.eq_ignore_ascii_case(needle)))
        {
            out.push(format!("the line has a `{needle}` field"));
        }
    }
    out
}

/// Every `access` line of the stdout files of the server: (request_id, line text).
fn access_lines(server: &support::Server) -> Vec<(String, String)> {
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
    let mut out = Vec::new();
    for path in files {
        for line in std::fs::read_to_string(&path)
            .expect("stdout is UTF-8")
            .lines()
        {
            if let Ok(v) = serde_json::from_str::<Value>(line)
                && v["kind"] == "access"
                && let Some(id) = v["request_id"].as_str()
            {
                out.push((id.to_string(), line.to_string()));
            }
        }
    }
    out
}

const QUERY_SECRET: &str = "secret-value";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3c07_access_line_holds_the_route_pattern_and_neither_raw_path_nor_query() {
    let mut w = world().await;
    let org = mk_org(&w.admin, "c07-org").await;
    let ws = mk_ws(&w.admin, &org, "c07-ws").await;
    let project = mk_project(&w.admin, &ws, "c07-project").await;
    // The harness scans every log for this value at `finish`: a second proof, on the whole log.
    w.server.seed("query token", QUERY_SECRET);

    // (path asked, status, route the line must hold, what the line must not hold)
    let cases = [
        (
            format!("{API}/projects/{project}?token={QUERY_SECRET}"),
            200,
            "/api/v1/projects/{projectId}",
            vec![project.clone()],
        ),
        (
            // Not found: the id exists nowhere, the pattern is still the route.
            format!("{API}/projects/{UNKNOWN_ID}?token={QUERY_SECRET}"),
            404,
            "/api/v1/projects/{projectId}",
            vec![UNKNOWN_ID.to_string()],
        ),
        (
            // No route matches: the line holds `<unmatched>`, never the path.
            format!("/no/such/place-{project}?token={QUERY_SECRET}"),
            404,
            "<unmatched>",
            vec![format!("place-{project}"), "/no/such".to_string()],
        ),
    ];
    let mut asked = Vec::new();
    for (path, want_status, route, hidden) in cases {
        let r = w.admin.get(&path).send().await;
        assert_eq!(status(&r), want_status, "GET {route}: {}", r.text());
        let id = r
            .header("x-request-id")
            .unwrap_or_else(|| panic!("no X-Request-Id on the answer for {route}"))
            .to_string();
        let mut secrets = vec![
            QUERY_SECRET.to_string(),
            format!("token={QUERY_SECRET}"),
            path.clone(),
        ];
        secrets.extend(hidden);
        asked.push((id, Request { route, secrets }));
    }

    let exit = w.server.stop().await;
    assert!(
        exit.success(),
        "the server must drain and exit 0, got {exit}"
    );

    let lines = access_lines(&w.server);
    for (id, req) in &asked {
        let found: Vec<&(String, String)> = lines.iter().filter(|(rid, _)| rid == id).collect();
        assert_eq!(
            found.len(),
            1,
            "one access line for request {id} (route {}), got {}",
            req.route,
            found.len()
        );
        let problems = check_line(&found[0].1, req);
        assert!(
            problems.is_empty(),
            "access line of {}: {problems:?}",
            req.route
        );
    }
    w.server.finish().await;
}

// ---- the checker itself: it must see what it guards -----------------------------------------

fn good_line(route: &str) -> String {
    serde_json::json!({
        "ts": "2026-12-15T10:00:00.123Z", "level": "info", "service": "wb-server", "version": "0.1.0",
        "instance_id": "0193b5c0-0000-7000-8000-000000000000", "kind": "access", "target": "wb_server::api::middleware",
        "msg": "request", "method": "GET", "route": route, "status": 200, "duration_ms": 3,
        "request_id": "0193b5c0-0000-7000-8000-000000000001"
    })
    .to_string()
}

fn project_request() -> Request<'static> {
    Request {
        route: "/api/v1/projects/{projectId}",
        secrets: vec![
            QUERY_SECRET.to_string(),
            format!("token={QUERY_SECRET}"),
            "/api/v1/projects/0193b5c0-0000-7000-8000-0000000000aa".to_string(),
            "0193b5c0-0000-7000-8000-0000000000aa".to_string(),
        ],
    }
}

#[test]
fn t3c07_checker_passes_a_clean_line() {
    assert_eq!(
        check_line(
            &good_line("/api/v1/projects/{projectId}"),
            &project_request()
        ),
        Vec::<String>::new()
    );
}

#[test]
fn t3c07_checker_names_a_line_that_holds_the_raw_path_the_query_or_another_route() {
    let req = project_request();
    let base: Value = serde_json::from_str(&good_line(req.route)).unwrap();
    let with = |key: &str, value: Value| {
        let mut v = base.clone();
        v[key] = value;
        v.to_string()
    };
    let cases = [
        // The raw path as the route.
        (
            with(
                "route",
                "/api/v1/projects/0193b5c0-0000-7000-8000-0000000000aa".into(),
            ),
            "`route` is not the pattern",
        ),
        // The raw path and the query as the route.
        (
            with(
                "route",
                "/api/v1/projects/0193b5c0-0000-7000-8000-0000000000aa?token=secret-value".into(),
            ),
            "request secret",
        ),
        // The query in the message, or in a new field.
        (
            with("msg", "GET ?token=secret-value".into()),
            "request secret",
        ),
        (with("query", "token=secret-value".into()), "request secret"),
        (with("path", "/x".into()), "`path` field"),
        (with("uri", "/x".into()), "`uri` field"),
        // Only the id, in any field.
        (
            with("request", "0193b5c0-0000-7000-8000-0000000000aa".into()),
            "request secret",
        ),
        // Another route, no route, a line that is not an access line, not JSON.
        (
            with("route", "/healthz".into()),
            "`route` is not the pattern",
        ),
        (with("route", Value::Null), "`route` is missing"),
        (with("kind", "startup".into()), "not an `access` line"),
        ("not json".to_string(), "not JSON"),
    ];
    for (line, want) in cases {
        let problems = check_line(&line, &req);
        assert!(
            problems.iter().any(|p| p.contains(want)),
            "wanted a problem with `{want}` for {line}, got {problems:?}"
        );
        // A problem never quotes the line, so a failing run prints no secret.
        assert!(
            problems.iter().all(|p| !p.contains(QUERY_SECRET)),
            "{problems:?}"
        );
    }
}
