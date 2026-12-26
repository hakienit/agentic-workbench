//! The node gateway (docs/specs/WB-008-tasks.md 2.9): the CA, the mTLS listener of the daemons and
//! the only writers of the node and event tables (CI-03).

pub mod admin;
mod enroll;
mod ingest;
mod layer;
mod pki;
mod renew;
mod service;
mod session;
mod sweeper;

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio::time::{Sleep, sleep};
use tonic::codegen::tokio_stream::Stream;
use tonic::transport::server::Connected;
use tonic::transport::{Certificate, Identity, Server, ServerTlsConfig};
use uuid::Uuid;
use wb_domain::event::EventPayload;
use wb_proto::pb::node_gateway_server::NodeGatewayServer;
use wb_store::audit::NewAudit;
use wb_store::db::Tx;
use wb_store::{Db, StoreError};

use crate::api::auth::throttle::Throttle;
use crate::api::guard::DenyWindow;
use crate::api::state::log_lost_record;
use crate::config::{MasterKey, NodeConfig};
use crate::metrics::Metrics;

/// `Enroll` calls per minute and address (/64 for IPv6), T-6.
const ENROLL_PER_MINUTE: u32 = 10;
/// Largest message of a stream (`Connect`, `UploadArtifact`; 2.13). `Enroll` has its own body cap
/// in `layer`. Small, because a message can be far larger decoded than on the wire: one event of
/// 64 KiB and the 8 bytes of its two wrappers (2.18). Nothing above that before the events are
/// counted in the encoded bytes.
const MAX_STREAM_MESSAGE: usize = 64 * 1024 + 8;
/// How long after the first refusal a connection still runs, so that the answer reaches the client.
const CLOSE_AFTER: Duration = Duration::from_secs(1);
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
    /// Of those, how many may come from one address (/64 for IPv6).
    pub per_address: usize,
    /// A connection on which no request has shown a node certificate is closed after this.
    pub uncertified: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            handshake: Duration::from_secs(10),
            connections: 256,
            per_address: 32,
            uncertified: Duration::from_secs(30),
        }
    }
}

// ---- the connections of the listener ----

/// What a request knows about its connection (inside `TlsConnectInfo`).
#[derive(Debug, Clone)]
pub struct NodeConnInfo {
    pub peer: Option<SocketAddr>,
    /// When the listener accepted it (2.17 rule (d)).
    accepted: Instant,
    /// Set once an accept check of this connection said accepted (`admit`, `RenewCertificate`).
    pub certified: Arc<AtomicBool>,
    /// Set by the first `Connect` of the connection, for its whole life.
    connected: Arc<AtomicBool>,
    /// The session and boot id of the accepted `Hello` of this connection. The boot id goes into
    /// no log, event or record.
    session: Arc<OnceLock<(Uuid, Uuid)>>,
    close: Arc<Notify>,
}

impl NodeConnInfo {
    fn new(peer: Option<SocketAddr>) -> NodeConnInfo {
        NodeConnInfo {
            peer,
            accepted: Instant::now(),
            certified: Arc::default(),
            connected: Arc::default(),
            session: Arc::default(),
            close: Arc::default(),
        }
    }

    /// Ends the connection `CLOSE_AFTER` after the first call of this.
    fn close_soon(&self) {
        // Stored when the stream does not wait yet.
        self.close.notify_one();
    }

    /// Takes the one `Connect` of the connection; `true` when it was taken before.
    fn take_connect(&self) -> bool {
        self.connected.swap(true, Ordering::Relaxed)
    }

    fn opened(&self, session_id: Uuid, boot_id: Uuid) {
        // One `Connect` per connection, so this is set once.
        let _ = self.session.set((session_id, boot_id));
    }

    fn session(&self) -> Option<(Uuid, Uuid)> {
        self.session.get().copied()
    }
}

/// Open connections per address key; an address without one has no entry.
#[derive(Clone, Default)]
struct Addresses(Arc<Mutex<HashMap<Uuid, usize>>>);

