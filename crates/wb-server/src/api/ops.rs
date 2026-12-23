//! Operational routes (docs/specs/WB-003-tasks.md 2.15): `/healthz`, `/readyz`, `/metrics` and
//! `/api/v1/openapi.json`.

use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use sha2::{Digest, Sha256};
use wb_store::StoreError;
use wb_store::migrate::SchemaStatus;

use crate::api::error::ApiError;
use crate::api::extract::json_response;
use crate::api::router::Mount;
use crate::api::routes::Method;
use crate::api::state::{AppState, Caller};
use crate::node_gateway::Gateway;

/// The committed document (C5). `wb-server openapi` prints the same bytes; a unit test compares them.
const OPENAPI_JSON: &str = include_str!("../../openapi.json");

/// A probe must not hang on a saturated or unreachable database.
const READY_TIMEOUT: Duration = Duration::from_secs(5);

pub fn mounts() -> Vec<Mount> {
    vec![
        Mount {
            method: Method::Get,
            path: "/healthz",
            handler: get(healthz),
        },
        Mount {
            method: Method::Get,
            path: "/readyz",
            handler: get(readyz),
        },
        Mount {
            method: Method::Get,
            path: "/metrics",
            handler: get(metrics),
        },
        Mount {
            method: Method::Get,
            path: "/api/v1/openapi.json",
            handler: get(openapi_json),
        },
    ]
}

/// 200 without touching the database (3A-05).
async fn healthz() -> Response {
    json_response(StatusCode::OK, &serde_json::json!({ "status": "ok" }))
}

/// Ready only when the database answers and the schema is current. The failed check is named and
/// no error detail leaves the server (docs/p0/09 section 9).
async fn readyz(State(state): State<AppState>) -> Response {
    let checked = tokio::time::timeout(READY_TIMEOUT, async {
        let ping = state.db.ping().await;
        let schema = match state.db.client().await {
            Ok(conn) => wb_store::migrate::schema_status(&conn).await,
            Err(e) => Err(e),
        };
        (ping, schema)
    })
    .await;
    let verdict = match checked {
        Ok((ping, schema)) => readiness(&ping, &schema),
        Err(_) => Err("the readiness check timed out".to_owned()),
    };
    match verdict {
        Ok(()) => match node_check(state.node.as_deref().map(Gateway::is_listening)) {
            None => json_response(StatusCode::OK, &serde_json::json!({ "status": "ok" })),
            Some(check) => {
                tracing::warn!(kind = "not_ready", check = check, "readiness check failed");
                ApiError::not_ready(check).into_response()
            }
        },
        Err(why) => {
            tracing::warn!(kind = "not_ready", check = "database", reason = %why, "readiness check failed");
            ApiError::not_ready("database").into_response()
        }
    }
}

/// The node channel part of readiness (8A-29). `listening` is `None` without a gateway, which only
/// exists once the CA is open. The two failpoints are `false` in a normal build.
fn node_check(listening: Option<bool>) -> Option<&'static str> {
    match listening {
        _ if wb_store::failpoint::armed("node.ca_not_loaded") => Some("node_ca"),
        None => Some("node_ca"),
        _ if wb_store::failpoint::armed("node.listener_down") => Some("node_listener"),
        Some(false) => Some("node_listener"),
        Some(true) => None,
    }
}

/// `Ok` only for a successful ping and `SchemaStatus::Current`; `Err` is a log reason (store error
/// text and schema state only; never a value).
fn readiness(
    ping: &Result<(), StoreError>,
    schema: &Result<SchemaStatus, StoreError>,
) -> Result<(), String> {
    ping.as_ref().map_err(|e| format!("ping: {e}"))?;
    match schema {
        Ok(SchemaStatus::Current) => Ok(()),
        Ok(other) => Err(format!("schema: {other:?}")),
        Err(e) => Err(format!("schema: {e}")),
    }
}

