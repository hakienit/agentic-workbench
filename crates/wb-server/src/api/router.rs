//! Router assembly (docs/specs/WB-003-tasks.md 2.10 and 2.14): the mount list becomes an
//! `axum::Router` with the middleware stack, and `check_mounted` compares the mounts with the route
//! table (CI-08: a route that is not in `ROUTES` does not exist).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderValue, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::MethodRouter;

use crate::api::auth::session::{SessionState, session_layer};
use crate::api::error::ApiError;
use crate::api::middleware::{
    EdgeRules, access_log, body_limit, host_check, origin_and_content_type, request_id,
    request_timeout,
};
use crate::api::routes::{Method, ROUTES};
use crate::api::state::AppState;
use crate::api::web;

/// One mounted route. `method` and `path` name the `ROUTES` row the handler implements; the
/// handler is a `MethodRouter` for exactly that method (`get(h)`, `post(h)`, ...). A mismatch is not
/// detectable here, and is harmless for security: a handler that needs the caller asks for a
/// `Caller` argument and answers 401 without one.
pub struct Mount {
    pub method: Method,
    pub path: &'static str,
    pub handler: MethodRouter<AppState>,
}

/// The 404 of a mounted path with a method that is not mounted (no 405 is ever sent, 2.9). An
/// unmatched path goes to `web::fallback`, which answers the same 404 unless a web build is set.
async fn not_found() -> Response {
    ApiError::not_found().into_response()
}

/// Outermost layer (security finding M-1): an answer that carries no `Cache-Control` gets
/// `no-store`, so no cache keeps an API answer (a session, a user list, an error). The static
/// fallback sets its own value (`immutable` or `no-cache`) and is left alone. Every answer passes
/// here, the ones a layer produces (421, 403, 413, 415, 408) included.
async fn no_store_by_default(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    if !res.headers().contains_key(header::CACHE_CONTROL) {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

/// Assembles the router in the order of 2.10: one `route` per distinct path (registering a path
/// twice panics in axum, so mounts are grouped by path first), `method_not_allowed_fallback` (it
/// applies only to the `MethodRouter`s registered before it), `fallback`, the session layer as a
/// `route_layer`, then steps 5 to 1 with `layer`, so step 1 is the outermost. The layers are added
/// with `Router::layer`, never around the finished router: `MatchedPath` exists only after routing.
/// The session layer is told which (method, path) pairs are mounted (see `SessionState`).
///
/// Two mounts with the same (method, path) panic in `MethodRouter::merge`; `check_mounted` reports
/// them first (the unit test of `mounts::all`).
pub fn build(state: AppState, mounts: Vec<Mount>) -> Router {
    let mounted: HashSet<_> = mounts.iter().map(|m| (m.method, m.path)).collect();
    let session = SessionState {
        app: state.clone(),
        mounted: Arc::new(mounted),
    };
    let mut by_path: BTreeMap<&'static str, MethodRouter<AppState>> = BTreeMap::new();
    for m in mounts {
        let merged = match by_path.remove(m.path) {
            Some(existing) => existing.merge(m.handler),
            None => m.handler,
        };
        by_path.insert(m.path, merged);
    }
    let mut router = Router::new();
    for (path, handler) in by_path {
        router = router.route(path, handler);
    }
    let edge = Arc::new(EdgeRules::new(&state.config, state.listen_port));
    router
        .method_not_allowed_fallback(not_found)
        .fallback(web::fallback)
        .route_layer(from_fn_with_state(session, session_layer))
        .layer(axum::middleware::from_fn(body_limit)) // 5
        .layer(from_fn_with_state(edge.clone(), origin_and_content_type)) // 4
        .layer(from_fn_with_state(edge, host_check)) // 3
        .layer(axum::middleware::from_fn(request_timeout)) // 2b, inside the access log
        .layer(from_fn_with_state(state.metrics.clone(), access_log)) // 2
        .layer(axum::middleware::from_fn(request_id)) // 1
        .layer(axum::middleware::from_fn(no_store_by_default)) // 0, outermost (M-1)
        .with_state(state)
}

fn method_name(method: Method) -> &'static str {
    match method {
        Method::Get => "GET",
        Method::Post => "POST",
        Method::Put => "PUT",
        Method::Delete => "DELETE",
    }
}

fn label(method: Method, path: &str) -> String {
    format!("{} {path}", method_name(method))
}

/// Empty when: every mounted pair is a `ROUTES` row and is not planned; mounted and planned together
/// are exactly `ROUTES`; no pair is listed twice. Each problem is one line naming the (method, path).
pub fn check_mounted(mounted: &[(Method, &str)], planned: &[(Method, &str)]) -> Vec<String> {
    let table: BTreeSet<(Method, &str)> = ROUTES.iter().map(|r| (r.method, r.path)).collect();
    let mut problems = Vec::new();
    let mut seen = BTreeSet::new();
    for (list, name) in [(mounted, "mounted"), (planned, "planned")] {
        for &(method, path) in list {
            if !seen.insert((name, method, path)) {
                problems.push(format!("{name} twice: {}", label(method, path)));
            }
            if !table.contains(&(method, path)) {
                problems.push(format!(
                    "{name} without a ROUTES row: {}",
                    label(method, path)
                ));
            }
        }
    }
    let planned_set: BTreeSet<_> = planned.iter().copied().collect();
    let mounted_set: BTreeSet<_> = mounted.iter().copied().collect();
    for &(method, path) in mounted_set.intersection(&planned_set) {
        problems.push(format!("mounted and planned: {}", label(method, path)));
    }
    for &(method, path) in &table {
        if !mounted_set.contains(&(method, path)) && !planned_set.contains(&(method, path)) {
            problems.push(format!(
                "neither mounted nor planned: {}",
                label(method, path)
            ));
        }
    }
    problems
}

/// Parses the text of `planned-routes.txt`: one `METHOD /path` per line; blank lines and lines that
/// start with `#` are skipped. A line that is not a `ROUTES` row is an `Err` naming its number.
pub fn parse_planned(text: &str) -> Result<Vec<(Method, &'static str)>, String> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let row = line.split_once(' ').and_then(|(m, p)| {
            ROUTES
                .iter()
                .find(|r| r.path == p.trim() && method_name(r.method) == m)
        });
        match row {
            Some(r) => out.push((r.method, r.path)),
            None => {
                return Err(format!(
                    "planned-routes.txt line {}: not a ROUTES row",
                    n + 1
                ));
            }
        }
    }
    Ok(out)
}

