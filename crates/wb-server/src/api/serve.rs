//! Listener and start sequence of `wb-server serve` (docs/specs/WB-003-tasks.md 2.10). It lives in
//! `api/` because binding the listener uses `axum::serve` and CI-02 allows `axum` only here.
//!
//! Every refusal returns before the listener is bound, so `main` exits 1 with nothing listening.

use std::fmt;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::watch;
use wb_domain::entity::{ActorType, AuditOutcome};
use wb_store::audit::NewAudit;
use wb_store::migrate::SchemaStatus;
use wb_store::{Db, StoreError};

use crate::api::router::{Mount, build};
use crate::api::state::AppState;
use crate::api::web::WebRoot;
use crate::config::Config;
use crate::node_gateway::{Gateway, Limits, load_ca};

const CONFIG_ACTION: &str = "install.config_changed";

/// Longest wait for open connections after the shutdown signal (T-7 as changed by the review of
/// part A). A request that is still running then is cut off: the process exits.
const DRAIN_DEADLINE: Duration = Duration::from_secs(30);

/// A start refusal or a listener failure. The text names the cause and never holds the database URL
/// or a secret (`StoreError` prints a SQLSTATE and a constraint name only).
#[derive(Debug)]
pub struct ServeError(String);

impl fmt::Display for ServeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ServeError {}

/// The refusal for a schema that is not current, naming the versions or the migration (3A-02).
fn schema_refusal(status: SchemaStatus) -> Option<String> {
    match status {
        SchemaStatus::Current => None,
        SchemaStatus::Missing => Some(
            "database schema is missing: run `wb-server migrate` with the owner role first".into(),
        ),
        SchemaStatus::Behind { db, binary } => Some(format!(
            "database schema is behind: the database is at migration {db}, this binary needs {binary}; run `wb-server migrate`"
        )),
        SchemaStatus::Ahead { db, binary } => Some(format!(
            "database schema is ahead: the database is at migration {db}, this binary knows up to {binary}; use a newer wb-server"
        )),
        SchemaStatus::ChecksumMismatch { version } => Some(format!(
            "database schema differs from this binary: the checksum of migration {version} does not match the embedded file"
        )),
    }
}

/// The `details` of `install.config_changed` (2.11).
fn switches(config: &Config) -> Value {
    json!({
        "cliLoginEnabled": config.cli_login_enabled,
        "apiKeyToPersonalNodes": config.api_key_to_personal_nodes,
        "apiKeyRelayVerified": config.api_key_relay_verified,
    })
}

/// Appends one `install.config_changed` record (`actor_type` `system`) when the three switches
/// differ from the newest record, or when there is none (3A-31). Returns whether it appended.
async fn record_switches(db: &Db, config: &Config) -> Result<bool, StoreError> {
    let now = switches(config);
    let mut conn = db.client().await?;
    let latest = wb_store::audit::latest_audit(&conn, CONFIG_ACTION).await?;
    if latest.is_some_and(|row| row.details == now) {
        return Ok(false);
    }
    let tx = wb_store::db::begin(&mut conn).await?;
    wb_store::audit::append(
        &tx,
        &NewAudit {
            organization_id: None,
            actor_type: ActorType::System,
            actor_id: None,
            action: CONFIG_ACTION,
            target_type: "installation",
            target_id: None,
            outcome: AuditOutcome::Success,
            correlation_id: None,
            details: now,
            client_ip: None,
        },
    )
    .await?;
    wb_store::db::commit(tx).await?;
    Ok(true)
}

/// Steps 2 and 3 of the start sequence: connect and ping, schema check, install switches.
async fn open_database(config: &Config) -> Result<Db, ServeError> {
    let var = config.database_url_var;
    let failed = |e: StoreError| ServeError(format!("{var}: {e}"));
    let db = Db::connect(config.database_url.expose(), 16)
        .await
        .map_err(failed)?;
    let conn = db.client().await.map_err(failed)?;
    let status = wb_store::migrate::schema_status(&conn)
        .await
        .map_err(|e| ServeError(format!("schema check: {e}")))?;
    if let Some(why) = schema_refusal(status) {
        return Err(ServeError(why));
    }
    // 8A-38: before the first write and before any bind.
    let refusal = wb_store::db::role_refusal(&conn)
        .await
        .map_err(|e| ServeError(format!("{var}: the database role check failed: {e}")))?;
    if let Some(rule) = refusal {
        return Err(ServeError(format!("{var}: the database role {rule}")));
    }
    let off = wb_store::db::limits_off(&conn)
        .await
        .map_err(|e| ServeError(format!("{var}: the time limit check failed: {e}")))?;
    for name in off {
        tracing::warn!(
            kind = "db_limit_off",
            name,
            "the database URL turns a time limit off"
        );
    }
    drop(conn);
    record_switches(&db, config)
        .await
        .map_err(|e| ServeError(format!("{CONFIG_ACTION}: {e}")))?;
    Ok(db)
}