impl Addresses {
    fn take(&self, ip: IpAddr, max: usize) -> Option<AddressPlace> {
        let key = address_key(Some(ip));
        let mut open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let count = open.get(&key).copied().unwrap_or(0);
        (count < max).then(|| {
            open.insert(key, count + 1);
            AddressPlace {
                of: self.clone(),
                key,
            }
        })
    }
}

/// One connection of one address, given back on drop.
struct AddressPlace {
    of: Addresses,
    key: Uuid,
}

impl Drop for AddressPlace {
    fn drop(&mut self) {
        let mut open = self.of.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = open.get_mut(&self.key) {
            *count -= 1;
            if *count == 0 {
                open.remove(&self.key);
            }
        }
    }
}

/// A TCP connection that holds a place of its address and one of the slots. It ends at its deadline
/// unless certified, and after a refusal that closes it (2.7).
struct NodeStream {
    tcp: TcpStream,
    info: NodeConnInfo,
    deadline: Pin<Box<Sleep>>,
    /// Told to close, then `CLOSE_AFTER`. An idle connection has a pending read, so it wakes.
    close: Pin<Box<dyn Future<Output = ()> + Send>>,
    closed: bool,
    _place: AddressPlace,
    _slot: OwnedSemaphorePermit,
}

impl NodeStream {
    fn new(
        tcp: TcpStream,
        info: NodeConnInfo,
        uncertified: Duration,
        place: AddressPlace,
        slot: OwnedSemaphorePermit,
    ) -> NodeStream {
        let close = info.close.clone();
        NodeStream {
            tcp,
            info,
            deadline: Box::pin(sleep(uncertified)),
            close: Box::pin(async move {
                close.notified().await;
                sleep(CLOSE_AFTER).await;
            }),
            closed: false,
            _place: place,
            _slot: slot,
        }
    }

