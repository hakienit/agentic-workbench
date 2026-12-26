//! Request extractors and the JSON response helper (docs/specs/WB-003-tasks.md 2.12).
//! No `axum::Json` and no `axum::extract::Query`: bodies are parsed from raw bytes after the
//! permission check, and the two query keys are parsed by hand.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{ConnectInfo, FromRequest, FromRequestParts, RawPathParams, Request};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Serialize;
use serde::de::DeserializeOwned;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;

use crate::api::error::ApiError;

/// Body limit of 2.10 step 5 (T-7).
pub const MAX_BODY_BYTES: usize = 64 * 1024;
/// Time a client has to deliver the whole body once the handler asks for it (a stalled upload holds
/// a connection and a task). On expiry the answer is 400.
pub const BODY_READ_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 200;

/// A response with a JSON body. A serialisation failure answers 500.
pub fn json_response<T: Serialize>(status: StatusCode, body: &T) -> Response {
    match serde_json::to_vec(body) {
        Ok(bytes) => {
            let mut res = (status, bytes).into_response();
            res.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            res
        }
        Err(e) => {
            tracing::error!(kind = "serialize_error", error = %e, "response body not serialisable");
            ApiError::internal().into_response()
        }
    }
}

/// A stored time as RFC 3339. A time that cannot be shown (outside years 0 to 9999) is a
/// stored-data fault: 500, not a wrong body.
pub fn rfc3339(t: OffsetDateTime) -> Result<String, ApiError> {
    t.format(&Rfc3339)
        .map_err(|_| ApiError::internal_logged("stored time not formattable"))
}

/// The raw request body, at most 64 KiB. It is parsed by the handler after `guard::check`, so
/// a caller without the permission never learns whether the body had the right shape.
pub struct ApiBody(Bytes);

impl<S: Send + Sync> FromRequest<S> for ApiBody {
    type Rejection = ApiError;

    async fn from_request(req: Request<Body>, _: &S) -> Result<ApiBody, ApiError> {
        read_body(req, BODY_READ_TIMEOUT).await
    }
}

/// Reads at most 64 KiB, within `timeout`: 413 beyond the limit (declared or counted), 400 when the
/// body does not arrive in time or cannot be read.
async fn read_body(req: Request<Body>, timeout: Duration) -> Result<ApiBody, ApiError> {
    let declared = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > MAX_BODY_BYTES as u64) {
        return Err(ApiError::too_large());
    }
    let read = tokio::time::timeout(timeout, to_bytes(req.into_body(), MAX_BODY_BYTES)).await;
    match read {
        Err(_) => {
            tracing::warn!(kind = "body_timeout", "request body not received in time");
            Err(ApiError::invalid(
                None,
                "request body was not received in time",
            ))
        }
        Ok(Ok(b)) => Ok(ApiBody(b)),
        Ok(Err(e)) => {
            // http-body-util's `LengthLimitError` is not nameable here (no direct dependency).
            let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(&e);
            while let Some(err) = cur {
                if err.to_string() == "length limit exceeded" {
                    return Err(ApiError::too_large());
                }
                cur = err.source();
            }
            Err(ApiError::invalid(None, "request body could not be read"))
        }
    }
}

impl ApiBody {
    /// Syntax error, wrong type or invalid UTF-8: 400 without `field`. `unknown field` and
    /// `missing field`: 400 with the name serde reports.
    // ponytail: the field name is taken from serde's message text (`unknown field `x``); a
    // structured error path needs `serde_path_to_error`, add it if the message format changes.
    pub fn parse<T: DeserializeOwned>(&self) -> Result<T, ApiError> {
        // Every body type is an object. serde would also read a JSON array as a struct
        // (`[true]` for `{"accepted": true}`), so the first byte decides before it does.
        if self.0.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
            return Err(ApiError::invalid(
                None,
                "body is not valid JSON for this route",
            ));
        }
        serde_json::from_slice::<T>(&self.0).map_err(|e| {
            let msg = e.to_string();
            if let Some(f) = quoted_after(&msg, "unknown field `") {
                ApiError::invalid(f, "unknown field")
            } else if let Some(f) = quoted_after(&msg, "missing field `") {
                ApiError::invalid(f, "missing field")
            } else {
                ApiError::invalid(None, "body is not valid JSON for this route")
            }
        })
    }
}

