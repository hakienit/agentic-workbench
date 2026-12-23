//! The node gateway (docs/specs/WB-008-tasks.md 2.9): the CA, the mTLS listener of the daemons and
//! the only writers of the node and event tables (CI-03).

pub mod admin;
mod enroll;
mod layer;
mod pki;
mod service;

use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::{Sleep, sleep};
use tonic::codegen::tokio_stream::Stream;
use tonic::transport::server::Connected;
use tonic::transport::{Certificate, Identity, Server, ServerTlsConfig};
use uuid::Uuid;
use wb_proto::pb::node_gateway_server::NodeGatewayServer;
use wb_store::audit::NewAudit;
use wb_store::db::Tx;
use wb_store::{Db, StoreError};

use crate::api::auth::throttle::Throttle;
use crate::api::guard::DenyWindow;
use crate::config::{GatewayUrl, MasterKey};
use crate::metrics::Metrics;

/// `Enroll` calls per minute and address (/64 for IPv6), T-6.
const ENROLL_PER_MINUTE: u32 = 10;
/// Largest message of a stream (`Connect`, 2.13). `Enroll` has its own body cap in `layer`.
const MAX_STREAM_MESSAGE: usize = 4 * 1024 * 1024;
/// ADR-0002.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(60);
const KEEPALIVE_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_STREAMS_PER_CONNECTION: u32 = 32;
/// Life of a node certificate (fixed at P0).
const NODE_CERT_DAYS: i64 = 7;

/// The limits of the node listener (2.13). Tests shorten them.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub handshake: Duration,
    pub connections: usize,
    /// A connection on which no request has shown a node certificate is closed after this.
    pub uncertified: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            handshake: Duration::from_secs(10),
            connections: 256,
            uncertified: Duration::from_secs(30),
        }
    }
}

// ---- the connections of the listener ----

/// What a request knows about its connection (inside `TlsConnectInfo`).
#[derive(Debug, Clone)]
pub struct NodeConnInfo {
    pub peer: Option<SocketAddr>,
    /// Set by the layer once a request of this connection showed a node certificate.
    pub certified: Arc<AtomicBool>,
}

/// A TCP connection that holds one of the slots and ends at its deadline unless certified.
struct NodeStream {
    tcp: TcpStream,
    info: NodeConnInfo,
    deadline: Pin<Box<Sleep>>,
    _slot: OwnedSemaphorePermit,
}

impl NodeStream {
    fn check_deadline(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        if !self.info.certified.load(Ordering::Relaxed)
            && self.deadline.as_mut().poll(cx).is_ready()
        {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}

impl AsyncRead for NodeStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.check_deadline(cx)?;
        Pin::new(&mut self.tcp).poll_read(cx, buf)
    }
}

impl AsyncWrite for NodeStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.check_deadline(cx)?;
        Pin::new(&mut self.tcp).poll_write(cx, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_shutdown(cx)
    }
}

impl Connected for NodeStream {
    type ConnectInfo = NodeConnInfo;

    fn connect_info(&self) -> NodeConnInfo {
        self.info.clone()
    }
}

/// Accepts up to `connections` at once; more are closed at accept and counted.
struct Incoming {
    listener: TcpListener,
    slots: Arc<Semaphore>,
    uncertified: Duration,
    metrics: Arc<Metrics>,
    /// Set after a failed accept, so that a lasting error does not spin.
    pause: Option<Pin<Box<Sleep>>>,
}

impl Stream for Incoming {
    type Item = Result<NodeStream, io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            if let Some(pause) = self.pause.as_mut() {
                ready!(pause.as_mut().poll(cx));
                self.pause = None;
            }
            match ready!(self.listener.poll_accept(cx)) {
                Err(e) => {
                    tracing::warn!(kind = "node_accept_failed", error = %e, "accept failed");
                    self.pause = Some(Box::pin(sleep(Duration::from_millis(100))));
                }
                Ok((tcp, peer)) => match self.slots.clone().try_acquire_owned() {
                    Err(_) => self.metrics.node_connection_refused(),
                    Ok(slot) => {
                        let _ = tcp.set_nodelay(true);
                        return Poll::Ready(Some(Ok(NodeStream {
                            tcp,
                            info: NodeConnInfo {
                                peer: Some(peer),
                                certified: Arc::new(AtomicBool::new(false)),
                            },
                            deadline: Box::pin(sleep(self.uncertified)),
                            _slot: slot,
                        })));
                    }
                },
            }
        }
    }
}

// ---- the gateway ----