/// The rows of `ROUTES` that are not mounted yet, from the committed `planned-routes.txt`.
pub fn planned() -> Vec<(Method, &'static str)> {
    parse_planned(include_str!("planned-routes.txt"))
        .expect("planned-routes.txt is a list of ROUTES rows")
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::routing::{get, post};
    use tower::ServiceExt;
    use tracing::subscriber::set_default;

    use super::*;
    use crate::api::state::testing::{
        Capture, body_json, empty, error_code, field, ok_handler, request, state,
    };

    fn scratch(method: Method, path: &'static str) -> Mount {
        Mount {
            method,
            path,
            handler: match method {
                Method::Get => get(ok_handler),
                _ => post(ok_handler),
            },
        }
    }

    async fn app(mounts: Vec<Mount>) -> Router {
        build(state().await, mounts)
    }

    async fn send(app: &Router, req: Request<Body>) -> Response {
        app.clone().oneshot(req).await.unwrap()
    }

    // ---- check_mounted (3B-24, 3B-25) ----

    fn all_rows() -> Vec<(Method, &'static str)> {
        ROUTES.iter().map(|r| (r.method, r.path)).collect()
    }

    #[test]
    fn a_complete_split_of_the_route_table_has_no_problem() {
        let rows = all_rows();
        let (mounted, planned) = rows.split_at(13);
        assert_eq!(check_mounted(mounted, planned), Vec::<String>::new());
        assert_eq!(check_mounted(&rows, &[]), Vec::<String>::new());
    }

    #[test]
    fn an_extra_scratch_route_is_named() {
        let rows = all_rows();
        let mut mounted = rows.clone();
        mounted.push((Method::Post, "/api/v1/scratch"));
        assert_eq!(
            check_mounted(&mounted, &[]),
            vec!["mounted without a ROUTES row: POST /api/v1/scratch".to_owned()]
        );
    }

    #[test]
    fn a_missing_row_is_named() {
        let rows = all_rows();
        let (gone, rest) = rows.split_first().unwrap();
        assert_eq!(
            check_mounted(rest, &[]),
            vec![format!(
                "neither mounted nor planned: {}",
                label(gone.0, gone.1)
            )]
        );
    }

    #[test]
    fn a_duplicate_and_a_mounted_planned_overlap_are_named() {
        let rows = all_rows();
        let mut mounted = rows.clone();
        mounted.push(rows[0]);
        assert_eq!(
            check_mounted(&mounted, &[]),
            vec![format!("mounted twice: {}", label(rows[0].0, rows[0].1))]
        );
        assert_eq!(
            check_mounted(&rows, &rows[..1]),
            vec![format!(
                "mounted and planned: {}",
                label(rows[0].0, rows[0].1)
            )]
        );
        let mut planned = rows.clone();
        planned.push(rows[1]);
        assert!(
            check_mounted(&[], &planned)
                .contains(&format!("planned twice: {}", label(rows[1].0, rows[1].1)))
        );
    }

    #[test]
    fn parse_planned_reads_method_and_path_and_skips_comments_and_blank_lines() {
        let text = "# header\n\nGET /api/v1/projects/{projectId}\nPOST /api/v1/organizations\n";
        assert_eq!(
            parse_planned(text).unwrap(),
            vec![
                (Method::Get, "/api/v1/projects/{projectId}"),
                (Method::Post, "/api/v1/organizations")
            ]
        );
        for bad in ["GET /nope", "FETCH /healthz", "GET", "POST /healthz"] {
            assert!(parse_planned(bad).is_err(), "{bad}");
        }
    }

    // ---- router behaviour (2.10) ----

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_wrong_method_on_a_mounted_path_answers_404_with_a_request_id() {
        let app = app(vec![scratch(Method::Get, "/healthz")]).await;
        let res = send(&app, empty(request("POST", "/healthz"))).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        let id = res.headers()["x-request-id"].to_str().unwrap().to_owned();
        assert_eq!(uuid::Uuid::parse_str(&id).unwrap().get_version_num(), 7);
        assert_eq!(error_code(res).await, "not_found");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unmatched_path_answers_404_and_never_405() {
        let app = app(vec![scratch(Method::Get, "/healthz")]).await;
        for (m, p) in [
            ("GET", "/nope"),
            ("POST", "/nope"),
            ("PUT", "/healthz"),
            ("DELETE", "/healthz"),
        ] {
            let res = send(&app, empty(request(m, p))).await;
            assert_eq!(res.status(), 404, "{m} {p}");
            assert!(res.headers().contains_key("x-request-id"));
            assert_eq!(body_json(res).await["error"]["code"], "not_found");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_bad_host_answers_421_on_a_wrong_method_an_unmatched_path_and_a_matched_route() {
        let app = app(vec![scratch(Method::Get, "/healthz")]).await;
        for (m, p) in [("POST", "/healthz"), ("GET", "/nope"), ("GET", "/healthz")] {
            let req = Request::builder()
                .method(m)
                .uri(p)
                .header("host", "evil.example.com")
                .header("origin", "http://127.0.0.1:3000")
                .body(Body::empty())
                .unwrap();
            let res = send(&app, req).await;
            assert_eq!(res.status(), 421, "{m} {p}");
            assert!(res.headers().contains_key("x-request-id"));
            assert_eq!(error_code(res).await, "request.misdirected");
        }
    }

    /// The order of 2.10: 421 (Host) before 403 (Origin) before 415 (content type) before 413
    /// (size) before the 404 of the fallback. Each request is wrong in every earlier way too.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refusals_come_in_the_order_421_403_415_413_404() {
        let app = app(vec![scratch(Method::Post, "/api/v1/auth/login")]).await;
        let big = "70000";
        let mk = |host: &str, origin: Option<&str>, ct: Option<&str>, len: &str, path: &str| {
            let mut b = Request::builder()
                .method("POST")
                .uri(path)
                .header("host", host)
                .header("content-length", len);
            if let Some(o) = origin {
                b = b.header("origin", o);
            }
            if let Some(c) = ct {
                b = b.header("content-type", c);
            }
            // A declared length without a body: the layers read headers only and refuse first.
            b.body(Body::empty()).unwrap()
        };
        let good_host = "127.0.0.1:3000";
        let good_origin = Some("http://127.0.0.1:3000");
        let steps = [
            (
                mk("evil", None, Some("text/plain"), big, "/nope"),
                421,
                "request.misdirected",
            ),
            (
                mk(good_host, None, Some("text/plain"), big, "/nope"),
                403,
                "request.origin_mismatch",
            ),
            (
                mk(
                    good_host,
                    Some("http://evil"),
                    Some("text/plain"),
                    big,
                    "/nope",
                ),
                403,
                "request.origin_mismatch",
            ),
            (
                mk(good_host, good_origin, Some("text/plain"), big, "/nope"),
                415,
                "request.unsupported_media_type",
            ),
            (
                mk(good_host, good_origin, None, big, "/nope"),
                415,
                "request.unsupported_media_type",
            ),
            (
                mk(
                    good_host,
                    good_origin,
                    Some("application/json"),
                    big,
                    "/nope",
                ),
                413,
                "request.too_large",
            ),
            (
                mk(
                    good_host,
                    good_origin,
                    Some("application/json"),
                    "2",
                    "/nope",
                ),
                404,
                "not_found",
            ),
        ];
        for (n, (req, status, code)) in steps.into_iter().enumerate() {
            let res = send(&app, req).await;
            assert_eq!(res.status().as_u16(), status, "step {n}");
            assert_eq!(error_code(res).await, code, "step {n}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_post_without_a_body_needs_no_content_type_but_still_needs_the_origin() {
        let app = app(vec![scratch(Method::Post, "/api/v1/auth/logout")]).await;
        let res = send(&app, empty(request("POST", "/api/v1/auth/logout"))).await;
        // no session needed by the scratch mount's row? logout is `authenticated`: 401, not 403 or 415
        assert_eq!(res.status(), 401);
        let no_origin = Request::builder()
            .method("POST")
            .uri("/api/v1/auth/logout")
            .header("host", "127.0.0.1:3000")
            .body(Body::empty())
            .unwrap();
        assert_eq!(send(&app, no_origin).await.status(), 403);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_loopback_alternative_origin_and_host_are_accepted() {
        let app = app(vec![
            scratch(Method::Get, "/healthz"),
            scratch(Method::Post, "/api/v1/auth/login"),
        ])
        .await;
        let req = Request::builder()
            .method("POST")
            .uri("/api/v1/auth/login")
            .header("host", "localhost:3000")
            .header("origin", "http://localhost:3000")
            .body(Body::empty())
            .unwrap();
        // `login` is public: it reaches the scratch handler
        assert_eq!(send(&app, req).await.status(), 200);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn every_response_carries_a_fresh_request_id_and_an_inbound_one_is_ignored() {
        let app = app(vec![scratch(Method::Get, "/healthz")]).await;
        let mut ids = BTreeSet::new();
        for _ in 0..3 {
            let req = request("GET", "/healthz").header("x-request-id", "attacker-chosen");
            let res = send(&app, empty(req)).await;
            let id = res.headers()["x-request-id"].to_str().unwrap().to_owned();
            assert_ne!(id, "attacker-chosen");
            ids.insert(id);
        }
        assert_eq!(ids.len(), 3);
    }

    /// In axum 0.8.9 `route_layer` also wraps the fallback of a `MethodRouter`: the session layer
    /// runs for a method that is not mounted. Only GET of `/api/v1/users` is mounted here; POST is
    /// a `ROUTES` row that needs a session, and must still answer 404 (a planned route on a partly
    /// mounted path, 3B-27), not 401. Without the mounted set in `SessionState` this answers 401.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unmounted_method_of_a_mounted_path_is_404_even_when_its_row_needs_a_session() {
        let app = app(vec![scratch(Method::Get, "/api/v1/users")]).await;
        let res = send(&app, empty(request("POST", "/api/v1/users"))).await;
        assert_eq!(res.status(), 404);
        assert_eq!(error_code(res).await, "not_found");
        // and the mounted GET is guarded
        assert_eq!(
            send(&app, empty(request("GET", "/api/v1/users")))
                .await
                .status(),
            401
        );
    }

    /// 3B-26 for a session route, and the HEAD form of it: axum serves HEAD through the GET
    /// handler, so the session layer must look HEAD up as GET.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn session_routes_answer_401_without_a_cookie_for_get_and_head() {
        let app = app(vec![scratch(Method::Get, "/api/v1/me")]).await;
        for m in ["GET", "HEAD"] {
            let res = send(&app, empty(request(m, "/api/v1/me"))).await;
            assert_eq!(res.status(), 401, "{m}");
        }
        // a malformed cookie is no session, and is answered without a database query: on the
        // unmigrated base database a query would end in 500
        let bad = request("GET", "/api/v1/me").header("cookie", "wb_session=short");
        assert_eq!(send(&app, empty(bad)).await.status(), 401);
        // a well-formed cookie reaches the store, which fails closed with 500
        let well_formed = format!("wb_session={}", "a".repeat(43));
        let req = request("GET", "/api/v1/me").header("cookie", well_formed);
        let res = send(&app, empty(req)).await;
        assert_eq!(res.status(), 500);
        assert_eq!(error_code(res).await, "internal.error");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_public_route_needs_no_session() {
        let app = app(vec![scratch(Method::Get, "/healthz")]).await;
        assert_eq!(
            send(&app, empty(request("GET", "/healthz"))).await.status(),
            200
        );
        assert_eq!(
            send(&app, empty(request("HEAD", "/healthz")))
                .await
                .status(),
            200
        );
    }

    // ---- web build on the router fallback (ADR-0024, 2.3) ----

    const CSP: &str = "default-src 'self'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'";

    async fn web_app(mounts: Vec<Mount>) -> Router {
        // The build lives in memory after the load: the directory may go.
        let (web, _dir) = crate::api::web::testing::root();
        build(state().await.with_web(web), mounts)
    }

    async fn text(res: Response) -> String {
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    fn header<'a>(res: &'a Response, name: &str) -> &'a str {
        res.headers()[name].to_str().unwrap()
    }

    /// 5A-11 to 5A-13: the index for `/` and a client route, no session, the static headers.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_web_build_answers_index_with_the_static_headers_and_needs_no_session() {
        let app = web_app(vec![scratch(Method::Get, "/api/v1/users")]).await;
        for p in [
            "/",
            "/organizations/0190a5b2-4f6e-7c3a-8d11-2b9f0e6a5c77",
            "/login?next=%2F",
        ] {
            let res = send(&app, empty(request("GET", p))).await;
            assert_eq!(res.status(), 200, "{p}");
            assert_eq!(header(&res, "content-type"), "text/html; charset=utf-8");
            assert_eq!(header(&res, "content-security-policy"), CSP);
            assert_eq!(header(&res, "x-content-type-options"), "nosniff");
            assert_eq!(header(&res, "referrer-policy"), "no-referrer");
            assert_eq!(header(&res, "cache-control"), "no-cache");
            assert!(res.headers().contains_key("x-request-id"));
            assert!(text(res).await.contains("wb-index-marker"), "{p}");
        }
        // the session layer still guards a mounted route next to the fallback
        let res = send(&app, empty(request("GET", "/api/v1/users"))).await;
        assert_eq!(res.status(), 401);
        assert!(!res.headers().contains_key("content-security-policy"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn assets_come_from_memory_with_the_cache_rule_of_their_name() {
        let app = web_app(vec![scratch(Method::Get, "/healthz")]).await;
        let res = send(&app, empty(request("GET", "/assets/app-AbCd1234.js"))).await;
        assert_eq!(res.status(), 200);
        assert_eq!(
            header(&res, "content-type"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(
            header(&res, "cache-control"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(header(&res, "content-security-policy"), CSP);
        assert_eq!(header(&res, "x-content-type-options"), "nosniff");
        assert_eq!(text(res).await, "console.log(1)");
        let res = send(&app, empty(request("GET", "/assets/readme.txt"))).await;
        assert_eq!(header(&res, "content-type"), "text/plain; charset=utf-8");
        assert_eq!(header(&res, "cache-control"), "no-cache");
    }

    /// 5A-15, 5A-17, 3B-27: the API prefix, a missing asset and every traversal form are the JSON 404
    /// (not `index.html`), with none of the static headers.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn api_paths_missing_assets_and_traversal_answer_the_json_404() {
        let app = web_app(vec![scratch(Method::Get, "/healthz")]).await;
        for p in [
            "/api",
            "/api/",
            "/api/v1/nodes", // a planned route (not mounted)
            "/api/v1/does-not-exist",
            "/assets/missing.js",
            "/assets/",
            "/assets/../../Cargo.toml",
            "/assets/%2e%2e/%2e%2e/Cargo.toml",
            "/assets/..%2f..%2fCargo.toml",
            "/assets/sub/app.js",
        ] {
            for m in ["GET", "HEAD"] {
                let res = send(&app, empty(request(m, p))).await;
                assert_eq!(res.status(), 404, "{m} {p}");
                assert_eq!(header(&res, "content-type"), "application/json", "{m} {p}");
                for h in [
                    "content-security-policy",
                    "x-content-type-options",
                    "referrer-policy",
                ] {
                    assert!(!res.headers().contains_key(h), "{m} {p}: {h}");
                }
                assert_eq!(header(&res, "cache-control"), "no-store", "{m} {p}");
                if m == "GET" {
                    assert_eq!(error_code(res).await, "not_found", "{p}");
                }
            }
        }
    }

    /// Only GET and HEAD are static; any other method is the JSON 404 (2.3 step 2).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn other_methods_on_a_static_path_answer_the_json_404() {
        let app = web_app(vec![scratch(Method::Get, "/healthz")]).await;
        for m in ["POST", "PUT", "DELETE", "PATCH"] {
            for p in ["/", "/assets/app-AbCd1234.js", "/some/client/route"] {
                let res = send(&app, empty(request(m, p))).await;
                assert_eq!(res.status(), 404, "{m} {p}");
                assert_eq!(error_code(res).await, "not_found", "{m} {p}");
            }
        }
    }

    /// Without `WB_WEB_DIR` the answer is today's: 404 with the JSON body (5A-18).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn without_a_web_build_an_unknown_path_is_the_json_404_as_before() {
        let app = app(vec![scratch(Method::Get, "/healthz")]).await;
        for p in ["/", "/login", "/assets/app-AbCd1234.js"] {
            let res = send(&app, empty(request("GET", p))).await;
            assert_eq!(res.status(), 404, "{p}");
            assert!(!res.headers().contains_key("content-security-policy"));
            assert_eq!(error_code(res).await, "not_found", "{p}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn head_has_the_headers_of_get_and_the_status_200() {
        let app = web_app(vec![scratch(Method::Get, "/healthz")]).await;
        // `oneshot` skips hyper, which drops the HEAD body on the wire; see serve.rs for that proof
        let res = send(&app, empty(request("HEAD", "/"))).await;
        assert_eq!(res.status(), 200);
        assert_eq!(header(&res, "content-security-policy"), CSP);
        assert_eq!(header(&res, "content-type"), "text/html; charset=utf-8");
    }

    /// 5A-14, 3A-07: layer 3 wraps the fallback, so a bad `Host` is 421 on static paths too.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_bad_host_answers_421_on_static_paths() {
        let app = web_app(vec![scratch(Method::Get, "/healthz")]).await;
        for p in [
            "/",
            "/organizations/x",
            "/assets/app-AbCd1234.js",
            "/assets/x.js",
            "/api/v1/nodes",
        ] {
            let req = Request::builder()
                .uri(p)
                .header("host", "evil.example.com")
                .body(Body::empty())
                .unwrap();
            let res = send(&app, req).await;
            assert_eq!(res.status(), 421, "{p}");
            assert!(
                !res.headers().contains_key("content-security-policy"),
                "{p}"
            );
            assert_eq!(error_code(res).await, "request.misdirected", "{p}");
        }
    }

    /// ADR-0024 point 5: a static request has no `MatchedPath`; it is logged and counted as
    /// `<unmatched>`, and the raw path is never logged.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_static_request_is_logged_as_unmatched_without_its_path() {
        let (web, _dir) = crate::api::web::testing::root();
        let state = state().await.with_web(web);
        let metrics = state.metrics.clone();
        let app = build(state, vec![scratch(Method::Get, "/healthz")]);
        let capture = Capture::default();
        let _guard = set_default(capture.clone());
        let res = send(
            &app,
            empty(request("GET", "/organizations/secret-name?q=secret-value")),
        )
        .await;
        assert_eq!(res.status(), 200);
        let lines = capture.of_kind("access");
        assert_eq!(lines.len(), 1);
        assert_eq!(field(&lines[0], "route"), "<unmatched>");
        assert_eq!(field(&lines[0], "status"), "200");
        assert!(!format!("{lines:?}").contains("secret"));
        assert!(metrics.render().contains(
            "wb_http_requests_total{route=\"<unmatched>\",method=\"GET\",status=\"200\"} 1"
        ));
    }

    // ---- Cache-Control default (M-1) ----

    /// The one `Cache-Control` value of an answer (a second value would be a bug too).
    fn cache_control(res: &Response) -> Vec<&str> {
        res.headers()
            .get_all("cache-control")
            .iter()
            .map(|v| v.to_str().unwrap())
            .collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn every_api_answer_is_no_store() {
        let app = web_app(vec![
            scratch(Method::Get, "/healthz"),
            scratch(Method::Get, "/api/v1/users"),
            scratch(Method::Post, "/api/v1/auth/login"),
        ])
        .await;
        let bad_host = Request::builder()
            .uri("/healthz")
            .header("host", "evil.example.com")
            .body(Body::empty())
            .unwrap();
        let bad_origin = Request::builder()
            .method("POST")
            .uri("/api/v1/auth/login")
            .header("host", "127.0.0.1:3000")
            .header("origin", "http://evil")
            .body(Body::empty())
            .unwrap();
        let cases = [
            ("200 JSON route", empty(request("GET", "/healthz")), 200),
            (
                "200 POST",
                empty(request("POST", "/api/v1/auth/login")),
                200,
            ),
            ("401", empty(request("GET", "/api/v1/users")), 401),
            ("404 planned", empty(request("GET", "/api/v1/nodes")), 404),
            (
                "404 unmounted method",
                empty(request("DELETE", "/healthz")),
                404,
            ),
            (
                "404 missing asset",
                empty(request("GET", "/assets/missing.js")),
                404,
            ),
            (
                "404 POST to a static path",
                empty(request("POST", "/")),
                404,
            ),
            ("421 Host", bad_host, 421),
            ("403 Origin", bad_origin, 403),
        ];
        for (what, req, status) in cases {
            let res = send(&app, req).await;
            assert_eq!(res.status(), status, "{what}");
            assert_eq!(cache_control(&res), ["no-store"], "{what}");
        }
        // without a web build too
        let plain = self::app(vec![scratch(Method::Get, "/healthz")]).await;
        for p in ["/healthz", "/nope"] {
            let res = send(&plain, empty(request("GET", p))).await;
            assert_eq!(cache_control(&res), ["no-store"], "{p}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_value_a_handler_sets_is_kept() {
        async fn own() -> impl IntoResponse {
            ([("cache-control", "max-age=5")], "x")
        }
        let app = app(vec![Mount {
            method: Method::Get,
            path: "/healthz",
            handler: get(own),
        }])
        .await;
        let res = send(&app, empty(request("GET", "/healthz"))).await;
        assert_eq!(cache_control(&res), ["max-age=5"]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn static_answers_keep_their_own_cache_control() {
        let app = web_app(vec![scratch(Method::Get, "/healthz")]).await;
        for (path, want) in [
            ("/", "no-cache"),
            ("/some/client/route", "no-cache"),
            ("/assets/readme.txt", "no-cache"),
            (
                "/assets/app-AbCd1234.js",
                "public, max-age=31536000, immutable",
            ),
        ] {
            for m in ["GET", "HEAD"] {
                let res = send(&app, empty(request(m, path))).await;
                assert_eq!(res.status(), 200, "{m} {path}");
                assert_eq!(cache_control(&res), [want], "{m} {path}");
            }
        }
    }

    // ---- access log and MatchedPath (3C-07, 3B-29) ----

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_access_line_carries_the_c5_template_byte_for_byte_and_nothing_raw() {
        let state = state().await;
        let metrics = state.metrics.clone();
        let app = build(
            state,
            vec![scratch(Method::Get, "/api/v1/projects/{projectId}")],
        );
        let capture = Capture::default();
        let _guard = set_default(capture.clone());
        let id = "0190a5b2-4f6e-7c3a-8d11-2b9f0e6a5c77";
        let req = request("GET", &format!("/api/v1/projects/{id}?token=secret-value"))
            .header("cookie", "wb_session=cookie-secret-value")
            .header("x-api-key", "header-secret-value");
        let res = send(&app, empty(req)).await;
        // no session cookie of the right shape: 401, still logged
        assert_eq!(res.status(), 401);
        let request_id = res.headers()["x-request-id"].to_str().unwrap().to_owned();

        let lines = capture.of_kind("access");
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert_eq!(field(line, "route"), "/api/v1/projects/{projectId}");
        assert_eq!(field(line, "method"), "GET");
        assert_eq!(field(line, "status"), "401");
        assert_eq!(field(line, "request_id"), request_id);
        assert!(field(line, "duration_ms").parse::<u64>().is_ok());
        let text = format!("{line:?}");
        for secret in [
            "secret-value",
            id,
            "cookie-secret",
            "header-secret",
            "token=",
        ] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
        // the same route value in the counter
        assert!(metrics.render().contains(
            "wb_http_requests_total{route=\"/api/v1/projects/{projectId}\",method=\"GET\",status=\"401\"} 1"
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unmatched_path_is_logged_and_counted_as_unmatched_with_a_capped_method() {
        let state = state().await;
        let metrics = state.metrics.clone();
        let app = build(state, vec![scratch(Method::Get, "/healthz")]);
        let capture = Capture::default();
        let _guard = set_default(capture.clone());
        let res = send(&app, empty(request("GET", "/no/such/path?x=secret-value"))).await;
        assert_eq!(res.status(), 404);
        let odd = Request::builder()
            .method("BREW")
            .uri("/healthz")
            .header("host", "127.0.0.1:3000")
            .header("origin", "http://127.0.0.1:3000")
            .body(Body::empty())
            .unwrap();
        assert_eq!(send(&app, odd).await.status(), 404);

        let lines = capture.of_kind("access");
        assert_eq!(lines.len(), 2);
        assert_eq!(field(&lines[0], "route"), "<unmatched>");
        assert_eq!(field(&lines[1], "method"), "OTHER");
        assert!(
            !format!("{lines:?}").contains("no/such"),
            "the raw path is never logged"
        );
        let text = metrics.render();
        assert!(
            text.contains(
                "wb_http_requests_total{route=\"<unmatched>\",method=\"GET\",status=\"404\"} 1"
            ),
            "{text}"
        );
        assert!(
            text.contains("method=\"OTHER\",status=\"404\"} 1"),
            "{text}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_421_is_logged_and_counted_too() {
        let state = state().await;
        let metrics = state.metrics.clone();
        let app = build(state, vec![scratch(Method::Get, "/healthz")]);
        let capture = Capture::default();
        let _guard = set_default(capture.clone());
        let req = Request::builder()
            .uri("/healthz")
            .header("host", "evil.example.com")
            .body(Body::empty())
            .unwrap();
        assert_eq!(send(&app, req).await.status(), 421);
        let lines = capture.of_kind("access");
        assert_eq!(lines.len(), 1);
        assert_eq!(field(&lines[0], "status"), "421");
        assert_eq!(field(&lines[0], "route"), "/healthz");
        assert!(
            metrics
                .render()
                .contains("route=\"/healthz\",method=\"GET\",status=\"421\"} 1")
        );
    }
}