    fn check_deadline(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        // A finished future is not polled again.
        self.closed = self.closed || self.close.as_mut().poll(cx).is_ready();
        if self.closed
            || (!self.info.certified.load(Ordering::Relaxed)
                && self.deadline.as_mut().poll(cx).is_ready())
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

/// Accepts up to `connections` at once and `per_address` of one address; more are closed at accept
/// and counted.
struct Incoming {
    listener: TcpListener,
    slots: Arc<Semaphore>,
    addresses: Addresses,
    per_address: usize,
    /// One log line per 60 s and limit.
    warned: DenyWindow,
    uncertified: Duration,
    metrics: Arc<Metrics>,
    /// Set after a failed accept, so that a lasting error does not spin.
    pause: Option<Pin<Box<Sleep>>>,
}

impl Incoming {
    fn refused(&self, limit: &'static str, peer: SocketAddr) {
        self.metrics.node_connection_refused();
        if self.warned.reserve(Uuid::nil(), limit, Instant::now()) {
            tracing::warn!(
                kind = "node_connection_refused",
                limit,
                address = %peer.ip(),
                "connection closed at accept"
            );
        }
    }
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
                Ok((tcp, peer)) => {
                    // The address first: a refused connection takes no global slot, and the place
                    // is given back when the global cap refuses it.
                    let Some(place) = self.addresses.take(peer.ip(), self.per_address) else {
                        self.refused("address", peer);
                        continue;
                    };
                    let Ok(slot) = self.slots.clone().try_acquire_owned() else {
                        self.refused("all", peer);
                        continue;
                    };
                    let _ = tcp.set_nodelay(true);
                    let info = NodeConnInfo::new(Some(peer));
                    let stream = NodeStream::new(tcp, info, self.uncertified, place, slot);
                    return Poll::Ready(Some(Ok(stream)));
                }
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
    /// The gateway URL, which a token carries, and the timings of the sessions.
    config: NodeConfig,
    live: session::Live,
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
        config: NodeConfig,
        metrics: Arc<Metrics>,
    ) -> Result<Gateway, String> {
        layer::check_allowlist(&layer::ANONYMOUS, wb_proto::FILE_DESCRIPTOR_SET)?;
        Ok(Gateway {
            db,
            ca,
            live: session::Live::new(config.heartbeat_ms),
            config,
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
            .listener_identity(
                &self.config.gateway_url.host,
                self.config.gateway_url.host_is_ip(),
            )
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
            addresses: Addresses::default(),
            per_address: limits.per_address,
            warned: DenyWindow::default(),
            uncertified: limits.uncertified,
            metrics: self.metrics.clone(),
            pause: None,
        };
        self.listening.store(true, Ordering::Relaxed);
        let listening = Listening(self.listening.clone());
        let gateway = self.clone();
        let sweeper = sweeper::run(self.clone());
        // The stop signal also ends the sessions, as an open stream would hold the drain, and the
        // sweeper.
        let stop = async move {
            shutdown.await;
            gateway.live.stop();
        };
        let gateway = self.clone();
        Ok(async move {
            let _listening = listening;
            let serving = async {
                let served = server.serve_with_incoming_shutdown(incoming, stop).await;
                // Also when the server ends on its own: the sweeper ends on this signal.
                gateway.live.stop();
                served.map_err(|e| format!("node listener: {e}"))
            };
            tokio::join!(serving, sweeper).0
        })
    }

    /// The slot of a refusal in its window, `None` when it is taken.
    fn slot(&self, key: Uuid, action: &'static str) -> Option<Slot<'_>> {
        let now = Instant::now();
        self.refusals
            .reserve(key, action, now)
            .then(|| Slot(Some((&self.refusals, key, action, now))))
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
        let Some(slot) = self.slot(key, action) else {
            return wb_store::db::commit(tx).await;
        };
        log_lost_record(action, async move {
            wb_store::audit::append(&tx, rec).await?;
            wb_store::db::commit(tx).await
        })
        .await?;
        slot.keep();
        Ok(())
    }

    /// The same in a transaction of its own. Within the window it does not touch the database, so a
    /// flood of refused calls takes no connection.
    async fn record_refusal(
        &self,
        key: Uuid,
        action: &'static str,
        rec: &NewAudit<'_>,
    ) -> Result<(), StoreError> {
        let Some(slot) = self.slot(key, action) else {
            return Ok(());
        };
        log_lost_record(action, self.append_alone(rec)).await?;
        slot.keep();
        Ok(())
    }

    /// The record of a refusal whose answer does not depend on it (a throttled call). A failure is
    /// logged and the slot is kept, so that a flood still costs one try per window.
    async fn note_refusal(&self, key: Uuid, action: &'static str, rec: &NewAudit<'_>) {
        if self.refusals.reserve(key, action, Instant::now()) {
            // The line of `log_lost_record` is the only trace: nothing else depends on the result.
            let _ = log_lost_record(action, self.append_alone(rec)).await;
        }
    }

    async fn append_alone(&self, rec: &NewAudit<'_>) -> Result<(), StoreError> {
        let mut conn = self.db.client().await?;
        let tx = wb_store::db::begin(&mut conn).await?;
        wb_store::audit::append(&tx, rec).await?;
        wb_store::db::commit(tx).await
    }
}

/// A reserved slot of the refusal window. Given back on drop, so also when the write fails or a
/// time limit drops it, unless `keep` was called.
struct Slot<'a>(Option<(&'a DenyWindow, Uuid, &'static str, Instant)>);

impl Slot<'_> {
    fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        if let Some((window, key, action, at)) = self.0 {
            window.release(key, action, at);
        }
    }
}

/// The stored JSON of an event payload. The workflow backend takes this function at construction
/// (ADR-0035): only this directory names `wb_proto`.
pub(crate) fn encode_payload(event: &EventPayload) -> serde_json::Value {
    wb_proto::convert::payload_to_json(event)
}

/// Appends one event of a node to its stream, in the transaction of the change it records.
/// `occurred_at` is database time.
async fn append_node_event(
    tx: &Tx<'_>,
    node_id: Uuid,
    organization_id: Uuid,
    event: &EventPayload,
    occurred_at: time::OffsetDateTime,
) -> Result<(), StoreError> {
    let seq = wb_store::events::update_stream_last_seq(tx, node_id)
        .await?
        .ok_or_else(|| StoreError::Other("the node has no stream".into()))?;
    let payload = encode_payload(event);
    wb_store::events::insert_platform_event(
        tx,
        &wb_store::events::NewPlatformEvent {
            stream_id: node_id,
            seq,
            event_id: Uuid::now_v7(),
            event_type: event.event_type().as_str(),
            schema_version: 1,
            organization_id,
            workspace_id: None,
            node_id: Some(node_id),
            source_type: "platform",
            source_id: "wb-server",
            correlation_id: node_id,
            causation_id: None,
            occurred_at,
            payload: &payload,
        },
    )
    .await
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
    const SUPER_VAR: &str = "WB_TEST_SUPER_DATABASE_URL";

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

    /// Pure: check that superuser URL and owner URL have the same host and port.
    /// Both must be in the form `postgres://...@host:port/...`.
    fn same_host_and_port(super_url: &str, owner_url: &str) -> Result<(), String> {
        // Extract host:port from postgres://...@host:port/db
        let extract_host_port = |url: &str| -> Result<String, String> {
            url.rfind('@')
                .and_then(|at| url[at..].rfind('/').map(|slash| (at, slash)))
                .map(|(at, slash)| url[at + 1..at + slash].to_string())
                .ok_or_else(|| "invalid URL format".to_string())
        };
        let super_hp = extract_host_port(super_url)?;
        let owner_hp = extract_host_port(owner_url)?;
        if super_hp != owner_hp {
            return Err(format!(
                "superuser and owner URLs have different host:port: {} vs {}",
                super_hp, owner_hp
            ));
        }
        Ok(())
    }

    pub struct TestDb {
        name: String,
        pub app_url: String,
        pub owner_url: String,
        /// Checked in `create`, so that `Drop` reads no variable and cannot panic on one.
        super_url: String,
        pub app: Arc<Db>,
        owner: Db,
        // The shared cluster gate stays held until the database is gone: these fields drop after
        // `Drop::drop` has run `DROP DATABASE`, the connection before the pool that owns it.
        _gate: Conn,
        _admin: Db,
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
            let owner_url = url(OWNER_VAR, &name);
            let super_url = url(SUPER_VAR, "postgres");
            // Verify superuser URL and owner URL have the same host and port before creating the database.
            same_host_and_port(&super_url, &owner_url)
                .unwrap_or_else(|why| panic!("superuser and owner URLs: {why}"));
            let admin = Db::connect_owner(&url(OWNER_VAR, &admin_db))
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
            TestDb {
                app: Arc::new(Db::connect(&app_url, 8).await.expect("app role")),
                owner: Db::connect(&owner_url, 2).await.expect("owner"),
                _gate: gate,
                _admin: admin,
                owner_url,
                super_url,
                app_url,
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

        /// Trigger the drop via the Drop impl (called on drop).
        pub async fn drop_database(self) {
            drop(self);
        }
    }

    impl Drop for TestDb {
        fn drop(&mut self) {
            let name = self.name.clone();
            let super_url_string = self.super_url.clone();
            // A fresh thread and runtime: `Drop` cannot await.
            let outcome = std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| format!("cannot create runtime: {e}"))?;
                rt.block_on(async move {
                    let super_db = Db::connect_owner(&super_url_string)
                        .await
                        .map_err(|e| format!("cannot connect as superuser: {e}"))?;
                    let client = super_db
                        .client()
                        .await
                        .map_err(|e| format!("cannot get superuser connection: {e}"))?;
                    client
                        .execute(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"), &[])
                        .await
                        .map_err(|e| format!("cannot drop database: {e}"))
                        .map(|_| ())
                })
            })
            .join();
            // Report failure only if not already panicking.
            match outcome {
                Ok(Ok(())) => {} // Success
                Ok(Err(e)) => {
                    if std::thread::panicking() {
                        eprintln!("test database {} could not be dropped: {}", self.name, e);
                    } else {
                        panic!("test database {} could not be dropped: {}", self.name, e);
                    }
                }
                Err(_) => {
                    let message = "the cleanup thread panicked";
                    if std::thread::panicking() {
                        eprintln!(
                            "test database {} could not be dropped: {}",
                            self.name, message
                        );
                    } else {
                        panic!(
                            "test database {} could not be dropped: {}",
                            self.name, message
                        );
                    }
                }
            }
        }
    }