/// Loads the CA, or makes it when there is none (ADR-0026 point 1), and always opens and checks the
/// row that is stored, also the one this call made. `Err` names the cause, never a value.
pub async fn load_ca(db: &Db, master: &MasterKey) -> Result<pki::Ca, String> {
    let store = |e: StoreError| format!("node CA: {e}");
    let conn = db.client().await.map_err(store)?;
    let active = wb_store::nodes::get_active_ca(&conn).await.map_err(store)?;
    drop(conn);
    let (row, created) = match active {
        Some(row) => (row, false),
        None => {
            let new = pki::candidate(master.as_bytes()).map_err(|e| format!("node CA: {e}"))?;
            let mut conn = db.client().await.map_err(store)?;
            let tx = wb_store::db::begin(&mut conn).await.map_err(store)?;
            let made = wb_store::nodes::insert_ca_if_absent(
                &tx,
                &wb_store::nodes::NewPkiCa {
                    id: new.id,
                    cert_pem: &new.cert_pem,
                    fingerprint_sha256: &new.fingerprint_sha256,
                    key_ciphertext: &new.key_ciphertext,
                    wrapped_dek: &new.wrapped_dek,
                    key_id: &new.key_id,
                    not_after: new.not_after,
                },
            )
            .await
            .map_err(store)?;
            wb_store::db::commit(tx).await.map_err(store)?;
            made
        }
    };
    let ca = pki::open_ca(
        master.as_bytes(),
        &pki::Stored {
            id: row.id,
            cert_pem: &row.cert_pem,
            fingerprint_sha256: &row.fingerprint_sha256,
            key_ciphertext: &row.key_ciphertext,
            wrapped_dek: &row.wrapped_dek,
            key_id: &row.key_id,
        },
    )
    .map_err(|e| format!("node CA: {e}"))?;
    if created {
        tracing::info!(
            kind = "node_ca_created",
            fingerprint_sha256 = ca.fingerprint(),
            "created the node CA"
        );
    }
    Ok(ca)
}

/// 7 days; a build with `failpoints` reads `WB_TEST_NODE_CERT_TTL_SECONDS` (10 to 604800, 2.2).
fn node_cert_ttl() -> Result<time::Duration, String> {
    #[cfg(feature = "failpoints")]
    if let Ok(value) = std::env::var("WB_TEST_NODE_CERT_TTL_SECONDS") {
        return value
            .parse()
            .ok()
            .filter(|s| (10..=NODE_CERT_DAYS * 86_400).contains(s))
            .map(time::Duration::seconds)
            .ok_or_else(|| {
                "WB_TEST_NODE_CERT_TTL_SECONDS: must be a number from 10 to 604800".to_owned()
            });
    }
    Ok(time::Duration::days(NODE_CERT_DAYS))
}

/// Clears the flag that `/readyz` reads, also when the accept task panics.
struct Listening(Arc<AtomicBool>);

impl Drop for Listening {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

pub struct Gateway {
    db: Arc<Db>,
    ca: pki::Ca,
    /// `WB_NODE_GATEWAY_URL`, the text a token carries.
    url: GatewayUrl,
    metrics: Arc<Metrics>,
    throttle: Throttle,
    /// The 60 s window of the refusal records, keyed by (address or node, action).
    refusals: DenyWindow,
    cert_ttl: time::Duration,
    listening: Arc<AtomicBool>,
}

impl Gateway {
    pub fn new(
        db: Arc<Db>,
        ca: pki::Ca,
        url: GatewayUrl,
        metrics: Arc<Metrics>,
    ) -> Result<Gateway, String> {
        layer::check_allowlist(&layer::ANONYMOUS, wb_proto::FILE_DESCRIPTOR_SET)?;
        Ok(Gateway {
            db,
            ca,
            url,
            metrics,
            throttle: Throttle::new(u32::MAX, ENROLL_PER_MINUTE),
            refusals: DenyWindow::default(),
            cert_ttl: node_cert_ttl()?,
            listening: Arc::new(AtomicBool::new(false)),
        })
    }

    /// `true` only while the accept task runs.
    pub fn is_listening(&self) -> bool {
        self.listening.load(Ordering::Relaxed)
    }

    /// The server of the node listener on an already bound socket, with a new listener certificate.
    /// The returned future runs it until `shutdown` resolves and the connections are gone; the
    /// caller bounds that wait.
    pub fn serve(
        self: &Arc<Self>,
        listener: TcpListener,
        limits: Limits,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> Result<impl Future<Output = Result<(), String>> + Send + 'static, String> {
        let (chain, key) = self
            .ca
            .listener_identity(&self.url.host, self.url.host_is_ip())
            .map_err(|e| e.to_string())?;
        // The client certificate is optional in TLS; the layer requires it per method.
        let tls = ServerTlsConfig::new()
            .identity(Identity::from_pem(chain, key.as_bytes()))
            .client_ca_root(Certificate::from_pem(self.ca.pem()))
            .client_auth_optional(true)
            .timeout(limits.handshake);
        let gateway = NodeGatewayServer::new(service::Service(self.clone()))
            .max_decoding_message_size(MAX_STREAM_MESSAGE);
        let server = Server::builder()
            .tls_config(tls)
            .map_err(|e| format!("node listener TLS: {e}"))?
            .max_concurrent_streams(MAX_STREAMS_PER_CONNECTION)
            .http2_keepalive_interval(Some(KEEPALIVE_INTERVAL))
            .http2_keepalive_timeout(Some(KEEPALIVE_TIMEOUT))
            .layer(layer::AuthLayer)
            .add_service(gateway);
        let incoming = Incoming {
            listener,
            slots: Arc::new(Semaphore::new(limits.connections)),
            uncertified: limits.uncertified,
            metrics: self.metrics.clone(),
            pause: None,
        };
        self.listening.store(true, Ordering::Relaxed);
        let listening = Listening(self.listening.clone());
        Ok(async move {
            let _listening = listening;
            server
                .serve_with_incoming_shutdown(incoming, shutdown)
                .await
                .map_err(|e| format!("node listener: {e}"))
        })
    }