/// Equal in constant time, whatever the lengths: both sides are hashed first, so neither the
/// content nor the length of the configured token shows in the time.
fn token_matches(given: &[u8], expected: &[u8]) -> bool {
    let (a, b) = (Sha256::digest(given), Sha256::digest(expected));
    a.iter()
        .zip(b.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

/// `Authorization: Bearer <token>`: the scheme is case-insensitive, the token is taken as is.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let (Some(v), None) = (values.next(), values.next()) else {
        return None;
    };
    let (scheme, token) = v.to_str().ok()?.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then_some(token)
}

/// `WB_METRICS_TOKEN` empty: 404 (the route does not exist). Wrong or missing bearer: 401.
async fn metrics(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(expected) = &state.config.metrics_token else {
        return ApiError::not_found().into_response();
    };
    let ok =
        bearer(&headers).is_some_and(|t| token_matches(t.as_bytes(), expected.expose().as_bytes()));
    if !ok {
        return ApiError::unauthenticated().into_response();
    }
    let mut res = (StatusCode::OK, state.metrics.render()).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
    );
    res
}

/// `authenticated` route: the `Caller` argument answers 401 if the session layer did not run.
async fn openapi_json(_caller: Caller) -> Response {
    let mut res = (StatusCode::OK, OPENAPI_JSON).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    res
}

#[cfg(test)]
mod tests {
    use axum::http::Request;
    use tower::ServiceExt;

    use super::*;
    use crate::api::router::build;
    use crate::api::state::testing::{body_json, empty, error_code, request, state_with};

    #[test]
    fn the_committed_document_is_what_the_openapi_command_prints() {
        assert_eq!(OPENAPI_JSON, crate::api::openapi::render());
    }

    #[test]
    fn mounts_are_the_four_ops_rows_of_the_route_table() {
        let got: Vec<_> = mounts().into_iter().map(|m| (m.method, m.path)).collect();
        assert_eq!(
            got,
            vec![
                (Method::Get, "/healthz"),
                (Method::Get, "/readyz"),
                (Method::Get, "/metrics"),
                (Method::Get, "/api/v1/openapi.json"),
            ]
        );
    }

    #[test]
    fn ready_needs_an_open_ca_and_a_running_node_listener() {
        assert_eq!(node_check(None), Some("node_ca"));
        assert_eq!(node_check(Some(false)), Some("node_listener"));
        assert_eq!(node_check(Some(true)), None);
    }

    #[test]
    fn token_compare_accepts_the_right_token_only() {
        let t = b"s3cr3t-metrics-token";
        assert!(token_matches(t, t));
        // same length, one byte different
        assert!(!token_matches(b"s3cr3t-metrics-tokeN", t));
        // different lengths: prefix, extension, empty
        assert!(!token_matches(b"s3cr3t-metrics-toke", t));
        assert!(!token_matches(b"s3cr3t-metrics-token!", t));
        assert!(!token_matches(b"", t));
    }

    #[test]
    fn bearer_needs_one_authorization_header_with_the_bearer_scheme() {
        let one = |v: &str| {
            let mut h = HeaderMap::new();
            h.insert(header::AUTHORIZATION, HeaderValue::from_str(v).unwrap());
            h
        };
        assert_eq!(bearer(&one("Bearer abc")), Some("abc"));
        assert_eq!(bearer(&one("bearer abc")), Some("abc"));
        assert_eq!(bearer(&one("Basic abc")), None);
        assert_eq!(bearer(&one("Bearer")), None);
        assert_eq!(bearer(&HeaderMap::new()), None);
        let mut two = one("Bearer a");
        two.append(header::AUTHORIZATION, HeaderValue::from_static("Bearer a"));
        assert_eq!(bearer(&two), None);
    }

    #[test]
    fn readiness_is_ok_only_for_a_live_ping_and_a_current_schema() {
        let down = || StoreError::Unavailable("connection".into());
        assert_eq!(readiness(&Ok(()), &Ok(SchemaStatus::Current)), Ok(()));
        for schema in [
            Ok(SchemaStatus::Missing),
            Ok(SchemaStatus::Behind { db: 1, binary: 2 }),
            Ok(SchemaStatus::Ahead { db: 3, binary: 2 }),
            Ok(SchemaStatus::ChecksumMismatch { version: 1 }),
            Err(down()),
        ] {
            assert!(readiness(&Ok(()), &schema).is_err(), "{schema:?}");
        }
        assert!(readiness(&Err(down()), &Ok(SchemaStatus::Current)).is_err());
    }