/// The name between the backticks after `prefix`, when `msg` starts with it. The outer `Option`
/// says the prefix matched. A name that is long or holds anything but `[A-Za-z0-9_.-]` is client
/// text, not a DTO field: it is dropped, so the response never echoes arbitrary input.
fn quoted_after<'a>(msg: &'a str, prefix: &str) -> Option<Option<&'a str>> {
    let rest = msg.strip_prefix(prefix)?;
    let name = rest.split('`').next().unwrap_or("");
    let safe = !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
    Some(safe.then_some(name))
}

/// `limit` and `cursor` of a list route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageQuery {
    pub limit: i64,
    pub cursor: Option<String>,
}

impl PageQuery {
    /// Split on `&`, each pair on the first `=`. Other keys are ignored. A key given twice, an
    /// empty value, or a value with `%` or `+` (no percent-decoding is done) is 400 with that key
    /// as `field`.
    pub fn from_uri(uri: &Uri) -> Result<PageQuery, ApiError> {
        let (mut limit, mut cursor) = (None::<&str>, None::<&str>);
        for pair in uri.query().unwrap_or("").split('&') {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let (slot, field) = match key {
                "limit" => (&mut limit, "limit"),
                "cursor" => (&mut cursor, "cursor"),
                _ => continue,
            };
            if slot.is_some() {
                return Err(ApiError::invalid(Some(field), "given more than once"));
            }
            if value.is_empty() || value.contains(['%', '+']) {
                return Err(ApiError::invalid(
                    Some(field),
                    "has an empty or encoded value",
                ));
            }
            *slot = Some(value);
        }
        let limit = match limit {
            None => DEFAULT_LIMIT,
            Some(v) => v
                .bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| v.parse::<i64>().ok())
                .flatten()
                .filter(|n| (1..=MAX_LIMIT).contains(n))
                .ok_or_else(|| {
                    ApiError::invalid(Some("limit"), "must be a number from 1 to 200")
                })?,
        };
        Ok(PageQuery {
            limit,
            cursor: cursor.map(str::to_owned),
        })
    }

    fn cursor_bytes<const N: usize>(&self) -> Result<Option<[u8; N]>, ApiError> {
        let Some(c) = &self.cursor else {
            return Ok(None);
        };
        URL_SAFE_NO_PAD
            .decode(c)
            .ok()
            .and_then(|v| <[u8; N]>::try_from(v).ok())
            .map(Some)
            .ok_or_else(|| ApiError::invalid(Some("cursor"), "is not a cursor of this list"))
    }

    /// For id-ordered lists: base64url without padding of the 16 bytes of a UUID.
    pub fn uuid_cursor(&self) -> Result<Option<Uuid>, ApiError> {
        Ok(self.cursor_bytes::<16>()?.map(Uuid::from_bytes))
    }

    /// For the audit list: base64url without padding of a `chain_seq` as 8 bytes big-endian.
    /// A negative value is not a sequence number.
    pub fn seq_cursor(&self) -> Result<Option<i64>, ApiError> {
        match self.cursor_bytes::<8>()?.map(i64::from_be_bytes) {
            Some(n) if n < 0 => Err(ApiError::invalid(
                Some("cursor"),
                "is not a cursor of this list",
            )),
            other => Ok(other),
        }
    }

    /// `nextCursor`: present only when the page is full, and is the cursor of the last item.
    pub fn next_cursor<T>(
        &self,
        items: &[T],
        cursor_of: impl FnOnce(&T) -> String,
    ) -> Option<String> {
        if items.len() as i64 == self.limit {
            items.last().map(cursor_of)
        } else {
            None
        }
    }
}