    /// Commits `tx`, first appending `rec` when it is the first refusal of (`key`, `action`) in the
    /// window.
    async fn commit_refusal(
        &self,
        tx: Tx<'_>,
        key: Uuid,
        action: &'static str,
        rec: &NewAudit<'_>,
    ) -> Result<(), StoreError> {
        let now = Instant::now();
        let first = self.refusals.reserve(key, action, now);
        let done = async {
            if first {
                wb_store::audit::append(&tx, rec).await?;
            }
            wb_store::db::commit(tx).await
        }
        .await;
        if first && done.is_err() {
            self.refusals.release(key, action, now);
        }
        done
    }

    /// The same in a transaction of its own. Within the window it does not touch the database, so a
    /// flood of refused calls takes no connection.
    async fn record_refusal(
        &self,
        key: Uuid,
        action: &'static str,
        rec: &NewAudit<'_>,
    ) -> Result<(), StoreError> {
        let now = Instant::now();
        if !self.refusals.reserve(key, action, now) {
            return Ok(());
        }
        let done = self.append_alone(rec).await;
        if done.is_err() {
            self.refusals.release(key, action, now);
        }
        done
    }

    /// The record of a refusal whose answer does not depend on it (a throttled call). A failure is
    /// logged and the slot is kept, so that a flood still costs one try per window.
    async fn note_refusal(&self, key: Uuid, action: &'static str, rec: &NewAudit<'_>) {
        if self.refusals.reserve(key, action, Instant::now())
            && let Err(e) = self.append_alone(rec).await
        {
            tracing::error!(kind = "audit_failed", error = %e, action, "refusal not recorded");
        }
    }

    async fn append_alone(&self, rec: &NewAudit<'_>) -> Result<(), StoreError> {
        let mut conn = self.db.client().await?;
        let tx = wb_store::db::begin(&mut conn).await?;
        wb_store::audit::append(&tx, rec).await?;
        wb_store::db::commit(tx).await
    }
}

/// The window key of an address: IPv6 by its /64, as the throttle counts it.
fn address_key(ip: Option<IpAddr>) -> Uuid {
    Uuid::from_u128(match ip.map(|i| i.to_canonical()) {
        Some(IpAddr::V4(v4)) => u128::from(u32::from(v4)),
        Some(IpAddr::V6(v6)) => u128::from(v6) >> 64 << 64,
        None => 0,
    })
}

/// A migrated database of its own in the throwaway cluster, for the tests that need tables. The
/// seed statements run as the owner role, the code under test as `wb_app`.
#[cfg(test)]
pub(crate) mod testing {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use uuid::Uuid;
    use wb_store::Db;
    use wb_store::db::{Conn, GenericClient};

    use crate::api::state::Caller;
    use crate::api::state::testing::APP_VAR;
    use crate::config::MasterKey;

    const OWNER_VAR: &str = "WB_TEST_OWNER_DATABASE_URL";

    fn url(var: &str, database: &str) -> String {
        let url = std::env::var(var).unwrap_or_else(|_| {
            panic!("{var} is not set: source the file that `scripts/pg-test-cluster.sh env` prints")
        });
        wb_store::db::check_local_url(var, &url).unwrap_or_else(|why| panic!("{why}"));
        let (base, query) = url.split_once('?').unwrap_or((&url, ""));
        let (base, _) = base.rsplit_once('/').expect("a database in the URL");
        let sep = if query.is_empty() { "" } else { "?" };
        let url = format!("{base}/{database}{sep}{query}");
        wb_store::db::check_local_url(var, &url).unwrap_or_else(|why| panic!("{why}"));
        url
    }

    pub struct TestDb {
        name: String,
        pub app_url: String,
        pub owner_url: String,
        pub app: Arc<Db>,
        owner: Db,
        admin: Db,
        /// Holds the cluster gate shared, as the store tests do: one that changes cluster-wide
        /// state takes it exclusive, and no other test may migrate then.
        gate: Conn,
    }