    /// A gateway with an open CA on `db`, not listening.
    pub async fn gateway(db: &TestDb) -> Arc<super::Gateway> {
        let ca = super::load_ca(&db.app, &master()).await.expect("CA");
        let metrics = Arc::new(crate::metrics::Metrics::new());
        let config = node_config(8443, &[]);
        Arc::new(super::Gateway::new(db.app.clone(), ca, config, metrics).expect("gateway"))
    }

    /// The configuration of the node channel on `port`: the defaults, then `vars`.
    pub fn node_config(port: u16, vars: &[(&str, &str)]) -> crate::config::NodeConfig {
        let url = format!("https://127.0.0.1:{port}");
        crate::config::NodeConfig::from_env(&|name| {
            vars.iter()
                .find(|(var, _)| *var == name)
                .map(|(_, value)| (*value).to_owned())
                .or_else(|| match name {
                    "WB_NODE_GATEWAY_URL" => Some(url.clone()),
                    "WB_MASTER_KEY_FILE" => Some("/unused".to_owned()),
                    _ => None,
                })
        })
        .expect("node configuration")
    }

    pub fn master() -> MasterKey {
        let path = std::env::temp_dir().join(format!("wb-test-key-{}", Uuid::now_v7().simple()));
        std::fs::write(&path, "ab".repeat(32)).expect("key file");
        let loaded = crate::config::load_master_key(&path).expect("master key");
        std::fs::remove_file(&path).expect("remove");
        loaded.key
    }

