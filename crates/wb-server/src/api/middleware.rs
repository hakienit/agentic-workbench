//! Steps 1 to 5 of the middleware stack (docs/specs/WB-003-tasks.md 2.10): request id, access log
//! and metrics, Host check, Origin and content type, body limit. Each step answers by itself and
//! stops the request when it refuses. `router::build` adds them with `Router::layer`, so routing has
//! run and `MatchedPath` is visible; the session layer (step 6) is in `api::auth::session`.

use std::sync::Arc;
use std::time::Instant;

use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use uuid::Uuid;

use crate::api::error::ApiError;
use crate::api::extract::MAX_BODY_BYTES;
use crate::api::state::RequestId;
use crate::config::{Config, PublicUrl};
use crate::metrics::Metrics;

const X_REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");
/// The `route` of an access line and of a metrics series when no route matched.
pub const UNMATCHED: &str = "<unmatched>";

/// Step 1. A fresh UUIDv7 per request; an inbound `X-Request-Id` is never trusted or echoed.
pub async fn request_id(mut req: Request, next: Next) -> Response {
    let id = Uuid::now_v7();
    req.extensions_mut().insert(RequestId(id));
    let mut res = next.run(req).await;
    if let Ok(value) = HeaderValue::from_str(&id.hyphenated().to_string()) {
        res.headers_mut().insert(X_REQUEST_ID, value);
    }
    res
}

/// Seven known methods, else `OTHER`: a client cannot grow the label set or the log line.
fn method_label(m: &Method) -> &'static str {
    match *m {
        Method::GET => "GET",
        Method::HEAD => "HEAD",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::DELETE => "DELETE",
        Method::PATCH => "PATCH",
        Method::OPTIONS => "OPTIONS",
        _ => "OTHER",
    }
}

/// Step 2. One `access` line per request and one `wb_http_requests_total` increment, both with the
/// matched route template (or `<unmatched>`). Never the raw path, the query, a header or a body.
pub async fn access_log(State(metrics): State<Arc<Metrics>>, req: Request, next: Next) -> Response {
    let start = Instant::now();
    let method = method_label(req.method());
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| UNMATCHED.to_owned(), |m| m.as_str().to_owned());
    let request_id = req
        .extensions()
        .get::<RequestId>()
        .map_or(Uuid::nil(), |r| r.0);
    let res = next.run(req).await;
    let status = res.status().as_u16();
    metrics.http_request(&route, method, status);
    tracing::info!(
        kind = "access",
        method,
        route = %route,
        status,
        duration_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
        request_id = %request_id,
        "request"
    );
    res
}

/// The Host and Origin rules, built once from `WB_PUBLIC_URL` and the bound port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeRules {
    hosts: Vec<String>,
    origins: Vec<String>,
}

impl EdgeRules {
    pub fn new(config: &Config, listen_port: u16) -> EdgeRules {
        let public = &config.public_url;
        let hosts = vec![
            public.authority(),
            format!("127.0.0.1:{listen_port}"),
            format!("localhost:{listen_port}"),
        ];
        let mut origins = vec![public.origin()];
        if public.is_loopback() {
            // The other loopback form, same scheme and port (a browser on `localhost` for a server
            // configured with `127.0.0.1`).
            for host in ["127.0.0.1", "localhost"] {
                let other = PublicUrl {
                    host: host.to_owned(),
                    ..public.clone()
                };
                origins.push(other.origin());
            }
        }
        EdgeRules { hosts, origins }
    }

    /// Exactly one `Host` header, equal (ASCII case-insensitive) to one served authority.
    pub fn host_allowed(&self, headers: &HeaderMap) -> bool {
        let mut values = headers.get_all(header::HOST).iter();
        let (Some(host), None) = (values.next(), values.next()) else {
            return false;
        };
        host.to_str()
            .is_ok_and(|h| self.hosts.iter().any(|s| s.eq_ignore_ascii_case(h)))
    }

    /// Exactly one `Origin` header equal to an allowed origin. Missing, `null` or other: no.
    pub fn origin_allowed(&self, headers: &HeaderMap) -> bool {
        let mut values = headers.get_all(header::ORIGIN).iter();
        let (Some(origin), None) = (values.next(), values.next()) else {
            return false;
        };
        origin
            .to_str()
            .is_ok_and(|o| self.origins.iter().any(|s| s.eq_ignore_ascii_case(o)))
    }
}

/// Step 3. A `Host` that is not served answers 421, on every route and every method.
pub async fn host_check(State(rules): State<Arc<EdgeRules>>, req: Request, next: Next) -> Response {
    if rules.host_allowed(req.headers()) {
        next.run(req).await
    } else {
        ApiError::misdirected().into_response()
    }
}

/// `Content-Length` above 0, or any `Transfer-Encoding`.
fn has_body(headers: &HeaderMap) -> bool {
    headers.contains_key(header::TRANSFER_ENCODING)
        || headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .is_some_and(|n| n > 0)
}

/// Exactly one `Content-Type`, `application/json` with optional parameters (`charset=utf-8`).
fn is_json(headers: &HeaderMap) -> bool {
    let mut values = headers.get_all(header::CONTENT_TYPE).iter();
    let (Some(ct), None) = (values.next(), values.next()) else {
        return false;
    };
    ct.to_str().is_ok_and(|v| {
        v.split(';')
            .next()
            .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"))
    })
}