    impl TestDb {
        pub async fn create() -> TestDb {
            static N: AtomicU32 = AtomicU32::new(0);
            let name = format!(
                "wb_t_srv_{}_{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            );
            let base = std::env::var(OWNER_VAR).unwrap_or_default();
            let admin_db = base
                .split('?')
                .next()
                .and_then(|u| u.rsplit_once('/'))
                .map(|(_, d)| d.to_owned())
                .unwrap_or_default();
            let admin = Db::connect(&url(OWNER_VAR, &admin_db), 1)
                .await
                .expect("the test cluster");
            let gate = admin.client().await.expect("admin connection");
            gate.execute(
                "SELECT pg_advisory_lock_shared($1)",
                &[&0x7762_5f67_6174_655f_i64],
            )
            .await
            .expect("the cluster gate");
            gate.execute(&format!("CREATE DATABASE {name} OWNER wb_owner"), &[])
                .await
                .expect("create a test database");
            wb_store::migrate(&url(OWNER_VAR, &name))
                .await
                .expect("migrate");
            let app_url = url(APP_VAR, &name);
            let owner_url = url(OWNER_VAR, &name);
            TestDb {
                app: Arc::new(Db::connect(&app_url, 8).await.expect("app role")),
                owner: Db::connect(&owner_url, 2).await.expect("owner"),
                owner_url,
                app_url,
                admin,
                gate,
                name,
            }
        }

        /// A connection of the owner role, for seeds and checks.
        pub async fn sql(&self) -> Conn {
            self.owner.client().await.expect("owner connection")
        }

        /// One `bigint` or `count(*)`.
        pub async fn count(&self, sql: &str) -> i64 {
            self.sql()
                .await
                .query_one(sql, &[])
                .await
                .expect(sql)
                .get(0)
        }

        pub async fn run(&self, sql: &str) {
            self.sql().await.execute(sql, &[]).await.expect(sql);
        }

        /// An organization and a user with `role` there; `admin` is the installation flag.
        pub async fn org_and_user(&self, role: &str, admin: bool) -> (Uuid, Caller) {
            let c = self.sql().await;
            let (org, user) = (Uuid::now_v7(), Uuid::now_v7());
            let email = format!("u{}@example.com", user.simple());
            c.execute(
                "INSERT INTO app_user (id, email, display_name, password_hash, is_installation_admin)
                 VALUES ($1, $2, 'U', 'x', $3)",
                &[&user, &email, &admin],
            )
            .await
            .expect("user");
            c.execute(
                "INSERT INTO organization (id, slug, name) VALUES ($1, $2, 'Org')",
                &[&org, &format!("o{}", org.simple())],
            )
            .await
            .expect("organization");
            c.execute(
                "INSERT INTO membership (id, user_id, organization_id, role) VALUES ($1, $2, $3, $4)",
                &[&Uuid::now_v7(), &user, &org, &role],
            )
            .await
            .expect("membership");
            let caller = Caller {
                user_id: user,
                email,
                display_name: "U".into(),
                is_installation_admin: admin,
                session_id: "0".repeat(64),
                client_ip: None,
                request_id: None,
            };
            (org, caller)
        }

        /// Best effort: a session that is still open keeps the throwaway database.
        pub async fn drop_database(self) {
            let TestDb {
                name,
                app,
                owner,
                admin,
                gate,
                ..
            } = self;
            drop((app, owner));
            let _ = gate.execute(&format!("DROP DATABASE {name}"), &[]).await;
            drop((gate, admin));
        }
    }

    /// A gateway with an open CA on `db`, not listening.
    pub async fn gateway(db: &TestDb) -> Arc<super::Gateway> {
        let ca = super::load_ca(&db.app, &master()).await.expect("CA");
        let url = crate::config::GatewayUrl {
            url: "https://127.0.0.1:8443".into(),
            host: "127.0.0.1".into(),
            port: Some(8443),
        };
        let metrics = Arc::new(crate::metrics::Metrics::new());
        Arc::new(super::Gateway::new(db.app.clone(), ca, url, metrics).expect("gateway"))
    }

