//! Shared server state and the signed-in caller (docs/specs/WB-003-tasks.md 2.14).

use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use uuid::Uuid;
use wb_store::Db;

use crate::api::auth::password::Hasher;
use crate::api::auth::throttle::Throttle;
use crate::api::error::ApiError;
use crate::config::Config;
use crate::metrics::Metrics;

/// Cheap to clone: every field is shared. `db` is an `Arc` because `wb_store::Db` is not `Clone`.
#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Db>,
    pub config: Arc<Config>,
    pub hasher: Arc<Hasher>,
    pub throttle: Arc<Throttle>,
    pub metrics: Arc<Metrics>,
    /// Port of the bound listener; the Host check accepts `127.0.0.1:<port>` and `localhost:<port>`.
    pub listen_port: u16,
}

impl AppState {
    /// Builds the hasher (one Argon2id hash for the dummy PHC string) and the throttle from the
    /// limits of `config`.
    pub fn new(db: Db, config: Config, listen_port: u16) -> AppState {
        // The config ranges (at most 1 000 000) fit in `u32`; the clamp keeps a future change safe.
        let limit = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
        let throttle = Throttle::new(
            limit(config.login_fail_limit),
            limit(config.login_addr_per_minute),
        );
        AppState {
            db: Arc::new(db),
            config: Arc::new(config),
            hasher: Arc::new(Hasher::new()),
            throttle: Arc::new(throttle),
            metrics: Arc::new(Metrics::new()),
            listen_port,
        }
    }
}

/// The UUIDv7 of a request (2.10 step 1), in the request extensions and in `X-Request-Id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestId(pub Uuid);

/// The signed-in user. The session layer puts it into the request extensions for every route whose
/// permission label needs a session (2.10 step 6).
///
/// `client_ip` and `request_id` are additions to the contract of 2.14: the guard writes the `denied`
/// audit record of 2.11 (socket peer, correlation id) and its signature carries neither.
#[derive(Debug, Clone)]
pub struct Caller {
    pub user_id: Uuid,
    pub email: String,
    pub display_name: String,
    pub is_installation_admin: bool,
    /// `user_session.id` (the SHA-256 of the cookie value, never the cookie value itself).
    pub session_id: String,
    /// The socket peer; `None` only when the server runs without connect info (unit tests).
    pub client_ip: Option<IpAddr>,
    pub request_id: Option<Uuid>,
}

/// A handler asks for a `Caller` as an argument. Without the extension the answer is the error body
/// with 401 (fail closed), not the plain-text 500 of `axum::Extension`.
impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Caller, ApiError> {
        parts
            .extensions
            .get::<Caller>()
            .cloned()
            .ok_or_else(ApiError::unauthenticated)
    }
}

/// Fixtures of the unit tests that go through the router. `wb-server` has no Postgres client of its
/// own, so these tests connect with the app URL of the throwaway cluster to its base database, which
/// no test migrates: no test here ever expects a table to exist.
#[cfg(test)]
pub(crate) mod testing {
    use std::sync::{Arc, Mutex};

    use axum::body::Body;
    use axum::http::{Request, Response};
    use axum::response::IntoResponse;
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Metadata, Subscriber};

    use super::*;

    pub const APP_VAR: &str = "WB_TEST_APP_DATABASE_URL";

    /// The URL from the environment. A missing variable fails the test; so does a host that is not
    /// loopback or port 5432 (a developer's own cluster). Nothing here prints the URL.
    pub fn app_url() -> String {
        let url = std::env::var(APP_VAR).unwrap_or_else(|_| {
            panic!(
                "{APP_VAR} is not set: source the file that `scripts/pg-test-cluster.sh env` prints"
            )
        });
        let authority = url
            .split_once("://")
            .and_then(|(_, rest)| rest.split('/').next())
            .unwrap_or("");
        let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let (host, port) = host_port
            .rsplit_once(':')
            .unwrap_or_else(|| panic!("{APP_VAR}: no explicit port"));
        assert!(
            matches!(host, "127.0.0.1" | "localhost"),
            "{APP_VAR}: host is not local"
        );
        assert_ne!(port, "5432", "{APP_VAR}: port 5432 is refused");
        url
    }

    pub fn config(public_url: &str, metrics_token: Option<&str>) -> Config {
        let url = app_url();
        Config::from_env(&|k| match k {
            "WB_DATABASE_URL" => Some(url.clone()),
            "WB_PUBLIC_URL" => Some(public_url.to_owned()),
            "WB_METRICS_TOKEN" => metrics_token.map(str::to_owned),
            _ => None,
        })
        .expect("test configuration")
    }

    /// Public URL `http://127.0.0.1:3000`, listen port 3000, no metrics token.
    pub async fn state() -> AppState {
        state_with("http://127.0.0.1:3000", None, 3000).await
    }

    pub async fn state_with(
        public_url: &str,
        metrics_token: Option<&str>,
        listen_port: u16,
    ) -> AppState {
        let config = config(public_url, metrics_token);
        let db = Db::connect(config.database_url.expose(), 2)
            .await
            .unwrap_or_else(|e| panic!("test database: {e}"));
        AppState::new(db, config, listen_port)
    }

    /// A request with the headers of a browser on the local origin. `Origin` is added for every
    /// method other than GET; no `Content-Type` and no body.
    pub fn request(method: &str, uri: &str) -> axum::http::request::Builder {
        let b = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1:3000");
        if method == "GET" || method == "HEAD" {
            b
        } else {
            b.header("origin", "http://127.0.0.1:3000")
        }
    }

    pub fn empty(b: axum::http::request::Builder) -> Request<Body> {
        b.body(Body::empty()).expect("request")
    }

    pub async fn body_json(res: Response<Body>) -> serde_json::Value {
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .expect("body");
        serde_json::from_slice(&bytes).expect("a JSON body")
    }

    /// `(code, field)` of an error body.
    pub async fn error_code(res: Response<Body>) -> String {
        body_json(res).await["error"]["code"]
            .as_str()
            .expect("an error body")
            .to_owned()
    }

    pub async fn ok_handler() -> impl IntoResponse {
        "ok"
    }

    /// Events captured by a thread-local subscriber: each event is its fields as
    /// `name=value` strings. A test calls `tracing::subscriber::set_default` and awaits inline, so
    /// the layers run on this thread.
    /// One event: its `(name, value)` fields.
    pub type CapturedEvent = Vec<(String, String)>;

    #[derive(Clone, Default)]
    pub struct Capture(pub Arc<Mutex<Vec<CapturedEvent>>>);

    struct Fields(Vec<(String, String)>);

    impl Visit for Fields {
        fn record_debug(&mut self, f: &Field, v: &dyn std::fmt::Debug) {
            self.0.push((f.name().to_owned(), format!("{v:?}")));
        }
        fn record_str(&mut self, f: &Field, v: &str) {
            self.0.push((f.name().to_owned(), v.to_owned()));
        }
    }

    impl Subscriber for Capture {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut fields = Fields(Vec::new());
            event.record(&mut fields);
            self.0.lock().unwrap().push(fields.0);
        }
    }

    impl Capture {
        /// The events whose `kind` field is `kind`.
        pub fn of_kind(&self, kind: &str) -> Vec<Vec<(String, String)>> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .filter(|e| e.iter().any(|(k, v)| k == "kind" && v == kind))
                .cloned()
                .collect()
        }
    }

    pub fn field<'a>(event: &'a [(String, String)], name: &str) -> &'a str {
        event
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
            .unwrap_or_else(|| panic!("no field {name}"))
    }
}