    // ---- T17 database drop tests ----

    /// Whether the cluster still has a database `name`.
    async fn database_exists(name: &str) -> bool {
        let admin = Db::connect_owner(&url(OWNER_VAR, "postgres"))
            .await
            .expect("admin connection");
        let conn = admin.client().await.expect("connection");
        let count: i64 = conn
            .query_one(
                "SELECT count(*) FROM pg_database WHERE datname = $1",
                &[&name],
            )
            .await
            .expect("query")
            .get(0);
        count > 0
    }

    #[tokio::test]
    async fn fifty_test_databases_leave_none_behind() {
        for _ in 0..50 {
            let db = TestDb::create().await;
            let name = db.name.clone();
            let (tx, rx) = tokio::sync::oneshot::channel();
            // A task that holds a pooled connection until it is aborted: the drop must not wait for it.
            let task = tokio::spawn({
                let app = db.app.clone();
                async move {
                    let conn = app.client().await.expect("the app role connects");
                    tx.send(()).expect("the test waits");
                    std::future::pending::<()>().await;
                    drop(conn);
                }
            });
            rx.await.expect("the task holds its connection");
            assert!(database_exists(&name).await);
            db.drop_database().await;
            task.abort();
            assert!(
                !database_exists(&name).await,
                "database {name} was not dropped"
            );
        }
    }