    pub fn master() -> MasterKey {
        let path = std::env::temp_dir().join(format!("wb-test-key-{}", Uuid::now_v7().simple()));
        std::fs::write(&path, "ab".repeat(32)).expect("key file");
        let loaded = crate::config::load_master_key(&path).expect("master key");
        std::fs::remove_file(&path).expect("remove");
        loaded.key
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use rcgen::{CertificateParams, KeyPair, PKCS_ECDSA_P256_SHA256, PublicKeyData};
    use tokio::sync::oneshot;
    use tonic::body::Body;
    use tonic::codegen::http;
    use tonic::transport::{Channel, ClientTlsConfig, Endpoint};
    use tonic::{Code, Status};
    use tower::ServiceExt;
    use wb_domain::values::NodeKind;
    use wb_proto::pb;
    use wb_proto::pb::node_gateway_client::NodeGatewayClient;

    use super::testing::{TestDb, master};
    use super::*;
    use crate::api::state::Caller;

    struct Node {
        db: TestDb,
        gw: Arc<Gateway>,
        port: u16,
        metrics: Arc<Metrics>,
        stop: oneshot::Sender<()>,
        server: tokio::task::JoinHandle<Result<(), String>>,
    }

    async fn start(limits: Limits) -> Node {
        let db = TestDb::create().await;
        let ca = load_ca(&db.app, &master()).await.expect("CA");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let metrics = Arc::new(Metrics::new());
        let url = GatewayUrl {
            url: format!("https://127.0.0.1:{port}"),
            host: "127.0.0.1".into(),
            port: Some(port),
        };
        let gw = Arc::new(Gateway::new(db.app.clone(), ca, url, metrics.clone()).unwrap());
        assert!(!gw.is_listening(), "not before the accept task exists");
        let (stop, stopped) = oneshot::channel::<()>();
        let server = tokio::spawn(
            gw.serve(listener, limits, async move {
                let _ = stopped.await;
            })
            .unwrap(),
        );
        assert!(gw.is_listening());
        Node {
            db,
            gw,
            port,
            metrics,
            stop,
            server,
        }
    }

    impl Node {
        async fn channel(&self, identity: Option<(&str, &str)>) -> Channel {
            self.try_channel(identity).await.expect("connect")
        }

        async fn try_channel(&self, identity: Option<(&str, &str)>) -> Option<Channel> {
            let mut tls =
                ClientTlsConfig::new().ca_certificate(Certificate::from_pem(self.gw.ca.pem()));
            if let Some((cert, key)) = identity {
                tls = tls.identity(Identity::from_pem(cert, key));
            }
            Endpoint::from_shared(format!("https://127.0.0.1:{}", self.port))
                .unwrap()
                .tls_config(tls)
                .unwrap()
                .connect()
                .await
                .ok()
        }

        async fn token(
            &self,
            caller: &Caller,
            org: Uuid,
            kind: NodeKind,
            re: Option<Uuid>,
        ) -> String {
            let new = admin::Enrollment {
                organization_id: org,
                workspace_id: None,
                kind,
                owner_user_id: (kind == NodeKind::Personal).then_some(caller.user_id),
                reenroll_node_id: re,
            };
            let (token, _) = admin::create_token(&self.gw, caller, &new)
                .await
                .expect("token");
            token.rsplit('.').next().unwrap().to_owned()
        }

        async fn stop(self) {
            let _ = self.stop.send(());
            self.server.await.unwrap().expect("the listener stops");
            assert!(!self.gw.is_listening(), "not after it");
            drop(self.gw);
            self.db.drop_database().await;
        }
    }

    fn request(secret: &str, hostname: &str) -> (KeyPair, pb::EnrollRequest) {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let csr = CertificateParams::default()
            .serialize_request(&key)
            .unwrap();
        let request = pb::EnrollRequest {
            token_secret: secret.to_owned(),
            csr_der: csr.der().to_vec(),
            node_info: Some(pb::NodeInfo {
                hostname: hostname.to_owned(),
                os: "linux".into(),
                arch: "x86_64".into(),
                daemon_version: "0.1.0".into(),
            }),
        };
        (key, request)
    }

    async fn enroll(node: &Node, secret: &str) -> Result<(KeyPair, pb::EnrollResponse), Status> {
        let (key, req) = request(secret, "host-1");
        let response = NodeGatewayClient::new(node.channel(None).await)
            .enroll(req)
            .await?;
        Ok((key, response.into_inner()))
    }

    fn refused(status: Status, code: Code, reason: &str) {
        assert_eq!((status.code(), status.message()), (code, reason));
    }

    /// `(grpc-status, grpc-message)` of a call with an empty body to any path.
    async fn raw(channel: &Channel, path: &str) -> (String, String) {
        send(channel, path, 0).await
    }

    /// The same with a body of `len` zero bytes.
    async fn send(channel: &Channel, path: &str, len: usize) -> (String, String) {
        try_send(channel, path, len).await.expect("an answer")
    }

    /// `None` when there is no answer: the connection failed.
    async fn try_send(channel: &Channel, path: &str, len: usize) -> Option<(String, String)> {
        let req = http::Request::builder()
            .method("POST")
            .uri(path)
            .header("content-type", "application/grpc")
            .header("te", "trailers")
            .body(Body::new("\0".repeat(len)))
            .unwrap();
        let res = channel.clone().oneshot(req).await.ok()?;
        let get = |name: &str| {
            res.headers()
                .get(name)
                .map(|v| v.to_str().unwrap().to_owned())
                .unwrap_or_default()
        };
        Some((get("grpc-status"), get("grpc-message")))
    }

    /// 8A-29: `/readyz` names the part of the node channel that is missing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn readyz_follows_the_ca_and_the_node_listener() {
        use crate::api::state::AppState;
        use crate::api::state::testing::{body_json, config, empty, request};

        let node = start(Limits::default()).await;
        let idle = super::testing::gateway(&node.db).await;
        let ready = |gateway: Option<Arc<Gateway>>| {
            let url = node.db.app_url.clone();
            async move {
                let db = Db::connect(&url, 1).await.unwrap();
                let state = AppState::new(db, config("http://127.0.0.1:3000", None), 3000);
                let state = match gateway {
                    Some(g) => state.with_node(g),
                    None => state,
                };
                let app = crate::api::router::build(state, crate::api::ops::mounts());
                let res = app.oneshot(empty(request("GET", "/readyz"))).await.unwrap();
                (
                    res.status().as_u16(),
                    body_json(res).await["error"]["message"].clone(),
                )
            }
        };
        assert_eq!(ready(None).await, (503, "node_ca".into()));
        assert_eq!(ready(Some(idle)).await, (503, "node_listener".into()));
        assert_eq!(ready(Some(node.gw.clone())).await.0, 200);
        node.stop().await;
    }

    /// Every method with one request message is read under the 16 KiB cap, also one added later;
    /// the client streams are not.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn every_unary_method_is_capped_at_16_kib() {
        let node = start(Limits::default()).await;
        let (org, caller) = node.db.org_and_user("viewer", false).await;
        let secret = node.token(&caller, org, NodeKind::Personal, None).await;
        let (key, answer) = enroll(&node, &secret).await.expect("enrolled");
        let channel = node
            .channel(Some((&answer.client_certificate_pem, &key.serialize_pem())))
            .await;
        for path in layer::method_paths(wb_proto::FILE_DESCRIPTOR_SET).unwrap() {
            let (status, message) = send(&channel, &path, layer::MAX_UNARY_BODY + 1).await;
            let capped = (status.as_str(), message.as_str()) == ("3", "bad_request");
            assert_eq!(
                capped,
                !layer::STREAMING.contains(&path.as_str()),
                "{path}: {status} {message}"
            );
        }
        let at_the_cap = send(
            &channel,
            "/workbench.node.v1.NodeGateway/FetchSecret",
            layer::MAX_UNARY_BODY,
        )
        .await;
        assert_ne!(at_the_cap.1, "bad_request", "{at_the_cap:?}");
        node.stop().await;
    }