/// Resolves on SIGTERM or SIGINT. Registering a handler can fail; that is a start refusal.
fn shutdown_signal() -> Result<impl Future<Output = ()> + Send + 'static, ServeError> {
    use tokio::signal::unix::{SignalKind, signal};
    let refuse = |e: std::io::Error| ServeError(format!("cannot install the signal handlers: {e}"));
    let mut term = signal(SignalKind::terminate()).map_err(refuse)?;
    let mut int = signal(SignalKind::interrupt()).map_err(refuse)?;
    Ok(async move {
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
        }
    })
}

/// Serves with connect info (`SocketAddr`), so `extract::ClientIp` is the socket peer, until
/// `shutdown` resolves; then it drains the open connections for at most `drain` and returns (a
/// connection that is still busy then is dropped with the server). The deadline starts at the signal.
async fn serve(
    listener: TcpListener,
    app: axum::Router,
    shutdown: impl Future<Output = ()> + Send + 'static,
    drain: Duration,
) -> Result<(), ServeError> {
    let (signalled, signal_seen) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown.await;
        let _ = signalled.send(());
    });
    let deadline = async move {
        // An `Err` means the server ended first; the other branch of the `select!` wins then.
        if signal_seen.await.is_ok() {
            tokio::time::sleep(drain).await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        served = server => served.map_err(|e| ServeError(format!("listener failed: {e}"))),
        () = deadline => {
            tracing::warn!(
                kind = "shutdown_drain_timeout",
                drain_seconds = drain.as_secs(),
                "connections still open after the drain deadline; stopping"
            );
            Ok(())
        }
    }
}

/// One warning when a build with the `failpoints` feature has any failpoint armed.
#[cfg(feature = "failpoints")]
fn warn_armed_failpoints() {
    let armed = wb_store::failpoint::armed_names();
    if !armed.is_empty() {
        tracing::warn!(
            kind = "failpoints_armed",
            failpoints = %armed.join(","),
            "failpoints are armed: this build is for tests only"
        );
    }
}

/// The request body of a node call read whole, or `None` when it is over `limit` or cannot be read.
/// It lives here because `axum` stays in `api/` (CI-02).
pub async fn buffer_body<B>(body: B, limit: usize) -> Option<axum::body::Body>
where
    B: axum::body::HttpBody<Data = axum::body::Bytes> + Send + 'static,
    B::Error: Into<axum::BoxError>,
{
    let bytes = axum::body::to_bytes(axum::body::Body::new(body), limit)
        .await
        .ok()?;
    Some(axum::body::Body::from(bytes))
}

/// Resolves when the shutdown signal has arrived.
async fn signalled(mut stop: watch::Receiver<bool>) {
    let _ = stop.wait_for(|stopped| *stopped).await;
}