/// Step 4. For every method other than GET and HEAD: `Origin` must match (403), and a request with
/// a body must be `application/json` (415). A POST without a body needs no `Content-Type`.
pub async fn origin_and_content_type(
    State(rules): State<Arc<EdgeRules>>,
    req: Request,
    next: Next,
) -> Response {
    if req.method() != Method::GET && req.method() != Method::HEAD {
        if !rules.origin_allowed(req.headers()) {
            return ApiError::origin_mismatch().into_response();
        }
        if has_body(req.headers()) && !is_json(req.headers()) {
            return ApiError::unsupported_media_type().into_response();
        }
    }
    next.run(req).await
}

/// Step 5. A `Content-Length` above 64 KiB answers 413 at once. `ApiBody` enforces the same limit
/// while it reads, for a chunked body.
pub async fn body_limit(req: Request, next: Next) -> Response {
    let too_large = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|n| n > MAX_BODY_BYTES as u64);
    if too_large {
        ApiError::too_large().into_response()
    } else {
        next.run(req).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::state::testing::config;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(
                HeaderName::from_bytes(k.as_bytes()).unwrap(),
                v.parse().unwrap(),
            );
        }
        h
    }

    // `config` needs `WB_TEST_APP_DATABASE_URL` only for the URL text; no connection is made here.
    fn rules(public_url: &str, port: u16) -> EdgeRules {
        EdgeRules::new(&config(public_url, None), port)
    }

    #[test]
    fn host_accepts_the_public_authority_and_both_loopback_forms_with_the_listen_port() {
        let r = rules("https://wb.example.com", 8080);
        for ok in [
            "wb.example.com",
            "127.0.0.1:8080",
            "localhost:8080",
            "WB.Example.COM",
        ] {
            assert!(r.host_allowed(&headers(&[("host", ok)])), "{ok}");
        }
        let local = rules("http://127.0.0.1:3000", 3000);
        assert!(local.host_allowed(&headers(&[("host", "127.0.0.1:3000")])));
        assert!(local.host_allowed(&headers(&[("host", "localhost:3000")])));
    }

    #[test]
    fn host_refuses_other_hosts_ports_missing_and_duplicate_headers() {
        let r = rules("https://wb.example.com:8443", 8080);
        for bad in [
            "evil.example.com",
            "wb.example.com", // the public port is part of the authority
            "127.0.0.1:9999", // not the listen port
            "127.0.0.1",
            "localhost",
            "wb.example.com:8443.evil.com",
            "",
        ] {
            assert!(!r.host_allowed(&headers(&[("host", bad)])), "{bad:?}");
        }
        assert!(!r.host_allowed(&HeaderMap::new()), "no Host header");
        assert!(
            !r.host_allowed(&headers(&[
                ("host", "wb.example.com:8443"),
                ("host", "wb.example.com:8443"),
            ])),
            "two Host headers"
        );
    }

    #[test]
    fn origin_equals_the_public_origin_and_hosted_has_no_loopback_form() {
        let r = rules("https://wb.example.com", 8080);
        assert!(r.origin_allowed(&headers(&[("origin", "https://wb.example.com")])));
        for bad in [
            "http://wb.example.com",
            "https://wb.example.com:443x",
            "https://evil.example.com",
            "https://wb.example.com.evil.com",
            "https://wb.example.com/",
            "http://127.0.0.1:8080",
            "null",
            "",
        ] {
            assert!(!r.origin_allowed(&headers(&[("origin", bad)])), "{bad:?}");
        }
        assert!(!r.origin_allowed(&HeaderMap::new()), "no Origin header");
        assert!(!r.origin_allowed(&headers(&[
            ("origin", "https://wb.example.com"),
            ("origin", "https://wb.example.com"),
        ])));
    }

    #[test]
    fn origin_for_a_loopback_public_url_accepts_the_other_loopback_form_only() {
        let r = rules("http://127.0.0.1:3000", 3000);
        for ok in ["http://127.0.0.1:3000", "http://localhost:3000"] {
            assert!(r.origin_allowed(&headers(&[("origin", ok)])), "{ok}");
        }
        for bad in [
            "https://127.0.0.1:3000", // other scheme
            "http://localhost:3001",  // other port
            "http://127.0.0.1",
            "http://[::1]:3000",
        ] {
            assert!(!r.origin_allowed(&headers(&[("origin", bad)])), "{bad}");
        }
    }

    #[test]
    fn content_type_must_be_json_with_optional_parameters() {
        assert!(is_json(&headers(&[("content-type", "application/json")])));
        assert!(is_json(&headers(&[(
            "content-type",
            "application/json; charset=utf-8"
        )])));
        assert!(is_json(&headers(&[("content-type", "Application/JSON")])));
        for bad in [
            "text/plain",
            "application/jsonx",
            "application/x-www-form-urlencoded",
            "",
        ] {
            assert!(!is_json(&headers(&[("content-type", bad)])), "{bad:?}");
        }
        assert!(!is_json(&HeaderMap::new()));
    }

    #[test]
    fn a_body_is_a_positive_content_length_or_a_transfer_encoding() {
        assert!(!has_body(&HeaderMap::new()));
        assert!(!has_body(&headers(&[("content-length", "0")])));
        assert!(has_body(&headers(&[("content-length", "1")])));
        assert!(has_body(&headers(&[("transfer-encoding", "chunked")])));
    }

    #[test]
    fn method_label_caps_to_the_known_set() {
        assert_eq!(method_label(&Method::GET), "GET");
        assert_eq!(method_label(&Method::OPTIONS), "OPTIONS");
        assert_eq!(method_label(&Method::TRACE), "OTHER");
        assert_eq!(method_label(&Method::from_bytes(b"BREW").unwrap()), "OTHER");
    }
}