    /// 2.7: an open connection outlives its certificate; the layer checks the dates of each call.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_certificate_that_expires_on_an_open_connection_is_refused() {
        let node = start(Limits::default()).await;
        let path = "/workbench.node.v1.NodeGateway/FetchSecret";
        // A short life, and a longer one when the runner was too slow to call inside it.
        for seconds in [3, 10, 30] {
            let (key, csr) = pki::tests::csr();
            let cert = node
                .gw
                .ca
                .issue_node(
                    Uuid::now_v7(),
                    &pki::node_key(&csr).unwrap(),
                    time::Duration::seconds(seconds),
                )
                .unwrap();
            let identity = (cert.pem.as_str(), key.serialize_pem());
            let Some(channel) = node.try_channel(Some((identity.0, &identity.1))).await else {
                continue;
            };
            // Code 13 is the handler side of an empty body: the layer let the call through.
            let first = try_send(&channel, path, 0).await;
            if first.is_none_or(|(code, _)| code != "13") {
                continue;
            }
            let left = cert.not_after - time::OffsetDateTime::now_utc();
            sleep(Duration::try_from(left).unwrap_or_default() + Duration::from_millis(1100)).await;
            assert_eq!(
                raw(&channel, path).await,
                ("16".to_owned(), "certificate_expired".to_owned())
            );
            node.stop().await;
            return;
        }
        panic!("no call was made inside the life of a certificate");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn without_a_certificate_only_the_full_path_of_enroll_is_let_through() {
        let node = start(Limits::default()).await;
        let channel = node.channel(None).await;
        for path in [
            "/workbench.node.v1.NodeGateway/Connect",
            "/workbench.node.v1.NodeGateway/RenewCertificate",
            "/workbench.node.v1.NodeGateway/UploadArtifact",
            "/workbench.node.v1.NodeGateway/FetchSecret",
            "/workbench.node.v1.NodeGateway/Nope",
            "/evil.v1.NodeGateway/Enroll",
            "/Enroll",
        ] {
            assert_eq!(
                raw(&channel, path).await,
                ("16".to_owned(), "certificate_required".to_owned()),
                "{path}"
            );
        }
        let (status, message) = raw(&channel, layer::ENROLL_PATH).await;
        assert_ne!(
            (status.as_str(), message.as_str()),
            ("16", "certificate_required")
        );
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn enroll_makes_the_node_once_and_its_certificate_is_accepted() {
        let node = start(Limits::default()).await;
        let (org, caller) = node.db.org_and_user("admin", false).await;
        let secret = node.token(&caller, org, NodeKind::Personal, None).await;
        let (key, answer) = enroll(&node, &secret).await.expect("enrolled");
        assert_eq!(answer.ca_certificate_pem, node.gw.ca.pem());
        let id: Uuid = answer.node_id.parse().unwrap();

        let row = node
            .db
            .sql()
            .await
            .query_one(
                "SELECT status, cert_serial, pubkey_sha256, owner_user_id, name,
                        cert_expires_at - enrolled_at < interval '7 days 1 minute'
                 FROM execution_node WHERE id = $1",
                &[&id],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, String>(0), "online");
        assert_eq!(row.get::<_, String>(1), answer.cert_serial);
        assert_eq!(
            row.get::<_, String>(2),
            pki::sha256_hex(&key.subject_public_key_info())
        );
        assert_eq!(row.get::<_, Uuid>(3), caller.user_id);
        assert_eq!(row.get::<_, String>(4), "host-1");
        assert!(row.get::<_, bool>(5));
        let events = node
            .db
            .count("SELECT count(*) FROM platform_event WHERE event_type = 'NODE_REGISTERED' AND seq = 1")
            .await;
        assert_eq!(events, 1);
        let audits =
            |action: &str| format!("SELECT count(*) FROM audit_record WHERE action = '{action}'");
        assert_eq!(node.db.count(&audits("node.token_created")).await, 1);
        assert_eq!(node.db.count(&audits("node.enrolled")).await, 1);

        refused(
            enroll(&node, &secret).await.unwrap_err(),
            Code::PermissionDenied,
            "token_refused",
        );
        assert_eq!(
            node.db.count("SELECT count(*) FROM execution_node").await,
            1
        );

        let channel = node
            .channel(Some((&answer.client_certificate_pem, &key.serialize_pem())))
            .await;
        let mut client = NodeGatewayClient::new(channel);
        for _ in 0..2 {
            refused(
                client
                    .fetch_secret(pb::FetchSecretRequest::default())
                    .await
                    .unwrap_err(),
                Code::PermissionDenied,
                "not_dispatched",
            );
        }
        assert_eq!(node.db.count(&audits("secret.denied")).await, 1, "windowed");
        refused(
            client
                .upload_artifact(tonic::codegen::tokio_stream::empty::<pb::ArtifactChunk>())
                .await
                .unwrap_err(),
            Code::PermissionDenied,
            "not_dispatched",
        );
        let window = node
            .gw
            .refusals
            .reserve(id, "artifact.refused", Instant::now());
        assert!(!window, "the upload took the log slot of this node");
        refused(
            client
                .renew_certificate(pb::RenewCertificateRequest::default())
                .await
                .unwrap_err(),
            Code::Unimplemented,
            "unimplemented",
        );

        // Re-enrollment keeps the node and replaces its certificate.
        let secret = node.token(&caller, org, NodeKind::Personal, Some(id)).await;
        let (_, again) = enroll(&node, &secret).await.expect("re-enrolled");
        assert_eq!(again.node_id, answer.node_id);
        assert_ne!(again.cert_serial, answer.cert_serial);
        assert_eq!(node.db.count(&audits("node.reenrolled")).await, 1);
        assert_eq!(
            node.db.count("SELECT count(*) FROM execution_node").await,
            1
        );
        node.stop().await;
    }

    /// 8A-09, 8A-15: kind and owner come from the token row; a shared node waits and has no owner;
    /// of two calls with one token exactly one gets a certificate.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_shared_node_starts_pending_without_an_owner() {
        let node = start(Limits::default()).await;
        let (org, caller) = node.db.org_and_user("viewer", true).await;
        let secret = node.token(&caller, org, NodeKind::Shared, None).await;
        let (one, two) = tokio::join!(enroll(&node, &secret), enroll(&node, &secret));
        assert!(one.is_ok() != two.is_ok(), "exactly one");
        assert_eq!(
            node.db.count("SELECT count(*) FROM execution_node").await,
            1
        );
        let pending = "SELECT count(*) FROM execution_node
                       WHERE kind = 'shared' AND status = 'pending' AND owner_user_id IS NULL";
        assert_eq!(node.db.count(pending).await, 1);
        node.stop().await;
    }