/// The start sequence of `serve`. It is `async`: the caller (`main`) owns the Tokio runtime.
/// Returns `Ok` after a SIGTERM or SIGINT and a drain.
pub async fn run(mut config: Config, mounts: Vec<Mount>) -> Result<(), ServeError> {
    #[cfg(feature = "failpoints")]
    warn_armed_failpoints();
    // First, before the database and before the bind: a bad build directory refuses the start (5A-19).
    let web = config
        .web_dir
        .as_deref()
        .map(WebRoot::load)
        .transpose()
        .map_err(ServeError)?;
    let db = open_database(&config).await?;
    let not_configured = || ServeError("the node channel is not configured".into());
    let node = config.node.as_mut().ok_or_else(not_configured)?;
    // The master key leaves the configuration here, so no HTTP handler ever holds it, and it is
    // wiped as soon as the CA is open.
    let master = node.master_key.take().ok_or_else(not_configured)?;
    let node = node.clone();
    let grpc_addr = node.grpc_addr;
    let limits = Limits {
        // At most 256.
        per_address: usize::try_from(node.connections_per_address).unwrap_or(usize::MAX),
        ..Limits::default()
    };
    // Before any bind: a CA that does not open or does not match refuses the start (8A-34).
    let ca = load_ca(&db, &master).await.map_err(ServeError)?;
    drop(master);
    let shutdown = shutdown_signal()?;
    let node_listener = TcpListener::bind(grpc_addr)
        .await
        .map_err(|e| ServeError(format!("WB_GRPC_ADDR: cannot bind: {e}")))?;
    let node_addr = node_listener
        .local_addr()
        .map_err(|e| ServeError(format!("WB_GRPC_ADDR: {e}")))?;
    let listener = TcpListener::bind(config.http_addr)
        .await
        .map_err(|e| ServeError(format!("WB_HTTP_ADDR: cannot bind: {e}")))?;
    let addr = listener
        .local_addr()
        .map_err(|e| ServeError(format!("WB_HTTP_ADDR: {e}")))?;
    let (db_target, public_url) = (db.target().to_owned(), config.public_url.origin());
    let state = AppState::new(db, config, addr.port());
    let state = match web {
        Some(web) => state.with_web(web),
        None => state,
    };
    let gateway =
        Gateway::new(state.db.clone(), ca, node, state.metrics.clone()).map_err(ServeError)?;
    let gateway = Arc::new(gateway);
    let app = build(state.with_node(gateway.clone()), mounts);

    let (stop, stopped) = watch::channel(false);
    tokio::spawn(async move {
        shutdown.await;
        let _ = stop.send(true);
    });
    let node_server = gateway
        .serve(node_listener, limits, signalled(stopped.clone()))
        .map_err(ServeError)?;
    let cut_off = signalled(stopped.clone());
    let node_task = tokio::spawn(async move {
        let done = tokio::select! {
            served = node_server => served,
            () = async { cut_off.await; tokio::time::sleep(DRAIN_DEADLINE).await } => {
                tracing::warn!(
                    kind = "shutdown_drain_timeout",
                    listener = "node",
                    drain_seconds = DRAIN_DEADLINE.as_secs(),
                    "connections still open after the drain deadline; stopping"
                );
                Ok(())
            }
        };
        if let Err(e) = &done {
            tracing::error!(kind = "node_listener_failed", error = %e, "node listener stopped");
        }
        done
    });
    tracing::info!(
        kind = "startup",
        addr = %addr,
        node_addr = %node_addr,
        version = env!("CARGO_PKG_VERSION"),
        public_url = %public_url,
        db = %db_target,
        // T-11: the operator sees that the link to the database is clear text.
        db_tls = "off",
        "wb-server listening"
    );
    serve(listener, app, signalled(stopped), DRAIN_DEADLINE).await?;
    node_task
        .await
        .map_err(|e| ServeError(format!("node listener: {e}")))?
        .map_err(ServeError)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use axum::routing::get;

    use super::*;
    use crate::api::routes::Method;
    use crate::api::state::testing::{app_url, config, ok_handler, state_with};

    #[test]
    fn a_schema_that_is_not_current_is_refused_naming_versions_or_the_migration() {
        assert_eq!(schema_refusal(SchemaStatus::Current), None);
        let behind = schema_refusal(SchemaStatus::Behind { db: 1, binary: 2 }).unwrap();
        assert!(
            behind.contains("behind") && behind.contains('1') && behind.contains('2'),
            "{behind}"
        );
        let ahead = schema_refusal(SchemaStatus::Ahead { db: 3, binary: 2 }).unwrap();
        assert!(
            ahead.contains("ahead") && ahead.contains('3') && ahead.contains('2'),
            "{ahead}"
        );
        let sum = schema_refusal(SchemaStatus::ChecksumMismatch { version: 7 }).unwrap();
        assert!(sum.contains("migration 7"), "{sum}");
        assert!(
            schema_refusal(SchemaStatus::Missing)
                .unwrap()
                .contains("migrate")
        );
    }

    #[test]
    fn the_switch_record_holds_exactly_the_three_values_of_2_11() {
        let c = config("http://127.0.0.1:3000", None);
        assert_eq!(
            switches(&c),
            json!({"cliLoginEnabled": true, "apiKeyToPersonalNodes": false, "apiKeyRelayVerified": false})
        );
    }

    /// 3A-02: the refusal comes before any listener. The base database of the throwaway cluster has
    /// no `schema_migration` table, which is `Missing`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn run_refuses_a_database_without_schema_before_binding() {
        let err = run(config("http://127.0.0.1:3000", None), Vec::new())
            .await
            .expect_err("no schema");
        assert!(err.to_string().contains("schema is missing"), "{err}");
    }

    /// 5A-19: a web directory that cannot load refuses the start before the database is opened
    /// (the base database has no schema: without the early refusal the text would be "schema is
    /// missing") and before any bind. A missing path and a directory without `index.html`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn run_refuses_a_bad_web_dir_first_naming_the_variable() {
        let empty = crate::api::web::testing::TempDir::new();
        for dir in [empty.path().join("nope"), empty.path().to_path_buf()] {
            let mut c = config("http://127.0.0.1:3000", None);
            c.web_dir = Some(dir);
            let text = run(c, Vec::new())
                .await
                .expect_err("bad web dir")
                .to_string();
            assert!(text.starts_with("WB_WEB_DIR: "), "{text}");
            assert!(!text.contains("schema"), "{text}");
        }
    }

    /// An unreachable database exits at start with the variable named and no password (3A-02).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn run_names_the_variable_for_an_unreachable_database_and_hides_the_password() {
        // Port 1 refuses at once (never 5432: that is a developer's own Postgres).
        let config = Config::from_env(&|k| match k {
            "WB_DATABASE_URL" => Some("postgres://u:s3cr3t-pw@127.0.0.1:1/d".to_owned()),
            "WB_PUBLIC_URL" => Some("http://127.0.0.1:3000".to_owned()),
            _ => None,
        })
        .unwrap();
        let err = run(config, Vec::new()).await.expect_err("unreachable");
        let text = err.to_string();
        assert!(text.starts_with("WB_DATABASE_URL: "), "{text}");
        assert!(!text.contains("s3cr3t-pw"));
    }

    /// 8A-37: a later database error names the variable the URL came from, not the path or URL.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn run_names_the_file_variable_when_its_url_does_not_connect() {
        let file = std::env::temp_dir().join(format!("wb-test-url-serve-{}", std::process::id()));
        std::fs::write(&file, "postgres://u:s3cr3t-pw@127.0.0.1:1/d\n").unwrap();
        let config = Config::from_env_for_serve(&|k| match k {
            "WB_DATABASE_URL_FILE" => Some(file.display().to_string()),
            "WB_PUBLIC_URL" => Some("http://127.0.0.1:3000".to_owned()),
            "WB_NODE_GATEWAY_URL" => Some("https://127.0.0.1:8443".to_owned()),
            "WB_MASTER_KEY_FILE" => Some("/not/read/by/run".to_owned()),
            _ => None,
        })
        .unwrap();
        let why = run(config, Vec::new()).await.unwrap_err().to_string();
        std::fs::remove_file(&file).unwrap();
        assert!(why.starts_with("WB_DATABASE_URL_FILE: "), "{why}");
        assert!(
            !why.contains("s3cr3t") && !why.contains("wb-test-url"),
            "{why}"
        );
    }

    /// 8A-38: the owner role is refused before a row is written and before any bind (the port is
    /// taken: a start that reached it would name the listener), naming the variable and the rule.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn run_refuses_the_owner_role_before_any_write_and_any_bind() {
        use crate::node_gateway::testing::TestDb;

        let db = TestDb::create().await;
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = taken.local_addr().unwrap().to_string();
        let config = Config::from_env_for_serve(&|k| match k {
            "WB_DATABASE_URL" => Some(db.owner_url.clone()),
            "WB_PUBLIC_URL" => Some("http://127.0.0.1:3000".to_owned()),
            "WB_HTTP_ADDR" | "WB_GRPC_ADDR" => Some(addr.clone()),
            "WB_NODE_GATEWAY_URL" => Some("https://127.0.0.1:8443".to_owned()),
            "WB_MASTER_KEY_FILE" => Some("/not/read/by/run".to_owned()),
            _ => None,
        })
        .unwrap();
        let why = run(config, Vec::new()).await.unwrap_err().to_string();
        assert_eq!(why, "WB_DATABASE_URL: the database role owns the database");
        assert_eq!(db.count("SELECT count(*) FROM audit_record").await, 0);
        assert_eq!(db.count("SELECT count(*) FROM pki_ca").await, 0);
        db.drop_database().await;
    }

    /// WB-009 2.4: a URL may turn a limit off; the start says which one.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn open_database_warns_about_a_limit_that_the_url_turns_off() {
        use crate::api::state::testing::captured;
        use crate::node_gateway::testing::TestDb;

        let db = TestDb::create().await;
        let open = async |url: String| {
            let mut c = config("http://127.0.0.1:3000", None);
            c.database_url = crate::config::Config::from_env(&|k| match k {
                "WB_DATABASE_URL" => Some(url.clone()),
                "WB_PUBLIC_URL" => Some("http://127.0.0.1:3000".to_owned()),
                _ => None,
            })
            .unwrap()
            .database_url;
            let (log, _second, _guard) = captured();
            drop(open_database(&c).await.expect("open"));
            log.of_kind("db_limit_off")
        };
        assert!(open(db.app_url.clone()).await.is_empty());
        let sep = if db.app_url.contains('?') { '&' } else { '?' };
        let off = format!("{}{sep}options=-c%20statement_timeout%3D0", db.app_url);
        let lines = open(off).await;
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0]
                .iter()
                .any(|(k, v)| k == "name" && v == "statement_timeout"),
            "{lines:?}"
        );
        db.drop_database().await;
    }

    /// 8A-34: the CA is checked before anything binds. Both ports are taken, so a start that
    /// reached a bind names the listener; the control case shows that it does with a good CA.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn run_refuses_a_ca_that_does_not_match_its_fingerprint_before_any_bind() {
        use crate::node_gateway::testing::{TestDb, master};

        let db = TestDb::create().await;
        load_ca(&db.app, &master()).await.expect("CA");
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = taken.local_addr().unwrap().to_string();
        let start = || {
            let mut config = Config::from_env_for_serve(&|k| match k {
                "WB_DATABASE_URL" => Some(db.app_url.clone()),
                "WB_PUBLIC_URL" => Some("http://127.0.0.1:3000".to_owned()),
                "WB_HTTP_ADDR" | "WB_GRPC_ADDR" => Some(addr.clone()),
                "WB_NODE_GATEWAY_URL" => Some("https://127.0.0.1:8443".to_owned()),
                "WB_MASTER_KEY_FILE" => Some("/not/read/by/run".to_owned()),
                _ => None,
            })
            .unwrap();
            config.node.as_mut().unwrap().master_key = Some(master());
            run(config, Vec::new())
        };
        let control = start().await.unwrap_err().to_string();
        assert!(
            control.starts_with("WB_GRPC_ADDR: cannot bind"),
            "{control}"
        );

        db.run("UPDATE pki_ca SET fingerprint_sha256 = repeat('0', 64)")
            .await;
        let why = start().await.unwrap_err().to_string();
        assert!(why.contains("fingerprint"), "{why}");
        db.drop_database().await;
    }

    /// `with_graceful_shutdown` and `into_make_service_with_connect_info::<SocketAddr>()` together:
    /// the handler sees the socket peer, and the server drains and returns `Ok` on the signal.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn serves_with_connect_info_and_stops_on_the_shutdown_future() {
        use crate::api::extract::ClientIp;

        async fn peer(ClientIp(ip): ClientIp) -> String {
            ip.to_string()
        }
        let _ = app_url(); // fail early, naming the variable
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = state_with("http://127.0.0.1:3000", None, port).await;
        let app = build(
            state,
            vec![
                Mount {
                    method: Method::Get,
                    path: "/healthz",
                    handler: get(ok_handler),
                },
                Mount {
                    method: Method::Get,
                    path: "/metrics",
                    handler: get(peer),
                },
            ],
        );
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve(
            listener,
            app,
            async move {
                let _ = stopped.await;
            },
            DRAIN_DEADLINE,
        ));

        let reply = tokio::task::spawn_blocking(move || {
            let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(
                s,
                "GET /metrics HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            let mut text = String::new();
            s.read_to_string(&mut text).unwrap();
            text
        })
        .await
        .unwrap();
        assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
        assert!(
            reply.ends_with("127.0.0.1"),
            "the handler saw the socket peer: {reply}"
        );

        stop.send(()).unwrap();
        server.await.unwrap().expect("drained and returned Ok");
    }

    /// Over a real socket: `GET /` serves the build with its length, `HEAD /` has the same headers and
    /// no body (hyper drops it, 2.3), and a client route is the index too.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_web_build_is_served_over_the_wire_and_head_has_no_body() {
        use crate::api::web::testing::{INDEX, root};

        let (web, _dir) = root();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = state_with("http://127.0.0.1:3000", None, port)
            .await
            .with_web(web);
        let app = build(
            state,
            vec![Mount {
                method: Method::Get,
                path: "/healthz",
                handler: get(ok_handler),
            }],
        );
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve(
            listener,
            app,
            async move {
                let _ = stopped.await;
            },
            DRAIN_DEADLINE,
        ));
        let ask = move |method: &'static str, path: &'static str| {
            tokio::task::spawn_blocking(move || {
                let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
                write!(
                    s,
                    "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                let mut text = String::new();
                s.read_to_string(&mut text).unwrap();
                let (head, body) = text.split_once("\r\n\r\n").expect("a full reply");
                (head.to_ascii_lowercase(), body.to_owned())
            })
        };

        let (head, body) = ask("GET", "/").await.unwrap();
        assert!(head.starts_with("http/1.1 200"), "{head}");
        assert_eq!(body.as_bytes(), INDEX);
        assert!(
            head.contains(&format!("content-length: {}", INDEX.len())),
            "{head}"
        );
        let (client_head, client_body) = ask("GET", "/organizations/x").await.unwrap();
        assert!(client_head.starts_with("http/1.1 200"));
        assert_eq!(client_body, body);

        let (head_head, head_body) = ask("HEAD", "/").await.unwrap();
        assert!(head_head.starts_with("http/1.1 200"), "{head_head}");
        assert!(head_head.contains("content-security-policy: default-src 'self'"));
        assert!(head_head.contains("x-content-type-options: nosniff"));
        assert_eq!(head_body, "");

        stop.send(()).unwrap();
        server.await.unwrap().expect("drained and returned Ok");
    }

    /// A request that never finishes would keep the drain open for ever: after the signal the server
    /// waits at most `drain` (injected here, 300 ms; the real one is `DRAIN_DEADLINE`), then returns
    /// `Ok`. The deadline starts at the signal, not at the start of the server.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_drain_is_cut_off_at_the_deadline() {
        use std::sync::Arc;
        use std::time::Instant;

        let started = Arc::new(tokio::sync::Notify::new());
        let signal = started.clone();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = state_with("http://127.0.0.1:3000", None, port).await;
        let app = build(
            state,
            vec![Mount {
                method: Method::Get,
                path: "/healthz",
                handler: get(move || {
                    let signal = signal.clone();
                    async move {
                        signal.notify_one();
                        std::future::pending::<&'static str>().await
                    }
                }),
            }],
        );
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let drain = Duration::from_millis(300);
        let server = tokio::spawn(serve(
            listener,
            app,
            async move {
                let _ = stopped.await;
            },
            drain,
        ));
        // Keep the connection open with the request inside the handler.
        let mut client = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            client,
            "GET /healthz HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
        )
        .unwrap();
        started.notified().await;

        // Long after the server started and before the signal: nothing is cut.
        assert!(!server.is_finished());
        let signalled_at = Instant::now();
        stop.send(()).unwrap();
        let result = tokio::time::timeout(Duration::from_secs(10), server)
            .await
            .expect("serve returned within 10 s: the deadline works")
            .unwrap();
        assert!(result.is_ok());
        assert!(
            signalled_at.elapsed() >= drain,
            "waited for the drain, not less: {:?}",
            signalled_at.elapsed()
        );
        drop(client);
    }
}