    /// A test that panics with its database alive: `Drop` runs during the unwinding (so it must
    /// not panic itself) and the database is gone afterwards.
    #[test]
    fn a_panicking_test_leaves_no_database() {
        use std::panic::AssertUnwindSafe;
        use std::sync::Mutex;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let name = Mutex::new(None::<String>);
        let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
            rt.block_on(async {
                let db = TestDb::create().await;
                *name.lock().unwrap() = Some(db.name.clone());
                panic!("simulated test failure");
            })
        }));
        let payload = outcome.expect_err("the test body must have panicked");
        assert_eq!(
            payload.downcast_ref::<&str>().copied(),
            Some("simulated test failure"),
            "the panic is the simulated one, not one of the cleanup"
        );
        let name = name
            .lock()
            .unwrap()
            .clone()
            .expect("the database was created");
        assert!(name.starts_with(&format!("wb_t_srv_{}_", std::process::id())));
        let exists = rt.block_on(database_exists(&name));
        assert!(!exists, "database {name} survived a panicking test");
    }

    #[test]
    fn same_host_and_port_checks_host_and_port() {
        let owner = "postgres://user:pass@127.0.0.1:12345/db";
        let super_same = "postgres://user:pass@127.0.0.1:12345/postgres";
        let super_port = "postgres://user:pass@127.0.0.1:12346/postgres";
        let super_host = "postgres://user:pass@localhost:12345/postgres";
        assert!(same_host_and_port(super_same, owner).is_ok());
        assert!(same_host_and_port(super_port, owner).is_err());
        assert!(same_host_and_port(super_host, owner).is_err());
    }
}

#[cfg(test)]
pub(crate) mod tests {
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

    use super::testing::{TestDb, master, node_config};
    use super::*;
    use crate::api::state::Caller;

    pub(crate) struct Node {
        pub db: TestDb,
        pub gw: Arc<Gateway>,
        pub port: u16,
        pub metrics: Arc<Metrics>,
        stop: oneshot::Sender<()>,
        server: tokio::task::JoinHandle<Result<(), String>>,
    }

    async fn start(limits: Limits) -> Node {
        start_with(limits, &[]).await
    }