    /// 8A-32: what the creator may do is read again inside the `Enroll` transaction.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_token_whose_creator_lost_the_permission_is_refused_and_stays_unused() {
        let node = start(Limits::default()).await;
        let cases: [(NodeKind, &str); 4] = [
            (NodeKind::Personal, "DELETE FROM membership"),
            (NodeKind::Shared, "DELETE FROM membership"),
            (
                NodeKind::Shared,
                "UPDATE app_user SET is_installation_admin = false",
            ),
            (
                NodeKind::Personal,
                "UPDATE app_user SET status = 'disabled'",
            ),
        ];
        for (kind, lose) in cases {
            let (org, caller) = node.db.org_and_user("viewer", true).await;
            let secret = node.token(&caller, org, kind, None).await;
            node.db.run(lose).await;
            refused(
                enroll(&node, &secret).await.unwrap_err(),
                Code::PermissionDenied,
                "token_refused",
            );
        }
        let unused = node
            .db
            .count("SELECT count(*) FROM enrollment_token WHERE used_at IS NULL")
            .await;
        assert_eq!(unused, 4);
        assert_eq!(
            node.db.count("SELECT count(*) FROM execution_node").await,
            0
        );
        node.stop().await;
    }

    /// 8A-18, 8A-20, 8A-36: what uses the token up and what does not.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_bad_request_uses_the_token_but_a_large_body_or_the_rate_limit_does_not() {
        let node = start(Limits::default()).await;
        let (org, caller) = node.db.org_and_user("viewer", false).await;
        let used = "SELECT count(*) FROM enrollment_token WHERE used_at IS NOT NULL";
        let secret = node.token(&caller, org, NodeKind::Personal, None).await;
        let mut client = NodeGatewayClient::new(node.channel(None).await);

        let (_, large) = request(&secret, &"h".repeat(20_000));
        refused(
            client.enroll(large).await.unwrap_err(),
            Code::InvalidArgument,
            "bad_request",
        );
        assert_eq!(node.db.count(used).await, 0, "over 16 KiB: never parsed");

        let (_, mut bad) = request(&secret, "host-1");
        bad.csr_der = vec![0x30; 5000];
        refused(
            client.enroll(bad).await.unwrap_err(),
            Code::InvalidArgument,
            "bad_request",
        );
        assert_eq!(node.db.count(used).await, 1, "the token is used up");
        assert_eq!(
            node.db.count("SELECT count(*) FROM execution_node").await,
            0
        );