pub fn encode_uuid_cursor(id: Uuid) -> String {
    URL_SAFE_NO_PAD.encode(id.as_bytes())
}

pub fn encode_seq_cursor(seq: i64) -> String {
    URL_SAFE_NO_PAD.encode(seq.to_be_bytes())
}

/// The `N` path parameters of a route, in path order, each parsed as a UUID. A value that is not
/// a UUID, a wrong parameter count, or any rejection is 404: the object cannot exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdPath<const N: usize>(pub [Uuid; N]);

impl<S: Send + Sync, const N: usize> FromRequestParts<S> for IdPath<N> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        let raw = RawPathParams::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::not_found())?;
        let ids: Vec<Uuid> = raw
            .iter()
            .map(|(_, v)| Uuid::parse_str(v))
            .collect::<Result<_, _>>()
            .map_err(|_| ApiError::not_found())?;
        <[Uuid; N]>::try_from(ids)
            .map(IdPath)
            .map_err(|_| ApiError::not_found())
    }
}

/// The socket peer (the listener is served with connect info, 2.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientIp(pub IpAddr);

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        ConnectInfo::<SocketAddr>::from_request_parts(parts, state)
            .await
            .map(|ConnectInfo(a)| ClientIp(a.ip()))
            .map_err(|_| {
                tracing::error!(kind = "no_connect_info", "request without connect info");
                ApiError::internal()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::routing::get;
    use serde::Deserialize;
    use tower::ServiceExt;

    #[test]
    fn rfc3339_shows_a_time_and_answers_500_for_one_outside_the_format() {
        assert_eq!(
            rfc3339(OffsetDateTime::UNIX_EPOCH).unwrap(),
            "1970-01-01T00:00:00Z"
        );
        // RFC 3339 has four year digits and no sign: year -1 cannot be shown.
        let far = OffsetDateTime::from_unix_timestamp(-62_167_219_201).unwrap();
        assert_eq!(rfc3339(far).unwrap_err(), ApiError::internal());
    }

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(deny_unknown_fields)]
    struct Dto {
        slug: String,
        n: Option<u32>,
    }

    fn body(s: impl Into<Vec<u8>>) -> ApiBody {
        ApiBody(Bytes::from(s.into()))
    }

    fn q(query: &str) -> Result<PageQuery, ApiError> {
        PageQuery::from_uri(&format!("/x?{query}").parse().unwrap())
    }

    fn field(e: ApiError) -> Option<String> {
        assert_eq!((e.status.as_u16(), e.code), (400, "input.invalid"));
        e.field
    }

    // ---- ApiBody::parse ----

    #[test]
    fn parse_accepts_a_valid_body() {
        let d: Dto = body(r#"{"slug":"a"}"#).parse().unwrap();
        assert_eq!(
            d,
            Dto {
                slug: "a".into(),
                n: None
            }
        );
    }

    #[test]
    fn parse_unknown_field_names_the_field() {
        let e = body(r#"{"slug":"a","organizationId":"x"}"#)
            .parse::<Dto>()
            .unwrap_err();
        assert_eq!(field(e).as_deref(), Some("organizationId"));
    }

    #[test]
    fn parse_missing_field_names_the_field() {
        let e = body("{}").parse::<Dto>().unwrap_err();
        assert_eq!(field(e).as_deref(), Some("slug"));
    }

    #[test]
    fn parse_unknown_field_with_unsafe_name_is_not_echoed() {
        let long = format!(r#"{{"slug":"a","{}":1}}"#, "x".repeat(65));
        for b in [
            r#"{"slug":"a","a b":1}"#.to_owned(),
            r#"{"slug":"a","<script>":1}"#.to_owned(),
            long,
        ] {
            let e = body(b).parse::<Dto>().unwrap_err();
            assert_eq!(e.message, "unknown field");
            assert_eq!(field(e), None);
        }
    }

    #[test]
    fn parse_syntax_type_and_utf8_errors_have_no_field() {
        let invalid_utf8: &[u8] = b"{\"slug\":\"\xff\"}";
        for b in [
            &b""[..],
            b"not json",
            br#"{"slug":1}"#,
            br#"{"slug":"a","n":"x"}"#,
            b"[]",
            invalid_utf8,
        ] {
            let e = body(b).parse::<Dto>().unwrap_err();
            assert_eq!(
                e.message,
                "body is not valid JSON for this route",
                "{:?}",
                String::from_utf8_lossy(b)
            );
            assert_eq!(field(e), None);
        }
    }

    /// A struct body is a JSON object: serde alone would read `[true]` or `["a"]` as a struct too.
    #[test]
    fn parse_refuses_every_body_that_is_not_an_object() {
        #[derive(Debug, Deserialize)]
        #[serde(deny_unknown_fields)]
        struct One {
            accepted: bool,
        }
        for b in [
            "[true]",
            " [true]",
            "[]",
            "true",
            "false",
            "null",
            "1",
            "-1.5",
            "\"a\"",
            "\"{}\"",
            "[{\"accepted\":true}]",
        ] {
            let e = body(b).parse::<One>().unwrap_err();
            assert_eq!(e.message, "body is not valid JSON for this route", "{b}");
            assert_eq!(field(e), None, "{b}");
        }
        // The same words are accepted as an object, also with white space before it.
        assert!(
            body(" \r\n\t{\"accepted\": true}")
                .parse::<One>()
                .unwrap()
                .accepted
        );
    }

    // ---- ApiBody extractor ----

    async fn read(req: Request<Body>) -> Result<ApiBody, ApiError> {
        ApiBody::from_request(req, &()).await
    }

    #[tokio::test]
    async fn extractor_reads_up_to_the_limit_and_refuses_beyond() {
        let ok = read(Request::new(Body::from(vec![b'a'; MAX_BODY_BYTES])))
            .await
            .unwrap();
        assert_eq!(ok.0.len(), MAX_BODY_BYTES);
        let e = read(Request::new(Body::from(vec![b'a'; MAX_BODY_BYTES + 1])))
            .await
            .err()
            .unwrap();
        assert_eq!(e.status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(e.code, "request.too_large");
    }

    #[tokio::test]
    async fn extractor_refuses_a_large_content_length_without_reading() {
        let req = Request::builder()
            .header(header::CONTENT_LENGTH, (MAX_BODY_BYTES + 1).to_string())
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            read(req).await.err().unwrap().status,
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }

    // ---- over a socket: chunked bodies and stalled bodies ----

    /// Serves `app` on a loopback port, sends `request` as raw bytes, and returns what the server
    /// answered up to the close (`Connection: close` is in every request). Read errors after some
    /// bytes arrived are ignored: a server that answers early may reset the rest of the upload.
    async fn raw_http(app: Router, request: Vec<Vec<u8>>) -> String {
        use std::io::{Read, Write};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let reply = tokio::task::spawn_blocking(move || {
            let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            for part in &request {
                if s.write_all(part).is_err() {
                    break;
                }
            }
            let mut out = Vec::new();
            let _ = s.read_to_end(&mut out);
            String::from_utf8_lossy(&out).into_owned()
        })
        .await
        .unwrap();
        server.abort();
        reply
    }

    async fn api_body_handler(_: ApiBody) -> StatusCode {
        StatusCode::NO_CONTENT
    }

    fn chunk(n: usize) -> Vec<u8> {
        let mut c = format!("{n:x}\r\n").into_bytes();
        c.extend(std::iter::repeat_n(b'a', n));
        c.extend_from_slice(b"\r\n");
        c
    }

    const CHUNKED_HEAD: &[u8] =
        b"POST / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";

    /// No `Content-Length` to refuse at once: the limit is counted while the chunks arrive.
    #[tokio::test]
    async fn a_chunked_body_over_64_kib_answers_413() {
        let app = Router::new().route("/", axum::routing::post(api_body_handler));
        let reply = raw_http(
            app,
            vec![
                CHUNKED_HEAD.to_vec(),
                chunk(40_000),
                chunk(40_000),
                b"0\r\n\r\n".to_vec(),
            ],
        )
        .await;
        assert!(reply.starts_with("HTTP/1.1 413"), "{reply}");
        assert!(reply.contains("request.too_large"), "{reply}");
    }

    #[tokio::test]
    async fn a_chunked_body_within_the_limit_is_read() {
        let app = Router::new().route("/", axum::routing::post(api_body_handler));
        let reply = raw_http(
            app,
            vec![
                CHUNKED_HEAD.to_vec(),
                chunk(20_000),
                chunk(20_000),
                b"0\r\n\r\n".to_vec(),
            ],
        )
        .await;
        assert!(reply.starts_with("HTTP/1.1 204"), "{reply}");
    }

    /// The body is announced and never completed: the read gives up (here after 150 ms, the real
    /// limit is `BODY_READ_TIMEOUT`) and answers 400 with the fixed text.
    #[tokio::test]
    async fn a_stalled_body_times_out_with_400() {
        let app = Router::new().route(
            "/",
            axum::routing::post(|req: Request<Body>| async move {
                read_body(req, Duration::from_millis(150))
                    .await
                    .map(|_| StatusCode::NO_CONTENT)
            }),
        );
        let reply = raw_http(
            app,
            vec![
                b"POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 10\r\nConnection: close\r\n\r\nabc"
                    .to_vec(),
            ],
        )
        .await;
        assert!(reply.starts_with("HTTP/1.1 400"), "{reply}");
        assert!(
            reply.contains("request body was not received in time"),
            "{reply}"
        );
        assert!(!reply.contains("abc"), "the body is not echoed: {reply}");
    }

    #[test]
    fn the_body_timeout_is_10_seconds() {
        assert_eq!(BODY_READ_TIMEOUT, Duration::from_secs(10));
    }

    // ---- json_response ----

    #[tokio::test]
    async fn json_response_sets_status_and_content_type() {
        let res = json_response(StatusCode::CREATED, &serde_json::json!({"a": 1}));
        assert_eq!(res.status(), StatusCode::CREATED);
        assert_eq!(res.headers()[header::CONTENT_TYPE], "application/json");
        let b = to_bytes(res.into_body(), 64).await.unwrap();
        assert_eq!(&b[..], br#"{"a":1}"#);
    }

    #[tokio::test]
    async fn json_response_serialisation_failure_is_500() {
        struct Bad;
        impl Serialize for Bad {
            fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
                Err(serde::ser::Error::custom("no"))
            }
        }
        let res = json_response(StatusCode::OK, &Bad);
        assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    // ---- PageQuery ----

    #[test]
    fn page_defaults_and_bounds() {
        assert_eq!(
            PageQuery::from_uri(&"/x".parse().unwrap()).unwrap(),
            PageQuery {
                limit: 50,
                cursor: None
            }
        );
        assert_eq!(q("").unwrap().limit, 50);
        assert_eq!(q("limit=1").unwrap().limit, 1);
        assert_eq!(q("limit=200").unwrap().limit, 200);
        for bad in [
            "limit=0",
            "limit=201",
            "limit=-1",
            "limit=+5",
            "limit=1.5",
            "limit=abc",
            "limit=",
            "limit",
            "limit=99999999999999999999",
            "limit=%35",
            "limit=1&limit=2",
        ] {
            assert_eq!(
                field(q(bad).unwrap_err()).as_deref(),
                Some("limit"),
                "{bad}"
            );
        }
    }

    #[test]
    fn page_ignores_other_keys_and_empty_pairs() {
        assert_eq!(q("a=1&&b&limit=7&c=%zz").unwrap().limit, 7);
    }

    #[test]
    fn page_cursor_rules() {
        let c = encode_uuid_cursor(Uuid::from_u128(7));
        assert_eq!(
            q(&format!("cursor={c}")).unwrap().cursor.as_deref(),
            Some(c.as_str())
        );
        for bad in [
            "cursor=",
            "cursor",
            "cursor=a%2Bb",
            "cursor=a+b",
            "cursor=a&cursor=b",
        ] {
            assert_eq!(
                field(q(bad).unwrap_err()).as_deref(),
                Some("cursor"),
                "{bad}"
            );
        }
    }

    #[test]
    fn uuid_cursor_round_trips_and_refuses_wrong_shapes() {
        let id = Uuid::from_u128(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef);
        let c = encode_uuid_cursor(id);
        assert_eq!(c.len(), 22);
        assert_eq!(
            q(&format!("cursor={c}")).unwrap().uuid_cursor().unwrap(),
            Some(id)
        );
        assert_eq!(q("").unwrap().uuid_cursor().unwrap(), None);
        let padded = format!("{c}==");
        for bad in [
            encode_seq_cursor(5),
            "AAAA".to_owned(),
            "!!!!".to_owned(),
            padded,
            format!("{c}A"),
        ] {
            let e = q(&format!("cursor={bad}"))
                .unwrap()
                .uuid_cursor()
                .unwrap_err();
            assert_eq!(field(e).as_deref(), Some("cursor"), "{bad}");
        }
    }

    #[test]
    fn seq_cursor_round_trips_and_refuses_wrong_shapes() {
        let c = encode_seq_cursor(1234);
        assert_eq!(c.len(), 11);
        assert_eq!(
            q(&format!("cursor={c}")).unwrap().seq_cursor().unwrap(),
            Some(1234)
        );
        assert_eq!(q("").unwrap().seq_cursor().unwrap(), None);
        for bad in [
            encode_uuid_cursor(Uuid::nil()),
            encode_seq_cursor(-1),
            "AA".to_owned(),
        ] {
            let e = q(&format!("cursor={bad}"))
                .unwrap()
                .seq_cursor()
                .unwrap_err();
            assert_eq!(field(e).as_deref(), Some("cursor"), "{bad}");
        }
    }

    #[test]
    fn next_cursor_only_on_a_full_page() {
        let p = q("limit=2").unwrap();
        assert_eq!(
            p.next_cursor(&[1, 2], |n| n.to_string()).as_deref(),
            Some("2")
        );
        assert_eq!(p.next_cursor(&[1], |n| n.to_string()), None);
        assert_eq!(p.next_cursor::<i32>(&[], |n| n.to_string()), None);
    }

    // ---- IdPath, ClientIp ----

    async fn ids2(IdPath([a, b]): IdPath<2>) -> String {
        format!("{a} {b}")
    }
    async fn ids1(IdPath([a]): IdPath<1>) -> String {
        a.to_string()
    }

    async fn status_of(path: &str) -> StatusCode {
        let app = Router::new()
            .route("/one/{a}", get(ids1))
            .route("/two/{a}/x/{b}", get(ids2))
            .route("/mismatch/{a}/{b}", get(ids1));
        app.oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn id_path_parses_uuids_and_answers_404_otherwise() {
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        assert_eq!(status_of(&format!("/one/{a}")).await, StatusCode::OK);
        assert_eq!(status_of(&format!("/two/{a}/x/{b}")).await, StatusCode::OK);
        assert_eq!(status_of("/one/not-a-uuid").await, StatusCode::NOT_FOUND);
        assert_eq!(
            status_of(&format!("/two/{a}/x/7")).await,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            status_of(&format!("/mismatch/{a}/{b}")).await,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn client_ip_is_the_connect_info_peer_and_500_without_it() {
        async fn h(ClientIp(ip): ClientIp) -> String {
            ip.to_string()
        }
        let app = || Router::new().route("/", get(h));
        let mut req = Request::get("/").body(Body::empty()).unwrap();
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([10, 1, 2, 3], 4000))));
        let res = app().oneshot(req).await.unwrap();
        assert_eq!(to_bytes(res.into_body(), 64).await.unwrap(), "10.1.2.3");
        let res = app()
            .oneshot(Request::get("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }
}