    /// A listening gateway on its own database; `vars` are variables of the node channel.
    pub(crate) async fn start_with(limits: Limits, vars: &[(&str, &str)]) -> Node {
        let db = TestDb::create().await;
        let ca = load_ca(&db.app, &master()).await.expect("CA");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let metrics = Arc::new(Metrics::new());
        let config = node_config(port, vars);
        let gw = Arc::new(Gateway::new(db.app.clone(), ca, config, metrics.clone()).unwrap());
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
        pub(crate) async fn channel(&self, identity: Option<(&str, &str)>) -> Channel {
            self.try_channel(identity).await.expect("connect")
        }

        pub(crate) async fn try_channel(&self, identity: Option<(&str, &str)>) -> Option<Channel> {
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

        pub(crate) async fn token(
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

        pub(crate) async fn stop(self) {
            let _ = self.stop.send(());
            self.server.await.unwrap().expect("the listener stops");
            assert!(!self.gw.is_listening(), "not after it");
            drop(self.gw);
            self.db.drop_database().await;
        }
    }

    pub(crate) fn request(secret: &str, hostname: &str) -> (KeyPair, pb::EnrollRequest) {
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

    pub(crate) async fn enroll(
        node: &Node,
        secret: &str,
    ) -> Result<(KeyPair, pb::EnrollResponse), Status> {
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

    /// 9B-08 on the node channel: one line for each lost record, whether its write failed or was
    /// dropped; none for a written one, and none for a repeat that the window suppresses.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_lost_refusal_record_is_logged_exactly_once() {
        use crate::api::state::testing::{captured, field};

        let db = TestDb::create().await;
        let gw = super::testing::gateway(&db).await;
        let rec = NewAudit {
            organization_id: None,
            actor_type: wb_domain::entity::ActorType::System,
            actor_id: None,
            action: "secret.denied",
            target_type: "installation",
            target_id: None,
            outcome: wb_domain::entity::AuditOutcome::Denied,
            correlation_id: None,
            details: serde_json::json!({}),
            client_ip: None,
        };
        let [recorded, noted, committed, later] = [(); 4].map(|()| Uuid::now_v7());
        let action = "secret.denied";
        let soon = Duration::from_millis(500);
        let (log, _second, _guard) = captured();
        let lines = || log.of_kind("audit_failed");

        // Dropped while the audit lock is held.
        let lock = db.sql().await;
        lock.batch_execute("BEGIN; LOCK TABLE audit_record IN ACCESS EXCLUSIVE MODE")
            .await
            .expect("lock");
        let cut = tokio::time::timeout(soon, gw.record_refusal(recorded, action, &rec)).await;
        assert!(cut.is_err());
        assert_eq!(lines().len(), 1, "record_refusal: {:?}", lines());
        assert_eq!(field(&lines()[0], "action"), action);
        let cut = tokio::time::timeout(soon, gw.note_refusal(noted, action, &rec)).await;
        assert!(cut.is_err());
        assert_eq!(lines().len(), 2, "note_refusal: {:?}", lines());
        let mut conn = gw.db.client().await.expect("pool");
        let tx = wb_store::db::begin(&mut conn).await.expect("begin");
        let cut = tokio::time::timeout(soon, gw.commit_refusal(tx, committed, action, &rec)).await;
        assert!(cut.is_err());
        assert_eq!(lines().len(), 3, "commit_refusal: {:?}", lines());
        drop(conn);
        lock.batch_execute("ROLLBACK").await.expect("unlock");

        // Failed. The cut calls gave their slots back, but `note_refusal` keeps its own.
        db.run("REVOKE INSERT ON audit_record FROM wb_app").await;
        assert!(gw.record_refusal(recorded, action, &rec).await.is_err());
        assert_eq!(lines().len(), 4, "record_refusal: {:?}", lines());
        gw.note_refusal(later, action, &rec).await;
        assert_eq!(lines().len(), 5, "note_refusal: {:?}", lines());
        let mut conn = gw.db.client().await.expect("pool");
        let tx = wb_store::db::begin(&mut conn).await.expect("begin");
        let answer = gw.commit_refusal(tx, committed, action, &rec).await;
        assert!(answer.is_err());
        assert_eq!(lines().len(), 6, "commit_refusal: {:?}", lines());

        // Written, then suppressed by the window: the second one does not touch the table.
        db.run("GRANT INSERT ON audit_record TO wb_app").await;
        gw.record_refusal(recorded, action, &rec)
            .await
            .expect("written");
        db.run("REVOKE INSERT ON audit_record FROM wb_app").await;
        gw.record_refusal(recorded, action, &rec)
            .await
            .expect("suppressed");
        let tx = wb_store::db::begin(&mut conn).await.expect("begin");
        gw.commit_refusal(tx, recorded, action, &rec)
            .await
            .expect("suppressed");
        assert_eq!(lines().len(), 6, "{:?}", lines());
        assert_eq!(db.count("SELECT count(*) FROM audit_record").await, 1);
        drop((conn, lock, gw));
        db.drop_database().await;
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
        for path in [
            "/workbench.node.v1.NodeGateway/Connect",
            "/workbench.node.v1.NodeGateway/RenewCertificate",
            "/workbench.node.v1.NodeGateway/UploadArtifact",
            "/workbench.node.v1.NodeGateway/FetchSecret",
            "/workbench.node.v1.NodeGateway/Nope",
            "/evil.v1.NodeGateway/Enroll",
            "/Enroll",
        ] {
            // A refused call closes its connection: one per call.
            assert_eq!(
                raw(&node.channel(None).await, path).await,
                ("16".to_owned(), "certificate_required".to_owned()),
                "{path}"
            );
        }
        let (status, message) = raw(&node.channel(None).await, layer::ENROLL_PATH).await;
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
        // No session on the connection: nothing is renewed, and the CSR is not read.
        refused(
            client
                .renew_certificate(pb::RenewCertificateRequest::default())
                .await
                .unwrap_err(),
            Code::Unavailable,
            "session_unsettled",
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
            per_address: 32,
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
        let place = Addresses::default()
            .take("127.0.0.1".parse().unwrap(), 1)
            .unwrap();
        let mut stream = NodeStream::new(
            tcp,
            NodeConnInfo::new(None),
            Duration::from_millis(20),
            place,
            slots.try_acquire_owned().unwrap(),
        );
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

    /// 8B-16: the count per address, the /64 rule, and the place given back on drop.
    #[test]
    fn an_address_has_its_places_and_gets_each_back() {
        let addresses = Addresses::default();
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let one = addresses.take(ip("2001:db8::1"), 2).unwrap();
        let two = addresses.take(ip("2001:db8::2"), 2).unwrap();
        assert!(addresses.take(ip("2001:db8::3"), 2).is_none(), "one /64");
        assert!(addresses.take(ip("2001:db8:0:1::1"), 2).is_some());
        let mapped = addresses.take(ip("192.0.2.1"), 1).unwrap();
        assert!(addresses.take(ip("::ffff:192.0.2.1"), 1).is_none());
        assert!(addresses.take(ip("192.0.2.2"), 1).is_some());
        drop(one);
        let again = addresses.take(ip("2001:db8::3"), 2).expect("given back");
        drop((two, again, mapped));
        assert!(addresses.0.lock().unwrap().is_empty(), "no entry stays");
    }

    /// 8B-16 on the listener: the cap per address, and a place that the global cap refuses is given
    /// back.
    #[tokio::test]
    async fn a_refused_connection_leaves_no_place_and_no_slot_behind() {
        for (per_address, slots, refused_by) in [(1, 8, "address"), (8, 1, "all")] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let at = listener.local_addr().unwrap();
            let metrics = Arc::new(Metrics::new());
            let mut incoming = Incoming {
                listener,
                slots: Arc::new(Semaphore::new(slots)),
                addresses: Addresses::default(),
                per_address,
                warned: DenyWindow::default(),
                uncertified: Duration::from_secs(30),
                metrics: metrics.clone(),
                pause: None,
            };
            let _one = std::net::TcpStream::connect(at).unwrap();
            let _two = std::net::TcpStream::connect(at).unwrap();
            let mut next = async || {
                std::future::poll_fn(|cx| Pin::new(&mut incoming).poll_next(cx))
                    .await
                    .unwrap()
                    .unwrap()
            };
            let first = next().await;
            let waited = tokio::time::timeout(Duration::from_millis(300), next()).await;
            assert!(waited.is_err(), "{refused_by}: the second is not passed on");
            let open = |a: &Addresses| a.0.lock().unwrap().values().sum::<usize>();
            assert_eq!(open(&incoming.addresses), 1, "{refused_by}");
            assert_eq!(incoming.slots.available_permits(), slots - 1);
            assert!(
                metrics
                    .render()
                    .contains("\nwb_node_connections_refused_total 1\n")
            );
            drop(first);
            assert_eq!(open(&incoming.addresses), 0, "{refused_by}");
            assert_eq!(incoming.slots.available_permits(), slots);
        }
    }

    /// 2.13: a connection told to close ends one second later, also when it is idle; a finished
    /// close is not polled again.
    #[tokio::test]
    async fn an_idle_connection_told_to_close_ends_a_second_later() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (tcp, _) = listener.accept().await.unwrap();
        let place = Addresses::default()
            .take("127.0.0.1".parse().unwrap(), 1)
            .unwrap();
        let info = NodeConnInfo::new(None);
        info.certified.store(true, Ordering::Relaxed);
        // Told before the first poll: not lost.
        info.close_soon();
        let slots = Arc::new(Semaphore::new(1));
        let slot = slots.try_acquire_owned().unwrap();
        let mut stream = NodeStream::new(tcp, info, Duration::from_secs(30), place, slot);
        let started = Instant::now();
        let mut byte = [0u8; 1];
        // The peer sends nothing: only the close wakes this read.
        let read = tokio::time::timeout(
            Duration::from_secs(5),
            std::future::poll_fn(|cx| {
                Pin::new(&mut stream).poll_read(cx, &mut ReadBuf::new(&mut byte))
            }),
        )
        .await
        .expect("woken");
        assert_eq!(read.unwrap_err().kind(), io::ErrorKind::TimedOut);
        let waited = started.elapsed();
        assert!(waited >= Duration::from_millis(900), "{waited:?}");
        assert!(
            stream
                .check_deadline(&mut Context::from_waker(std::task::Waker::noop()))
                .is_err()
        );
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