        // The large body did not reach the handler: 9 more calls are within 10 per minute.
        let secret = node.token(&caller, org, NodeKind::Personal, None).await;
        for _ in 0..9 {
            let (_, unknown) = request("unknown", "host-1");
            refused(
                client.enroll(unknown).await.unwrap_err(),
                Code::PermissionDenied,
                "token_refused",
            );
        }
        for _ in 0..2 {
            let (_, good) = request(&secret, "host-1");
            refused(
                client.enroll(good).await.unwrap_err(),
                Code::ResourceExhausted,
                "rate_limited",
            );
        }
        assert_eq!(node.db.count(used).await, 1, "the token stays unused");
        assert!(
            node.metrics
                .render()
                .contains("\nwb_node_enroll_throttled_total 2\n")
        );
        let throttled = "SELECT count(*) FROM audit_record WHERE action = 'node.enroll_throttled'";
        assert_eq!(node.db.count(throttled).await, 1, "windowed");
        node.stop().await;
    }

    /// A throttled call answers `rate_limited` also when its record cannot be written, and does
    /// not try again within the window.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_throttled_call_answers_rate_limited_when_the_audit_write_fails() {
        let node = start(Limits::default()).await;
        let mut client = NodeGatewayClient::new(node.channel(None).await);
        node.db
            .run("REVOKE INSERT ON audit_record FROM wb_app")
            .await;
        for _ in 0..ENROLL_PER_MINUTE {
            let (_, unknown) = request("unknown", "host-1");
            refused(
                client.enroll(unknown).await.unwrap_err(),
                Code::Unavailable,
                "unavailable",
            );
        }
        for round in 0..2 {
            let (_, unknown) = request("unknown", "host-1");
            refused(
                client.enroll(unknown).await.unwrap_err(),
                Code::ResourceExhausted,
                "rate_limited",
            );
            if round == 0 {
                node.db.run("GRANT INSERT ON audit_record TO wb_app").await;
            }
        }
        let records = "SELECT count(*) FROM audit_record";
        assert_eq!(node.db.count(records).await, 0, "the slot was kept");
        node.stop().await;
    }

    /// 8A-36: the cap, the handshake timeout and the life of a connection without a certificate.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_listener_closes_what_is_over_its_limits() {
        let closed_by_server = |mut s: std::net::TcpStream| {
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut byte = [0u8; 1];
            match s.read(&mut byte) {
                Ok(n) => n == 0,
                Err(e) => e.kind() == io::ErrorKind::ConnectionReset,
            }
        };
        let node = start(Limits {
            handshake: Duration::from_secs(3),
            connections: 1,
            uncertified: Duration::from_secs(30),
        })
        .await;
        let port = node.port;
        let started = Instant::now();
        let (first, second) = tokio::task::spawn_blocking(move || {
            let first = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            let second = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            (first, closed_by_server(second))
        })
        .await
        .unwrap();
        assert!(second, "over the cap: closed at accept");
        assert!(started.elapsed() < Duration::from_millis(2500));
        assert!(
            node.metrics
                .render()
                .contains("\nwb_node_connections_refused_total 1\n")
        );
        // The first never handshakes: closed after the handshake timeout, which frees the slot.
        assert!(
            tokio::task::spawn_blocking(move || closed_by_server(first))
                .await
                .unwrap()
        );
        node.stop().await;

        let node = start(Limits {
            uncertified: Duration::from_millis(700),
            ..Limits::default()
        })
        .await;
        let port = node.port;
        // No handshake and no request: the deadline ends it, long before the handshake timeout.
        let waited = tokio::task::spawn_blocking(move || {
            let started = Instant::now();
            let silent = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            closed_by_server(silent).then(|| started.elapsed())
        })
        .await
        .unwrap();
        let waited = waited.expect("the server closes a connection without a certificate");
        assert!(waited < Duration::from_secs(5), "{waited:?}");
        assert!(waited >= Duration::from_millis(600), "{waited:?}");
        node.stop().await;
    }

    /// Two servers starting on an empty database end with one CA (8A-02), and a key that does not
    /// open it changes nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_loads_end_with_one_ca_and_another_master_key_is_refused() {
        let db = TestDb::create().await;
        let (one, two) = tokio::join!(async { load_ca(&db.app, &master()).await }, async {
            load_ca(&db.app, &master()).await
        },);
        let (one, two) = (one.expect("first"), two.expect("second"));
        assert_eq!(one.fingerprint(), two.fingerprint());
        assert_eq!(db.count("SELECT count(*) FROM pki_ca").await, 1);

        let path = std::env::temp_dir().join(format!("wb-test-key-{}", Uuid::now_v7().simple()));
        std::fs::write(&path, "cd".repeat(32)).unwrap();
        let other = crate::config::load_master_key(&path).unwrap().key;
        std::fs::remove_file(&path).unwrap();
        let why = load_ca(&db.app, &other).await.err().expect("refused");
        assert!(why.contains("WB_MASTER_KEY_FILE"), "{why}");
        assert_eq!(
            db.count("SELECT count(*) FROM pki_ca").await,
            1,
            "no second CA"
        );
        db.drop_database().await;
    }

    #[tokio::test]
    async fn a_certified_connection_outlives_the_deadline_and_another_does_not() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (tcp, _) = listener.accept().await.unwrap();
        let slots = Arc::new(Semaphore::new(1));
        let mut stream = NodeStream {
            tcp,
            info: NodeConnInfo {
                peer: None,
                certified: Arc::new(AtomicBool::new(false)),
            },
            deadline: Box::pin(sleep(Duration::from_millis(20))),
            _slot: slots.try_acquire_owned().unwrap(),
        };
        sleep(Duration::from_millis(60)).await;
        let check = |s: &mut NodeStream| {
            s.check_deadline(&mut Context::from_waker(std::task::Waker::noop()))
        };
        assert_eq!(
            check(&mut stream).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        stream.info.certified.store(true, Ordering::Relaxed);
        assert!(check(&mut stream).is_ok());
    }

    #[test]
    fn a_refusal_window_is_per_address_and_ipv6_counts_by_64() {
        let key = |ip: &str| address_key(Some(ip.parse().unwrap()));
        assert_eq!(key("2001:db8::1"), key("2001:db8::2"));
        assert_ne!(key("2001:db8::1"), key("2001:db8:0:1::1"));
        assert_eq!(key("::ffff:192.0.2.1"), key("192.0.2.1"));
        assert_ne!(key("192.0.2.1"), key("192.0.2.2"));
    }
}