    async fn call(app: &axum::Router, req: Request<axum::body::Body>) -> Response {
        app.clone().oneshot(req).await.unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn healthz_answers_200_ok_json() {
        let app = build(
            state_with("http://127.0.0.1:3000", None, 3000).await,
            mounts(),
        );
        let res = call(&app, empty(request("GET", "/healthz"))).await;
        assert_eq!(res.status(), 200);
        assert_eq!(res.headers()[header::CONTENT_TYPE], "application/json");
        assert_eq!(body_json(res).await, serde_json::json!({"status": "ok"}));
    }

    /// The base database of the throwaway cluster is never migrated, so the schema check fails:
    /// 503 naming `database` and nothing else (3A-06). A reachable and current schema is Q-03's case.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn readyz_answers_503_naming_only_database_when_the_schema_is_not_current() {
        let app = build(
            state_with("http://127.0.0.1:3000", None, 3000).await,
            mounts(),
        );
        let res = call(&app, empty(request("GET", "/readyz"))).await;
        assert_eq!(res.status(), 503);
        let body = body_json(res).await;
        assert_eq!(
            body,
            serde_json::json!({"error": {"code": "service.not_ready", "message": "database"}})
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn metrics_is_404_without_a_configured_token() {
        let app = build(
            state_with("http://127.0.0.1:3000", None, 3000).await,
            mounts(),
        );
        let mut req = request("GET", "/metrics");
        req = req.header("authorization", "Bearer anything");
        let res = call(&app, empty(req)).await;
        assert_eq!(res.status(), 404);
        assert_eq!(error_code(res).await, "not_found");
    }

    /// 40 characters, above the 32 that the configuration demands.
    const RIGHT: &str = "right-token-0123456789abcdef-0123456789";

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn metrics_is_401_for_a_wrong_or_missing_token_and_200_text_for_the_right_one() {
        let app = build(
            state_with("http://127.0.0.1:3000", Some(RIGHT), 3000).await,
            mounts(),
        );
        for auth in [
            None,
            Some("Bearer wrong-token-0123456789abcdef-0123456789"),
            Some("Bearer right-token-0123456789abcdef-0123456"),
            Some(RIGHT),
        ] {
            let mut req = request("GET", "/metrics");
            if let Some(a) = auth {
                req = req.header("authorization", a);
            }
            let res = call(&app, empty(req)).await;
            assert_eq!(res.status(), 401, "{auth:?}");
            assert_eq!(error_code(res).await, "auth.unauthenticated");
        }
        let res = call(
            &app,
            empty(request("GET", "/metrics").header("authorization", format!("Bearer {RIGHT}"))),
        )
        .await;
        assert_eq!(res.status(), 200);
        assert_eq!(
            res.headers()[header::CONTENT_TYPE],
            "text/plain; version=0.0.4; charset=utf-8"
        );
        let text = String::from_utf8(
            axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        // the four refusals above are counted by route template, and the login series are listed
        assert!(
            text.contains(
                "wb_http_requests_total{route=\"/metrics\",method=\"GET\",status=\"401\"} 4"
            ),
            "{text}"
        );
        assert!(
            text.contains("wb_auth_logins_total{outcome=\"ok\"} 0"),
            "{text}"
        );
        assert!(!text.contains(RIGHT), "the token is never rendered");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn openapi_json_needs_a_session_and_the_head_form_does_too() {
        let app = build(
            state_with("http://127.0.0.1:3000", None, 3000).await,
            mounts(),
        );
        for method in ["GET", "HEAD"] {
            let res = call(&app, empty(request(method, "/api/v1/openapi.json"))).await;
            assert_eq!(res.status(), 401, "{method}");
        }
    }
}
