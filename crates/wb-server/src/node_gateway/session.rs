//! The `Connect` sessions (docs/specs/WB-008-tasks.md 2.10, 2.12, 2.13): the budget per node and
//! certificate, the places of the accept check, the order on the stream, and one transaction per message, each with
//! the accept check first.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::{Notify, Semaphore, mpsc, watch};
use tonic::codegen::tokio_stream::wrappers::ReceiverStream;
use tonic::{Code, Status, Streaming};
use uuid::Uuid;
use wb_domain::entity::{ActorType, AuditOutcome};
use wb_domain::event::{EventPayload, NodeAvailablePayload};
use wb_proto::pb;
use wb_proto::pb::control_message::Body as Control;
use wb_proto::pb::daemon_message::Body as Daemon;
use wb_store::audit::NewAudit;

use crate::node_gateway::pki::{CERTIFICATE_EXPIRED, NodeIdentity};
use crate::node_gateway::{Gateway, NodeConnInfo, append_node_event};

/// Calls of `FetchSecret`, `UploadArtifact` and the first check of `Connect` that may be in the
/// database at once. The pool has 16 connections, so these can never use it up.
const PLACES: usize = 4;
/// The same for `Enroll`, apart from them: its callers have no certificate.
const ENROLL_PLACES: usize = 4;
/// The limit of the work of a task that holds a place. Without it, a database that does not answer
/// keeps the place until the operating system gives up on the connection.
const TASK_LIMIT_MS: u64 = 20_000;
const BUDGET_WINDOW: Duration = Duration::from_secs(60);
/// Limits of a capability report (8B-15). The whole message also fits the cap of the listener.
const MAX_CAPABILITIES: usize = 64;
const MAX_KEY: usize = 128;
const MAX_VALUE: usize = 4 * 1024;
const MAX_VERSION: usize = 32;
/// `Hello.protocol_version` of this server.
const PROTOCOL_VERSION: u32 = 1;

/// Database and decode failures of a node call: the daemon retries.
fn unavailable_status() -> Status {
    Status::unavailable("unavailable")
}

fn violation_status() -> Status {
    Status::invalid_argument("protocol_violation")
}

// ---- the budget per node and certificate ----

/// A fixed window of one minute per node and certificate serial, from its first count. By serial,
/// so that the holder of a replaced certificate cannot use up the budget of the current one.
/// Bounded: only unexpired certificates of our CA pass the layer, each issued for an enrollment
/// token or a renewal, and a window that is over leaves when a new one is added.
// ponytail: a fixed window allows twice the budget across its border; a sliding one costs a queue
// per key.
pub struct Budget {
    limit: u32,
    windows: Mutex<HashMap<(Uuid, String), (Instant, u32)>>,
}

impl Budget {
    /// `2 * ceil(60000 / heartbeat) + 20` per minute (2.13).
    pub fn new(heartbeat_ms: u64) -> Budget {
        Budget {
            limit: u32::try_from(2 * 60_000u64.div_ceil(heartbeat_ms.max(1)) + 20)
                .unwrap_or(u32::MAX),
            windows: Mutex::default(),
        }
    }

    /// Counts one call of the certificate `serial` of `node` at `now`; `false` when its window is
    /// full.
    pub fn take(&self, node: Uuid, serial: &str, now: Instant) -> bool {
        let mut windows = self.windows.lock().unwrap_or_else(PoisonError::into_inner);
        let open = |start: Instant| now.saturating_duration_since(start) < BUDGET_WINDOW;
        let key = (node, serial.to_owned());
        match windows.get_mut(&key) {
            Some((start, count)) if open(*start) => {
                let within = *count < self.limit;
                *count += u32::from(within);
                within
            }
            _ => {
                windows.retain(|_, (start, _)| open(*start));
                windows.insert(key, (now, 1));
                true
            }
        }
    }
}

// ---- the sessions of this process ----

struct Entry {
    session_id: Uuid,
    boot_id: Uuid,
    /// Told when a newer session of the node takes the entry.
    replaced: Arc<Notify>,
}

/// What the gateway keeps in memory about connected nodes.
pub struct Live {
    pub budget: Budget,
    pub places: Arc<Semaphore>,
    /// Held by each task of `Enroll` (`enroll.rs`).
    pub enroll_places: Arc<Semaphore>,
    /// `TASK_LIMIT_MS`; only the tests change it.
    pub task_limit_ms: AtomicU64,
    sessions: Mutex<HashMap<Uuid, Entry>>,
    stopping: watch::Sender<bool>,
}

impl Live {
    pub fn new(heartbeat_ms: u64) -> Live {
        Live {
            budget: Budget::new(heartbeat_ms),
            places: Arc::new(Semaphore::new(PLACES)),
            enroll_places: Arc::new(Semaphore::new(ENROLL_PLACES)),
            task_limit_ms: AtomicU64::new(TASK_LIMIT_MS),
            sessions: Mutex::default(),
            stopping: watch::Sender::new(false),
        }
    }

    /// Ends every session with `unavailable`, also one that starts later.
    pub fn stop(&self) {
        self.stopping.send_replace(true);
    }

    /// The work of a task within its limit; `None` past it, with the work dropped.
    pub async fn within_limit<F: Future>(&self, work: F) -> Option<F::Output> {
        let limit = Duration::from_millis(self.task_limit_ms.load(Ordering::Relaxed));
        tokio::time::timeout(limit, work).await.ok()
    }

    /// Resolves once `stop` was called, also when that was before.
    pub async fn stopped(&self) {
        let _ = self.stopping.subscribe().wait_for(|s| *s).await;
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, Entry>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub fn session_of(&self, node: Uuid) -> Option<Uuid> {
        self.sessions().get(&node).map(|e| e.session_id)
    }
}

/// The map entry and the gauge of one session, given back on every path, also a panic.
struct Registered {
    gw: Arc<Gateway>,
    node_id: Uuid,
    session_id: Uuid,
}

impl Registered {
    fn new(gw: &Arc<Gateway>, node_id: Uuid, boot_id: Uuid, replaced: Arc<Notify>) -> Registered {
        let session_id = Uuid::now_v7();
        let old = gw.live.sessions().insert(
            node_id,
            Entry {
                session_id,
                boot_id,
                replaced,
            },
        );
        if let Some(old) = old {
            old.replaced.notify_one();
            // One line after a restart of the daemon is normal, a repeated one is not.
            if old.boot_id != boot_id
                && gw
                    .refusals
                    .reserve(node_id, "node_session_replaced", Instant::now())
            {
                tracing::warn!(
                    kind = "node_session_replaced",
                    node_id = %node_id,
                    old_session_id = %old.session_id,
                    session_id = %session_id,
                    "a session of another daemon process replaced this one"
                );
            }
        }
        gw.metrics.stream_opened();
        Registered {
            gw: gw.clone(),
            node_id,
            session_id,
        }
    }
}

impl Drop for Registered {
    fn drop(&mut self) {
        let mut sessions = self.gw.live.sessions();
        if sessions
            .get(&self.node_id)
            .is_some_and(|e| e.session_id == self.session_id)
        {
            sessions.remove(&self.node_id);
        }
        self.gw.metrics.stream_closed();
    }
}

// ---- admission and refusal ----

impl Gateway {
    /// One `warn` per node and window for a refused call or stream.
    fn log_refused(&self, node: Uuid, reason: &str, cause: &str, error: &str) {
        if self
            .refusals
            .reserve(node, "node_session_refused", Instant::now())
        {
            tracing::warn!(
                kind = "node_session_refused",
                node_id = %node,
                reason,
                cause,
                error,
                "node call refused"
            );
        }
    }

    pub(super) fn refuse_unavailable(&self, node: Uuid, cause: &str, error: &str) -> Status {
        self.log_refused(node, "unavailable", cause, error);
        unavailable_status()
    }

    /// Counts one call or message of the certificate, before any database access.
    fn within_budget(&self, node: &NodeIdentity) -> Result<(), Status> {
        if self
            .live
            .budget
            .take(node.node_id, &node.serial, Instant::now())
        {
            Ok(())
        } else {
            Err(self.refuse_unavailable(node.node_id, "budget", ""))
        }
    }

    /// The answer to a failed accept check: the connection closes after it. A superseded certificate
    /// is audited; the answer does not depend on the record. The caller has given its database
    /// connection back.
    async fn refuse(
        &self,
        node: &NodeIdentity,
        accept: wb_store::nodes::NodeAccept,
        conn: &NodeConnInfo,
    ) -> Status {
        conn.close_soon();
        let status = match accept.verdict {
            wb_store::nodes::AcceptVerdict::Disabled => Status::permission_denied("node_disabled"),
            wb_store::nodes::AcceptVerdict::Expired => Status::unauthenticated(CERTIFICATE_EXPIRED),
            _ => Status::unauthenticated("certificate_superseded"),
        };
        self.log_refused(node.node_id, status.message(), "", "");
        if status.message() == "certificate_superseded" {
            let rec = NewAudit {
                organization_id: accept.organization_id,
                actor_type: ActorType::Node,
                actor_id: Some(node.node_id),
                action: "node.cert_refused",
                target_type: "execution_node",
                target_id: Some(node.node_id.to_string()),
                outcome: AuditOutcome::Denied,
                correlation_id: None,
                details: json!({ "reason": "certificate_superseded", "certSerial": node.serial }),
                client_ip: conn.peer.map(|a| a.ip()),
            };
            self.note_refusal(node.node_id, "node.cert_refused", &rec)
                .await;
        }
        status
    }

    /// Budget and a place, then, in a task of its own, the accept check without a lock (`Connect`,
    /// `FetchSecret`, `UploadArtifact`) and for `FetchSecret` (`secret`) the `secret.denied` record.
    /// A client that cancels drops only the wait: the record is still written, or its window slot
    /// given back. The place goes with the task, so cancelled calls cannot pile up.
    pub(super) async fn admit(
        self: Arc<Self>,
        node: NodeIdentity,
        conn: NodeConnInfo,
        secret: bool,
    ) -> Result<(), Status> {
        self.within_budget(&node)?;
        // Never waits: none free is a refusal.
        let Ok(place) = self.live.places.clone().try_acquire_owned() else {
            return Err(self.refuse_unavailable(node.node_id, "busy", ""));
        };
        let gw = self.clone();
        tokio::spawn(async move {
            let _place = place;
            let work = async {
                let accept = async {
                    let db = gw.db.client().await?;
                    wb_store::nodes::get_node_accept(
                        &db,
                        node.node_id,
                        &node.serial,
                        node.not_after,
                        false,
                    )
                    .await
                }
                .await
                .map_err(|e| gw.refuse_unavailable(node.node_id, "database", &e.to_string()))?;
                if accept.verdict != wb_store::nodes::AcceptVerdict::Accepted {
                    return Err(gw.refuse(&node, accept, &conn).await);
                }
                if secret {
                    gw.record_secret_denied(&node, accept.organization_id, &conn)
                        .await?;
                }
                Ok(())
            };
            gw.live
                .within_limit(work)
                .await
                .unwrap_or_else(|| Err(gw.refuse_unavailable(node.node_id, "time_limit", "")))
        })
        .await
        // Only a panic of the task.
        .unwrap_or_else(|_| Err(unavailable_status()))
    }

    async fn record_secret_denied(
        &self,
        node: &NodeIdentity,
        organization_id: Option<Uuid>,
        conn: &NodeConnInfo,
    ) -> Result<(), Status> {
        let rec = NewAudit {
            organization_id,
            actor_type: ActorType::Node,
            actor_id: Some(node.node_id),
            action: "secret.denied",
            target_type: "execution_node",
            target_id: Some(node.node_id.to_string()),
            outcome: AuditOutcome::Denied,
            correlation_id: None,
            details: json!({ "reason": "not_dispatched" }),
            client_ip: conn.peer.map(|a| a.ip()),
        };
        self.record_refusal(node.node_id, "secret.denied", &rec)
            .await
            .map_err(|e| {
                tracing::error!(kind = "audit_failed", error = %e, "secret.denied not recorded");
                unavailable_status()
            })
    }
}

// ---- what a message asks for ----

/// The small copy of one message; the decoded message is gone before the first `await` (2.12).
#[derive(Debug, PartialEq)]
enum Op {
    Hello {
        boot_id: Uuid,
        daemon_version: String,
        capacity: (i32, i32),
        capabilities: Vec<(String, Value)>,
    },
    Heartbeat {
        capacity: Option<(i32, i32)>,
    },
    Capabilities(Vec<(String, Value)>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bad {
    Violation,
    Upgrade,
}

/// `MAJOR.MINOR` of three decimal numbers.
fn version(text: &str) -> Option<(u64, u64)> {
    if text.len() > MAX_VERSION {
        return None;
    }
    let mut parts = text.split('.').map(|p| {
        p.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| p.parse::<u64>().ok())
            .flatten()
    });
    let (major, minor, _patch) = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some((major, minor))
}

/// docs/p0/01 section 10: the same major, and the minor of the server or the one before.
fn supported(daemon: (u64, u64), server: (u64, u64)) -> bool {
    daemon.0 == server.0 && (daemon.1 == server.1 || Some(daemon.1) == server.1.checked_sub(1))
}

fn holds_nul(value: &Value) -> bool {
    match value {
        Value::String(s) => s.contains('\0'),
        Value::Array(items) => items.iter().any(holds_nul),
        Value::Object(map) => map.iter().any(|(k, v)| k.contains('\0') || holds_nul(v)),
        _ => false,
    }
}

/// `None` when any entry breaks a rule, so that nothing of the report is stored.
fn capabilities(list: Vec<pb::Capability>) -> Option<Vec<(String, Value)>> {
    if list.len() > MAX_CAPABILITIES {
        return None;
    }
    let mut seen = HashSet::new();
    list.into_iter()
        .map(|c| {
            let key_ok = !c.key.is_empty()
                && c.key.len() <= MAX_KEY
                && c.key
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-/".contains(&b));
            if !key_ok || !seen.insert(c.key.clone()) {
                return None;
            }
            // Absent, and a NaN or an infinity (`to_value` fails), are breaches, never a `null`.
            let value = c.value.filter(|v| v.kind.is_some())?;
            let value = serde_json::to_value(value).ok()?;
            (value.to_string().len() <= MAX_VALUE && !holds_nul(&value)).then_some((c.key, value))
        })
        .collect()
}

/// `capacity_total` and `capacity_used`; above the range of the column is its maximum.
fn capacity(c: &pb::Capacity) -> (i32, i32) {
    let clamp = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
    (clamp(c.max_workers), clamp(c.running_workers))
}

/// Checks one message without the database and takes it apart. `first`: only `Hello` may come, and
/// after it no other `Hello`.
fn read(message: pb::DaemonMessage, first: bool, server: (u64, u64)) -> Result<Op, Bad> {
    match (message.body, first) {
        (Some(Daemon::Hello(hello)), true) => {
            if hello.protocol_version != PROTOCOL_VERSION {
                return Err(Bad::Upgrade);
            }
            let daemon = version(&hello.binary_version).ok_or(Bad::Violation)?;
            if !supported(daemon, server) {
                return Err(Bad::Upgrade);
            }
            Ok(Op::Hello {
                boot_id: Uuid::parse_str(&hello.boot_id).map_err(|_| Bad::Violation)?,
                capacity: capacity(&hello.capacity.ok_or(Bad::Violation)?),
                capabilities: capabilities(hello.capabilities).ok_or(Bad::Violation)?,
                daemon_version: hello.binary_version,
            })
        }
        (Some(Daemon::Heartbeat(beat)), false) => Ok(Op::Heartbeat {
            capacity: beat.capacity.as_ref().map(capacity),
        }),
        (Some(Daemon::CapabilityReport(report)), false) => capabilities(report.capabilities)
            .map(Op::Capabilities)
            .ok_or(Bad::Violation),
        // `EventBatch` and `CommandReceipt` come with part D and M4.
        _ => Err(Bad::Violation),
    }
}

// ---- the stream ----

pub type ControlStream = ReceiverStream<Result<pb::ControlMessage, Status>>;

/// Why a session ends: the reason of the log line, and the last item of the stream (`None` when the
/// client is gone).
struct End {
    reason: &'static str,
    status: Option<Status>,
}

impl End {
    fn with(status: Status, reason: &'static str) -> End {
        End {
            reason,
            status: Some(status),
        }
    }

    fn violation() -> End {
        End::with(violation_status(), "protocol_violation")
    }

    fn refused(status: Status) -> End {
        let reason = match status.message() {
            "node_disabled" => "node_disabled",
            "certificate_expired" => CERTIFICATE_EXPIRED,
            "certificate_superseded" => "certificate_superseded",
            _ => "unavailable",
        };
        End::with(status, reason)
    }
}

/// Step 1 to 3 of 2.12: the one-`Connect` flag, the budget, a place and the accept check. A refusal
/// is the status of the call; else the call is answered at once and the session runs on its own.
pub async fn connect(
    gw: Arc<Gateway>,
    node: NodeIdentity,
    conn: NodeConnInfo,
    inbound: Streaming<pb::DaemonMessage>,
) -> Result<ControlStream, Status> {
    // Taken before the check and never given back.
    if conn.take_connect() {
        gw.log_refused(node.node_id, "protocol_violation", "", "");
        return Err(violation_status());
    }
    gw.clone().admit(node.clone(), conn.clone(), false).await?;
    // Room for `Welcome` and the last status, so that the session never waits for the client.
    let (tx, rx) = mpsc::channel(2);
    tokio::spawn(async move {
        let mut session = None;
        let end = drive(&gw, &node, &conn, inbound, &tx, &mut session).await;
        match &session {
            Some(registered) => {
                tracing::info!(
                    kind = "node_session_ended",
                    node_id = %node.node_id,
                    session_id = %registered.session_id,
                    reason = end.reason,
                    "node session ended"
                );
            }
            None => {
                if let Some(status) = &end.status {
                    gw.log_refused(node.node_id, status.message(), "", "");
                }
            }
        }
        // Out of the map before the client hears of the end.
        drop(session);
        if let Some(status) = end.status {
            let _ = tx.try_send(Err(status));
        }
    });
    Ok(ReceiverStream::new(rx))
}

/// Reads until the session ends. One message at a time, so a session uses at most one database
/// connection and a flood waits in the HTTP/2 window.
async fn drive(
    gw: &Arc<Gateway>,
    node: &NodeIdentity,
    conn: &NodeConnInfo,
    mut inbound: Streaming<pb::DaemonMessage>,
    tx: &mpsc::Sender<Result<pb::ControlMessage, Status>>,
    session: &mut Option<Registered>,
) -> End {
    let server = version(env!("CARGO_PKG_VERSION")).unwrap_or_default();
    let lease = Duration::from_millis(gw.config.lease_ms());
    let replaced = Arc::new(Notify::new());
    let stopped = gw.live.stopped();
    tokio::pin!(stopped);
    loop {
        let first = session.is_none();
        let op = tokio::select! {
            biased;
            () = replaced.notified() => {
                return End::with(Status::aborted("session_replaced"), "session_replaced");
            }
            () = &mut stopped => return End::with(unavailable_status(), "server_stopping"),
            () = tx.closed() => return End { reason: "closed", status: None },
            // The message is read and dropped here, before anything waits again.
            next = tokio::time::timeout(lease, inbound.message()) => match next {
                Err(_) => {
                    // A silent peer must not keep its place (2.7).
                    conn.close_soon();
                    return End::with(unavailable_status(), "silent");
                }
                Ok(Ok(Some(message))) => read(message, first, server),
                Ok(Ok(None)) => return End { reason: "closed", status: None },
                // Over the cap (`OUT_OF_RANGE`) or not decodable (`INTERNAL`); the text of `tonic`
                // is never passed on. Anything else is a lost client.
                Ok(Err(e)) if matches!(e.code(), Code::OutOfRange | Code::Internal) => {
                    return End::violation();
                }
                Ok(Err(_)) => return End { reason: "closed", status: None },
            },
        };
        let op = match op {
            Ok(op) => op,
            Err(Bad::Violation) => return End::violation(),
            Err(Bad::Upgrade) => {
                return End::with(
                    Status::failed_precondition("upgrade_required"),
                    "upgrade_required",
                );
            }
        };
        if let Err(status) = gw.within_budget(node) {
            return End::refused(status);
        }
        let hello = match &op {
            Op::Hello {
                boot_id,
                daemon_version,
                ..
            } => Some((*boot_id, daemon_version.clone())),
            _ => None,
        };
        let now = match apply(gw, node, conn, op).await {
            Ok(now) => now,
            Err(status) => return End::refused(status),
        };
        if let Some((boot_id, daemon_version)) = hello {
            let registered = Registered::new(gw, node.node_id, boot_id, replaced.clone());
            let session_id = registered.session_id;
            *session = Some(registered);
            tracing::info!(
                kind = "node_session_started",
                node_id = %node.node_id,
                session_id = %session_id,
                daemon_version,
                "node session started"
            );
            if tx.try_send(Ok(welcome(gw, session_id, now))).is_err() {
                return End {
                    reason: "closed",
                    status: None,
                };
            }
        }
    }
}

fn welcome(gw: &Gateway, session_id: Uuid, now: time::OffsetDateTime) -> pb::ControlMessage {
    let config = &gw.config;
    let mut welcome = pb::Welcome {
        session_id: session_id.to_string(),
        accepted_protocol_version: PROTOCOL_VERSION,
        acks: Vec::new(),
        heartbeat_interval_ms: config.heartbeat_ms,
        lease_ms: config.lease_ms(),
        server_time: Some(Default::default()),
        reconnect_backoff_max_ms: config.reconnect_backoff_max_ms,
        event_ack_timeout_ms: config.event_ack_timeout_ms,
        max_in_flight_events: u32::try_from(config.max_inflight_events).unwrap_or(u32::MAX),
    };
    if let Some(t) = welcome.server_time.as_mut() {
        t.seconds = now.unix_timestamp();
        t.nanos = i32::try_from(now.nanosecond()).unwrap_or_default();
    }
    pb::ControlMessage {
        body: Some(Control::Welcome(welcome)),
    }
}

/// One message in one transaction: the accept check with the row lock first, then its effect.
/// Returns database time (of use for `Hello`), or the status that ends the session.
async fn apply(
    gw: &Gateway,
    node: &NodeIdentity,
    conn: &NodeConnInfo,
    op: Op,
) -> Result<time::OffsetDateTime, Status> {
    let failed =
        |e: wb_store::StoreError| gw.refuse_unavailable(node.node_id, "database", &e.to_string());
    let mut db = gw.db.client().await.map_err(failed)?;
    let tx = wb_store::db::begin(&mut db).await.map_err(failed)?;
    let accept =
        wb_store::nodes::get_node_accept(&tx, node.node_id, &node.serial, node.not_after, true)
            .await
            .map_err(failed)?;
    if accept.verdict != wb_store::nodes::AcceptVerdict::Accepted {
        drop(tx);
        drop(db);
        return Err(gw.refuse(node, accept, conn).await);
    }
    let mut now = time::OffsetDateTime::UNIX_EPOCH;
    let mut back = false;
    match op {
        Op::Hello {
            boot_id,
            daemon_version,
            capacity,
            capabilities,
        } => {
            now = wb_store::nodes::update_node_hello(
                &tx,
                node.node_id,
                &wb_store::nodes::NodeHello {
                    boot_id,
                    daemon_version: &daemon_version,
                    protocol_version: &PROTOCOL_VERSION.to_string(),
                    capacity_total: capacity.0,
                    capacity_used: capacity.1,
                },
            )
            .await
            .map_err(failed)?;
            wb_store::nodes::update_node_first_use(&tx, node.node_id, &node.serial)
                .await
                .map_err(failed)?;
            back = back_online(&tx, node.node_id).await.map_err(failed)?;
            wb_store::nodes::update_node_capabilities(&tx, node.node_id, &capabilities)
                .await
                .map_err(failed)?;
        }
        Op::Heartbeat { capacity } => {
            wb_store::nodes::update_node_heartbeat(&tx, node.node_id, capacity)
                .await
                .map_err(failed)?;
            back = back_online(&tx, node.node_id).await.map_err(failed)?;
        }
        Op::Capabilities(capabilities) => {
            wb_store::nodes::update_node_capabilities(&tx, node.node_id, &capabilities)
                .await
                .map_err(failed)?;
        }
    }
    wb_store::db::commit(tx).await.map_err(failed)?;
    if back {
        tracing::info!(kind = "node_available", node_id = %node.node_id, "node is back online");
    }
    Ok(now)
}

/// `unreachable` to `online` with its one event, in the transaction of the accepted message.
async fn back_online(
    tx: &wb_store::db::Tx<'_>,
    node_id: Uuid,
) -> Result<bool, wb_store::StoreError> {
    let Some((organization_id, at)) = wb_store::nodes::update_node_online(tx, node_id).await?
    else {
        return Ok(false);
    };
    let payload = EventPayload::NodeAvailable(NodeAvailablePayload {});
    append_node_event(tx, node_id, organization_id, &payload, at).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;

    use rcgen::KeyPair;
    use serde::Deserialize;
    use serde::de::value::{Error as DeError, F64Deserializer};
    use tonic::body::Body;
    use tonic::codegen::{Body as _, http};
    use tonic::transport::Channel;
    use tower::ServiceExt;
    use wb_domain::values::NodeKind;
    use wb_proto::pb::node_gateway_client::NodeGatewayClient;

    use super::*;
    use crate::node_gateway::Limits;
    use crate::node_gateway::sweeper::{self, Grace};
    use crate::node_gateway::tests::{Node, enroll, request, start_with};

    /// Sessions that a test does not time: a lease of three minutes.
    const SLOW: [(&str, &str); 1] = [("WB_HEARTBEAT_MS", "60000")];
    /// Lease 2 s, start-up grace 3 s, a tick each second.
    const FAST: [(&str, &str); 3] = [
        ("WB_HEARTBEAT_MS", "1000"),
        ("WB_LEASE_HEARTBEATS", "2"),
        ("WB_RECONNECT_BACKOFF_MAX_MS", "1000"),
    ];

    // ---- messages ----

    fn entry(key: &str, value: Value) -> pb::Capability {
        pb::Capability {
            key: key.to_owned(),
            value: serde_json::from_value(value).ok(),
        }
    }

    /// `n` entries of just under the 4 KiB limit of a value.
    fn large_entries(n: usize) -> Vec<pb::Capability> {
        (0..n)
            .map(|i| entry(&format!("k{i}"), json!("v".repeat(4000))))
            .collect()
    }

    fn capacity_of(max: u32, running: u32) -> pb::Capacity {
        pb::Capacity {
            max_workers: max,
            running_workers: running,
            ..Default::default()
        }
    }

    fn hello_with(version: &str, capabilities: Vec<pb::Capability>) -> pb::Hello {
        pb::Hello {
            protocol_version: 1,
            binary_version: version.to_owned(),
            boot_id: Uuid::now_v7().to_string(),
            capabilities,
            capacity: Some(capacity_of(1, 0)),
            ..Default::default()
        }
    }

    fn message(body: Daemon) -> pb::DaemonMessage {
        pb::DaemonMessage { body: Some(body) }
    }

    fn hello() -> pb::DaemonMessage {
        let capabilities = vec![entry("host/os", json!("linux"))];
        message(Daemon::Hello(hello_with("0.1.0", capabilities)))
    }

    fn heartbeat(capacity: Option<pb::Capacity>) -> pb::DaemonMessage {
        message(Daemon::Heartbeat(pb::Heartbeat {
            capacity,
            ..Default::default()
        }))
    }

    fn report(capabilities: Vec<pb::Capability>) -> pb::DaemonMessage {
        message(Daemon::CapabilityReport(pb::CapabilityReport {
            capabilities,
        }))
    }

    // ---- a daemon ----

    struct Node_ {
        id: Uuid,
        org: Uuid,
        cert: String,
        key: String,
        serial: String,
    }

    async fn enrolled(node: &Node) -> Node_ {
        let (org, caller) = node.db.org_and_user("viewer", false).await;
        let secret = node.token(&caller, org, NodeKind::Personal, None).await;
        let (key, answer): (KeyPair, pb::EnrollResponse) =
            enroll(node, &secret).await.expect("enrolled");
        Node_ {
            id: answer.node_id.parse().expect("node id"),
            org,
            cert: answer.client_certificate_pem,
            key: key.serialize_pem(),
            serial: answer.cert_serial,
        }
    }

    async fn channel(node: &Node, d: &Node_) -> Channel {
        node.channel(Some((&d.cert, &d.key))).await
    }

    struct Peer {
        to: mpsc::Sender<pb::DaemonMessage>,
        from: Streaming<pb::ControlMessage>,
    }

    async fn open(channel: &Channel) -> Result<Peer, Status> {
        let (to, sent) = mpsc::channel(64);
        let from = NodeGatewayClient::new(channel.clone())
            .connect(ReceiverStream::new(sent))
            .await?
            .into_inner();
        Ok(Peer { to, from })
    }

    impl Peer {
        async fn send(&self, message: pb::DaemonMessage) {
            self.to.send(message).await.expect("the stream is open");
        }

        async fn next(&mut self) -> Result<Option<pb::ControlMessage>, Status> {
            tokio::time::timeout(Duration::from_secs(20), self.from.message())
                .await
                .expect("an answer within 20 s")
        }

        async fn welcome(&mut self) -> pb::Welcome {
            match self.next().await.expect("welcome").and_then(|m| m.body) {
                Some(Control::Welcome(welcome)) => welcome,
                other => panic!("no welcome: {other:?}"),
            }
        }

        /// The status that ends the stream.
        async fn refused(&mut self) -> (Code, String) {
            let status = self.next().await.expect_err("a status");
            (status.code(), status.message().to_owned())
        }
    }

    async fn session(channel: &Channel) -> Peer {
        let mut stream = open(channel).await.expect("connect");
        stream.send(hello()).await;
        stream.welcome().await;
        stream
    }

    fn is(got: (Code, String), code: Code, reason: &str) {
        assert_eq!((got.0, got.1.as_str()), (code, reason));
    }

    fn status_of(status: Status) -> (Code, String) {
        (status.code(), status.message().to_owned())
    }

    async fn fetch(channel: &Channel) -> (Code, String) {
        let mut client = NodeGatewayClient::new(channel.clone());
        let call = client.fetch_secret(pb::FetchSecretRequest::default());
        let answer = tokio::time::timeout(Duration::from_secs(10), call)
            .await
            .expect("an answer within 10 s");
        status_of(answer.expect_err("nothing is dispatched"))
    }

    /// Waits for an observable state.
    async fn until<F: Future<Output = bool>>(what: &str, mut holds: impl FnMut() -> F) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !holds().await {
            assert!(Instant::now() < deadline, "{what}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn count_is(node: &Node, sql: &str, want: i64) {
        until(sql, || async { node.db.count(sql).await == want }).await;
    }

    fn events(kind: &str) -> String {
        format!("SELECT count(*) FROM platform_event WHERE event_type = '{kind}'")
    }

    fn audits(action: &str) -> String {
        format!("SELECT count(*) FROM audit_record WHERE action = '{action}'")
    }

    fn open_streams(node: &Node, n: u32) -> bool {
        node.metrics
            .render()
            .contains(&format!("\nwb_grpc_streams_active {n}\n"))
    }

    // ---- pure rules ----

    #[test]
    fn the_budget_is_twice_the_heartbeats_and_twenty_per_fixed_minute() {
        for (heartbeat, limit) in [(15_000, 28), (1_000, 140), (60_000, 22), (7_000, 38)] {
            assert_eq!(Budget::new(heartbeat).limit, limit, "{heartbeat}");
        }
        let budget = Budget::new(60_000);
        let (one, two) = (Uuid::now_v7(), Uuid::now_v7());
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        for i in 0..22 {
            assert!(budget.take(one, "01", at(i)), "{i}");
        }
        assert!(!budget.take(one, "01", at(59)), "full");
        assert!(budget.take(two, "01", at(59)), "per node");
        assert!(budget.take(one, "02", at(59)), "per serial");
        assert!(budget.take(one, "01", at(60)), "the next window");
        // Those of 59 s are over at 119 s and leave when a new one is added.
        assert!(budget.take(Uuid::now_v7(), "01", at(119)));
        let windows = budget.windows.lock().unwrap();
        let has = |node, serial: &str| windows.contains_key(&(node, serial.to_owned()));
        assert!(!has(two, "01") && !has(one, "02") && has(one, "01"));
    }

    #[test]
    fn a_daemon_is_accepted_on_the_minor_of_the_server_and_the_one_before() {
        let server = (0, 1);
        for good in ["0.1.0", "0.1.99", "0.0.9"] {
            assert!(supported(version(good).unwrap(), server), "{good}");
        }
        for old_or_new in ["0.2.0", "1.1.0"] {
            assert!(
                !supported(version(old_or_new).unwrap(), server),
                "{old_or_new}"
            );
        }
        assert!(!supported((2, 0), (2, 2)), "two minors behind");
        let long = format!("0.1.{}", "0".repeat(29));
        for bad in [
            "", "0.1", "0.1.0.0", "0.1.x", "0..1", "+0.1.0", "0.1.0-rc", &long,
        ] {
            assert_eq!(version(bad), None, "{bad:?}");
        }
    }

    /// 8B-15 and the rules of 2.12: one bad entry refuses the whole report.
    #[test]
    fn a_capability_report_is_taken_whole_or_not_at_all() {
        let ok = |list| capabilities(list).is_some();
        assert!(ok(Vec::new()));
        assert!(ok((0..64)
            .map(|i| entry(&format!("k{i}"), json!(i)))
            .collect()));
        assert!(!ok((0..65)
            .map(|i| entry(&format!("k{i}"), json!(i)))
            .collect()));
        assert!(ok(vec![entry(
            &"k".repeat(128),
            json!({"a": [1, true, null]})
        )]));
        assert!(!ok(vec![entry(&"k".repeat(129), json!(1))]));
        // 4096 bytes of JSON text: the string and its two quotes.
        assert!(ok(vec![entry("k", json!("v".repeat(4094)))]));
        assert!(!ok(vec![entry("k", json!("v".repeat(4095)))]));
        for key in ["", "A", "a b", "a\0", "\u{e9}"] {
            assert!(!ok(vec![entry(key, json!(1))]), "{key:?}");
        }
        assert!(!ok(vec![entry("k", json!(1)), entry("k", json!(2))]));
        for value in [json!("a\0"), json!(["a\0"]), json!({"a\0": 1})] {
            assert!(!ok(vec![entry("k", value)]));
        }
        // An escaped backslash before `u0000` is not a NUL.
        assert!(ok(vec![entry("k", json!("\\u0000"))]));
        let mut absent = entry("k", json!(1));
        absent.value = None;
        assert!(!ok(vec![absent]));
        let mut unset = entry("k", json!(1));
        unset.value = Some(Default::default());
        assert!(!ok(vec![unset]), "a value without a kind");
        for number in [f64::NAN, f64::INFINITY] {
            let mut bad = entry("k", json!(1));
            let kind = Deserialize::deserialize(F64Deserializer::<DeError>::new(number));
            bad.value.as_mut().expect("a value").kind = Some(kind.expect("a number kind"));
            assert!(!ok(vec![bad]), "{number}: never a stored null");
        }
    }

    #[test]
    fn the_first_message_is_a_hello_and_only_the_first() {
        let server = (0, 1);
        let read = |m, first| read(m, first, server);
        assert!(matches!(read(hello(), true), Ok(Op::Hello { .. })));
        assert_eq!(read(hello(), false), Err(Bad::Violation));
        assert_eq!(read(heartbeat(None), true), Err(Bad::Violation));
        assert_eq!(read(report(Vec::new()), true), Err(Bad::Violation));
        assert_eq!(
            read(pb::DaemonMessage { body: None }, false),
            Err(Bad::Violation)
        );
        let batch = message(Daemon::EventBatch(pb::EventBatch::default()));
        assert_eq!(read(batch, false), Err(Bad::Violation));
        let receipt = message(Daemon::CommandReceipt(pb::CommandReceipt::default()));
        assert_eq!(read(receipt, false), Err(Bad::Violation));

        let changed = |change: &dyn Fn(&mut pb::Hello)| {
            let mut h = hello_with("0.1.0", Vec::new());
            change(&mut h);
            read(message(Daemon::Hello(h)), true)
        };
        assert_eq!(changed(&|h| h.protocol_version = 2), Err(Bad::Upgrade));
        assert_eq!(
            changed(&|h| h.binary_version = "0.2.0".into()),
            Err(Bad::Upgrade)
        );
        assert_eq!(
            changed(&|h| h.binary_version = "new".into()),
            Err(Bad::Violation)
        );
        assert_eq!(changed(&|h| h.boot_id = "1".into()), Err(Bad::Violation));
        assert_eq!(changed(&|h| h.capacity = None), Err(Bad::Violation));
        assert_eq!(
            changed(&|h| h.capabilities = vec![entry("A", json!(1))]),
            Err(Bad::Violation)
        );
        assert_eq!(
            read(heartbeat(Some(capacity_of(u32::MAX, 2))), false),
            Ok(Op::Heartbeat {
                capacity: Some((i32::MAX, 2))
            })
        );
    }

    // ---- the stream ----

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_session_stores_the_hello_each_heartbeat_and_each_report() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        let channel = channel(&node, &d).await;
        let mut stream = open(&channel).await.expect("connect");
        stream.send(hello()).await;
        let welcome = stream.welcome().await;
        assert_eq!(
            (
                welcome.accepted_protocol_version,
                welcome.heartbeat_interval_ms,
                welcome.lease_ms,
                welcome.reconnect_backoff_max_ms,
                welcome.event_ack_timeout_ms,
                welcome.max_in_flight_events,
            ),
            (1, 60_000, 180_000, 60_000, 30_000, 5_000)
        );
        assert!(welcome.acks.is_empty());
        assert!(welcome.server_time.is_some_and(|t| t.seconds > 0));
        let session_id: Uuid = welcome.session_id.parse().expect("session id");
        assert_eq!(node.gw.live.session_of(d.id), Some(session_id));
        assert!(open_streams(&node, 1));
        let stored = "SELECT count(*) FROM execution_node
            WHERE status = 'online' AND last_boot_id IS NOT NULL AND daemon_version = '0.1.0'
              AND protocol_version = '1' AND capacity_total = 1 AND capacity_used = 0
              AND last_heartbeat_at IS NOT NULL AND cert_first_used_at IS NOT NULL";
        assert_eq!(node.db.count(stored).await, 1);
        let os =
            "SELECT count(*) FROM node_capability WHERE key = 'host/os' AND value = '\"linux\"'";
        assert_eq!(node.db.count(os).await, 1);

        node.db
            .run("UPDATE execution_node SET last_heartbeat_at = now() - interval '1 hour'")
            .await;
        stream.send(heartbeat(Some(capacity_of(4, 3)))).await;
        let beaten = "SELECT count(*) FROM execution_node
            WHERE capacity_total = 4 AND capacity_used = 3
              AND last_heartbeat_at > now() - interval '1 minute'";
        count_is(&node, beaten, 1).await;
        // Without a capacity both numbers stay.
        node.db
            .run("UPDATE execution_node SET last_heartbeat_at = now() - interval '1 hour'")
            .await;
        stream.send(heartbeat(None)).await;
        count_is(&node, beaten, 1).await;

        // 8B-04: the report replaces the set.
        let new = vec![
            entry("host/arch", json!("arm64")),
            entry("x", json!({"n": 1})),
        ];
        stream.send(report(new)).await;
        let replaced = "SELECT count(*) FROM node_capability WHERE key IN ('host/arch', 'x')";
        count_is(&node, replaced, 2).await;
        assert_eq!(
            node.db.count("SELECT count(*) FROM node_capability").await,
            2
        );
        // 8B-05: none of this is an event.
        assert_eq!(
            node.db.count("SELECT count(*) FROM platform_event").await,
            1
        );

        // The daemon closes its half: the session ends and gives everything back.
        drop(stream.to);
        until("the session is gone", || async {
            node.gw.live.session_of(d.id).is_none() && open_streams(&node, 0)
        })
        .await;
        node.stop().await;
    }

    /// 8B-17 and the order of 2.13: one `Connect` per connection, also after the first has ended.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_connection_takes_one_connect_for_its_whole_life() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        let channel = channel(&node, &d).await;
        let first = session(&channel).await;
        let second = open(&channel).await.err().expect("refused");
        is(
            status_of(second),
            Code::InvalidArgument,
            "protocol_violation",
        );
        first.send(heartbeat(Some(capacity_of(2, 1)))).await;
        count_is(
            &node,
            "SELECT count(*) FROM execution_node WHERE capacity_total = 2",
            1,
        )
        .await;
        drop(first);
        until("the session is gone", || async {
            node.gw.live.session_of(d.id).is_none()
        })
        .await;
        let third = open(&channel).await.err().expect("never given back");
        is(
            status_of(third),
            Code::InvalidArgument,
            "protocol_violation",
        );
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_refused_hello_stores_nothing() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        let nothing = "SELECT count(*) FROM execution_node
            WHERE last_boot_id IS NULL AND last_heartbeat_at IS NULL AND cert_first_used_at IS NULL";
        let cases: [(pb::DaemonMessage, Code, &str); 4] = [
            (
                message(Daemon::Hello(hello_with("0.2.0", Vec::new()))),
                Code::FailedPrecondition,
                "upgrade_required",
            ),
            (heartbeat(None), Code::InvalidArgument, "protocol_violation"),
            (
                message(Daemon::Hello(hello_with("0.1.0", large_entries(17)))),
                Code::InvalidArgument,
                "protocol_violation",
            ),
            (
                message(Daemon::Hello(hello_with(
                    "0.1.0",
                    vec![entry("A", json!(1))],
                ))),
                Code::InvalidArgument,
                "protocol_violation",
            ),
        ];
        for (first, code, reason) in cases {
            let mut stream = open(&channel(&node, &d).await).await.expect("connect");
            stream.send(first).await;
            is(stream.refused().await, code, reason);
            assert_eq!(node.db.count(nothing).await, 1, "{reason}");
        }
        assert!(node.gw.live.session_of(d.id).is_none() && open_streams(&node, 0));
        node.stop().await;
    }

    /// The cap of 64 KiB: a report within every entry limit, but over it, is refused and the stored
    /// set stays.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_message_over_the_cap_is_a_protocol_violation() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        let mut stream = session(&channel(&node, &d).await).await;
        stream.send(report(large_entries(10))).await;
        let stored = "SELECT count(*) FROM node_capability";
        count_is(&node, stored, 10).await;
        stream.send(report(large_entries(17))).await;
        is(
            stream.refused().await,
            Code::InvalidArgument,
            "protocol_violation",
        );
        assert_eq!(node.db.count(stored).await, 10);
        node.stop().await;
    }

    /// 8B-15: a report that breaks a rule, small enough for the cap, leaves the old set.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_report_that_breaks_a_rule_leaves_the_stored_set() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        let many = (0..65).map(|i| entry(&format!("k{i}"), json!(i))).collect();
        let cases = [
            many,
            vec![entry("k", json!("a\0"))],
            vec![entry("k", json!(1)), entry("k", json!(2))],
        ];
        let kept = "SELECT count(*) FROM node_capability WHERE key = 'host/os'";
        for broken in cases {
            let mut stream = session(&channel(&node, &d).await).await;
            stream.send(report(broken)).await;
            is(
                stream.refused().await,
                Code::InvalidArgument,
                "protocol_violation",
            );
            assert_eq!(node.db.count(kept).await, 1);
            assert_eq!(
                node.db.count("SELECT count(*) FROM node_capability").await,
                1
            );
        }
        node.stop().await;
    }

    /// Bytes that are no message get our status, not the text of `tonic`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_message_that_does_not_decode_is_a_protocol_violation() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        // One gRPC frame of three bytes: field 1, length 5, one byte of it.
        let frame: Vec<u8> = vec![0, 0, 0, 0, 3, 0x0a, 0x05, 0x00];
        let request = http::Request::builder()
            .method("POST")
            .uri("/workbench.node.v1.NodeGateway/Connect")
            .header("content-type", "application/grpc")
            .header("te", "trailers")
            .body(Body::new(String::from_utf8(frame).expect("ascii")))
            .unwrap();
        let answer = channel(&node, &d).await.oneshot(request).await.unwrap();
        let mut body = answer.into_body();
        let trailers = loop {
            let frame = std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx))
                .await
                .expect("trailers")
                .expect("a frame");
            if let Ok(trailers) = frame.into_trailers() {
                break trailers;
            }
        };
        let get = |name: &str| trailers.get(name).and_then(|v| v.to_str().ok());
        assert_eq!(
            (get("grpc-status"), get("grpc-message")),
            (Some("3"), Some("protocol_violation"))
        );
        node.stop().await;
    }

    /// 2.10 and 2.7: every handler runs the accept check, and a refusal ends the connection.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_refused_node_gets_its_reason_and_loses_the_connection() {
        let node = start_with(
            Limits::default(),
            // Room in the budget for every call below.
            &[("WB_HEARTBEAT_MS", "1000"), ("WB_LEASE_HEARTBEATS", "10")],
        )
        .await;
        let d = enrolled(&node).await;
        let restore = format!(
            "UPDATE execution_node SET status = 'online', cert_serial = '{}',
               cert_expires_at = now() + interval '1 day'",
            d.serial
        );
        let cases: [(&str, Code, &str); 3] = [
            (
                "UPDATE execution_node SET status = 'disabled'",
                Code::PermissionDenied,
                "node_disabled",
            ),
            (
                "UPDATE execution_node SET cert_expires_at = now() - interval '1 second'",
                Code::Unauthenticated,
                "certificate_expired",
            ),
            (
                "UPDATE execution_node SET cert_serial = '0102'",
                Code::Unauthenticated,
                "certificate_superseded",
            ),
        ];
        for (change, code, reason) in cases {
            // `Connect`, on an open session: the next heartbeat ends it.
            let channel = channel(&node, &d).await;
            let mut stream = session(&channel).await;
            node.db.run(change).await;
            stream.send(heartbeat(Some(capacity_of(9, 9)))).await;
            is(stream.refused().await, code, reason);
            // The other handlers, each on a connection of its own: this one closes within a second.
            is(
                fetch(&node.channel(Some((&d.cert, &d.key))).await).await,
                code,
                reason,
            );
            let upload = NodeGatewayClient::new(node.channel(Some((&d.cert, &d.key))).await)
                .upload_artifact(tonic::codegen::tokio_stream::empty::<pb::ArtifactChunk>())
                .await
                .expect_err("refused");
            is(status_of(upload), code, reason);
            // Restored, the same channel gets a session again: the old connection is gone, else its
            // `Connect` flag would still be taken.
            node.db.run(&restore).await;
            tokio::time::sleep(Duration::from_millis(1500)).await;
            drop(session(&channel).await);

            // A new connection to a refused node: the status of the call itself.
            node.db.run(change).await;
            let fresh = node.channel(Some((&d.cert, &d.key))).await;
            let refused_call = open(&fresh).await.err().expect("refused");
            is(status_of(refused_call), code, reason);
            node.db.run(&restore).await;
        }
        assert_eq!(
            node.db
                .count("SELECT count(*) FROM execution_node WHERE capacity_total = 9")
                .await,
            0,
            "a refused heartbeat stores nothing"
        );
        // Audited once per node and window, with the organization and the serial; the other two
        // reasons are only logged.
        let recorded = format!(
            "{} AND organization_id = '{}' AND details->>'certSerial' = '{}'
               AND details->>'reason' = 'certificate_superseded'",
            audits("node.cert_refused"),
            d.org,
            d.serial
        );
        assert_eq!(node.db.count(&recorded).await, 1);
        assert_eq!(node.db.count(&audits("node.cert_refused")).await, 1);
        assert_eq!(node.db.count(&audits("secret.denied")).await, 0);
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_secret_refusal_is_recorded_for_the_organization_of_the_node() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        is(
            fetch(&channel(&node, &d).await).await,
            Code::PermissionDenied,
            "not_dispatched",
        );
        let recorded = format!(
            "{} AND organization_id = '{}'",
            audits("secret.denied"),
            d.org
        );
        assert_eq!(node.db.count(&recorded).await, 1);
        node.stop().await;
    }

    /// 2.13: over the budget or without a place, a call is refused before any database access.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_call_over_the_budget_or_without_a_place_takes_no_database_connection() {
        let node = start_with(Limits::default(), &SLOW).await;
        let (d, other) = (enrolled(&node).await, enrolled(&node).await);
        let channel = channel(&node, &d).await;
        for _ in 0..22 {
            is(
                fetch(&channel).await,
                Code::PermissionDenied,
                "not_dispatched",
            );
        }
        // Every connection of the pool is busy: a call that needed one would not answer.
        let mut held = Vec::new();
        for _ in 0..8 {
            held.push(node.db.app.client().await.expect("pool"));
        }
        is(fetch(&channel).await, Code::Unavailable, "unavailable");
        let call = open(&channel).await.err().expect("over the budget");
        is(status_of(call), Code::Unavailable, "unavailable");
        // The refused call has taken the one `Connect` of the connection.
        let again = open(&channel).await.err().expect("taken");
        is(
            status_of(again),
            Code::InvalidArgument,
            "protocol_violation",
        );
        // Per node: the other one has its budget, but no place is free for it.
        let places = node.gw.live.places.acquire_many(4).await.expect("places");
        let second = node.channel(Some((&other.cert, &other.key))).await;
        is(fetch(&second).await, Code::Unavailable, "unavailable");
        let call = open(&node.channel(Some((&other.cert, &other.key))).await).await;
        is(
            status_of(call.err().expect("no place")),
            Code::Unavailable,
            "unavailable",
        );
        drop((places, held));
        is(
            fetch(&second).await,
            Code::PermissionDenied,
            "not_dispatched",
        );
        assert_eq!(node.gw.live.places.available_permits(), 4);
        node.stop().await;
    }

    /// After `enroll --force`, the holder of the old certificate has its own budget: it cannot
    /// keep the node out.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_replaced_certificate_cannot_use_up_the_budget_of_the_current_one() {
        let node = start_with(Limits::default(), &SLOW).await;
        let (org, caller) = node.db.org_and_user("viewer", false).await;
        let secret = node.token(&caller, org, NodeKind::Personal, None).await;
        let (old_key, old) = enroll(&node, &secret).await.expect("enrolled");
        let id: Uuid = old.node_id.parse().expect("node id");
        let secret = node.token(&caller, org, NodeKind::Personal, Some(id)).await;
        let (key, new) = enroll(&node, &secret).await.expect("re-enrolled");
        let old = (old.client_certificate_pem, old_key.serialize_pem());
        for i in 0..23 {
            let got = fetch(&node.channel(Some((&old.0, &old.1))).await).await;
            if i < 22 {
                is(got, Code::Unauthenticated, "certificate_superseded");
            } else {
                is(got, Code::Unavailable, "unavailable");
            }
        }
        let channel = node
            .channel(Some((&new.client_certificate_pem, &key.serialize_pem())))
            .await;
        let stream = session(&channel).await;
        stream.send(heartbeat(Some(capacity_of(7, 0)))).await;
        let stored = "SELECT count(*) FROM execution_node WHERE capacity_total = 7";
        count_is(&node, stored, 1).await;
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_message_over_the_budget_ends_the_session() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        let mut stream = session(&channel(&node, &d).await).await;
        // `Connect` and `Hello` took two of 22.
        for i in 1..=21 {
            stream.send(heartbeat(Some(capacity_of(i, 0)))).await;
        }
        is(stream.refused().await, Code::Unavailable, "unavailable");
        let last = "SELECT capacity_total::bigint FROM execution_node";
        assert_eq!(node.db.count(last).await, 20);
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_new_session_replaces_the_old_one_and_each_end_gives_back() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        let mut old = session(&channel(&node, &d).await).await;
        let first = node.gw.live.session_of(d.id).expect("first");
        // The second daemon runs on a runtime of its own, so that it can vanish.
        let (runtime, new) = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let runtime = tokio::runtime::Runtime::new().expect("runtime");
                    let new = runtime.block_on(async { session(&channel(&node, &d).await).await });
                    (runtime, new)
                })
                .join()
                .expect("the second daemon")
        });
        is(old.refused().await, Code::Aborted, "session_replaced");
        let second = node.gw.live.session_of(d.id).expect("second");
        assert_ne!(first, second);
        // The old one has left without the entry of the new one.
        until("one stream", || async { open_streams(&node, 1) }).await;
        assert_eq!(node.gw.live.session_of(d.id), Some(second));
        // The client vanishes with its stream open: no half close, no goodbye.
        runtime.shutdown_background();
        until("given back after the client is gone", || async {
            node.gw.live.session_of(d.id).is_none() && open_streams(&node, 0)
        })
        .await;
        drop(new);
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_stop_of_the_server_ends_every_session() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        let channel = channel(&node, &d).await;
        let mut stream = session(&channel).await;
        let started = Instant::now();
        let (end, ()) = tokio::join!(stream.refused(), node.stop());
        is(end, Code::Unavailable, "unavailable");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    /// 2.7, 2.12: the clock starts when the stream opens, and silence also closes the connection.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_lease_of_silence_ends_the_session_and_the_connection() {
        let node = start_with(Limits::default(), &FAST).await;
        let d = enrolled(&node).await;
        let channel = channel(&node, &d).await;
        let started = Instant::now();
        let mut stream = open(&channel).await.expect("connect");
        is(stream.refused().await, Code::Unavailable, "unavailable");
        assert!(started.elapsed() >= Duration::from_millis(1900));
        tokio::time::sleep(Duration::from_millis(1500)).await;
        // Same channel, new connection: else `Connect` would be taken.
        drop(session(&channel).await);
        node.stop().await;
    }

    // ---- the sweeper and the events ----

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_silent_node_is_unreachable_after_the_grace_and_back_on_a_hello() {
        // A lease of 5 s, so that a slow runner is not taken for a gap; grace 6 s.
        let vars = [FAST[0], ("WB_LEASE_HEARTBEATS", "5"), FAST[2]];
        let node = start_with(Limits::default(), &vars).await;
        let started = Instant::now();
        let d = enrolled(&node).await;
        let gone = events("NODE_UNAVAILABLE");
        count_is(&node, &gone, 1).await;
        assert!(
            started.elapsed() >= Duration::from_millis(5500),
            "not within the start-up grace of 6 s"
        );
        let reason = format!("{gone} AND payload->>'reason' = 'missed_heartbeats'");
        assert_eq!(node.db.count(&reason).await, 1);
        until("the gauge", || async {
            node.metrics
                .render()
                .contains("\nwb_nodes{status=\"unreachable\"} 1\n")
        })
        .await;

        let stream = session(&channel(&node, &d).await).await;
        assert_eq!(node.db.count(&events("NODE_AVAILABLE")).await, 1);
        // A session that outlives a sweep comes back with its next heartbeat.
        node.db
            .run("UPDATE execution_node SET status = 'unreachable'")
            .await;
        stream.send(heartbeat(None)).await;
        count_is(&node, &events("NODE_AVAILABLE"), 2).await;
        stream.send(heartbeat(None)).await;
        drop(stream);
        // Silent again after the grace: one more event, and never one per tick.
        count_is(&node, &gone, 2).await;
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert_eq!(node.db.count(&gone).await, 2);
        assert_eq!(node.db.count(&events("NODE_AVAILABLE")).await, 2);
        // The stream of the node has no gap.
        let ordered = "SELECT count(*) FROM event_stream s
            WHERE s.last_seq = (SELECT count(*) FROM platform_event e WHERE e.stream_id = s.stream_id)";
        assert_eq!(node.db.count(ordered).await, 1);
        node.stop().await;
    }

    /// A grace that is long over, with the last good tick `ago` seconds back.
    async fn over(node: &Node, ago: i64) -> Option<Grace> {
        let db = node.db.app.client().await.expect("pool");
        let now = wb_store::nodes::get_database_time(&db).await.expect("time");
        Some(Grace {
            from: time::OffsetDateTime::UNIX_EPOCH,
            until: time::OffsetDateTime::UNIX_EPOCH,
            last: now - time::Duration::seconds(ago),
        })
    }

    /// A sleep of the machine or a hung database must not mark every node: the grace starts again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_late_or_a_failed_tick_starts_the_grace_again() {
        // Lease 180 s: the tick of the listener itself runs once, at the start.
        let node = start_with(Limits::default(), &SLOW).await;
        enrolled(&node).await;
        node.db
            .run("UPDATE execution_node SET enrolled_at = now() - interval '1 hour'")
            .await;
        let marked = events("NODE_UNAVAILABLE");

        let mut late = over(&node, 181).await;
        sweeper::tick(&node.gw, &mut late).await;
        assert_eq!(node.db.count(&marked).await, 0, "late");
        assert!(late.is_some_and(|g| g.from > time::OffsetDateTime::UNIX_EPOCH));

        let mut failed = over(&node, 0).await;
        node.db
            .run("REVOKE SELECT ON execution_node FROM wb_app")
            .await;
        sweeper::tick(&node.gw, &mut failed).await;
        assert!(failed.is_none());
        node.db
            .run("GRANT SELECT ON execution_node TO wb_app")
            .await;
        sweeper::tick(&node.gw, &mut failed).await;
        assert_eq!(node.db.count(&marked).await, 0, "after a failed tick");

        // The control: a tick in time keeps the grace, and it is over.
        let mut in_time = over(&node, 170).await;
        sweeper::tick(&node.gw, &mut in_time).await;
        assert_eq!(node.db.count(&marked).await, 1);
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_sweeper_ends_on_the_stop_signal() {
        let node = start_with(Limits::default(), &SLOW).await;
        node.gw.live.stop();
        tokio::time::timeout(Duration::from_secs(5), sweeper::run(node.gw.clone()))
            .await
            .expect("ended");
        node.stop().await;
    }

    /// Runs `call` until its audit write waits for a lock held here, then resets its stream, waits
    /// until the server has dropped the handler, and only then lets the write go on. The task of the
    /// work keeps its place until it ends.
    async fn reset_during_the_audit_write(
        node: &Node,
        places: &Semaphore,
        call: impl Future<Output = ()> + Send + 'static,
    ) {
        let lock = node.db.sql().await;
        lock.batch_execute("BEGIN; LOCK TABLE audit_record IN ACCESS EXCLUSIVE MODE")
            .await
            .expect("lock the audit table");
        let call = tokio::spawn(call);
        let waiting = "SELECT count(*) FROM pg_locks
            WHERE relation = 'audit_record'::regclass AND NOT granted";
        count_is(node, waiting, 1).await;
        // The handler holds the gateway while it lives.
        let during = Arc::strong_count(&node.gw);
        call.abort();
        until("the handler is dropped", || async {
            Arc::strong_count(&node.gw) < during
        })
        .await;
        assert_eq!(places.available_permits(), 3, "the task goes on");
        lock.batch_execute("ROLLBACK").await.expect("unlock");
        until("the place is back", || async {
            places.available_permits() == 4
        })
        .await;
    }

    /// A client that cancels while the record is written does not lose it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_cancelled_call_still_writes_its_refusal_record() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        for (change, action) in [
            (None, "secret.denied"),
            (
                Some("UPDATE execution_node SET cert_serial = '0102'"),
                "node.cert_refused",
            ),
        ] {
            if let Some(change) = change {
                node.db.run(change).await;
            }
            let channel = channel(&node, &d).await;
            // The connection outlives the call, so that only its stream is reset.
            let held = channel.clone();
            reset_during_the_audit_write(&node, &node.gw.live.places, async move {
                match change {
                    None => drop(fetch(&channel).await),
                    Some(_) => drop(open(&channel).await),
                }
            })
            .await;
            assert_eq!(node.db.count(&audits(action)).await, 1, "{action}");
            drop(held);
        }
        node.stop().await;
    }

    async fn enroll_call(channel: Channel, secret: String) -> Result<(), Status> {
        let (_, call) = request(&secret, "host-1");
        NodeGatewayClient::new(channel).enroll(call).await.map(drop)
    }

    /// `Enroll` needs no certificate: a cancelled call keeps no slot without its record, counts
    /// against the limit, and ends as a whole.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_cancelled_enroll_still_ends_as_a_whole_and_counts() {
        let node = start_with(Limits::default(), &SLOW).await;
        let (org, caller) = node.db.org_and_user("viewer", false).await;
        let secret = node.token(&caller, org, NodeKind::Personal, None).await;
        let places = &node.gw.live.enroll_places;
        let channel = node.channel(None).await;
        let cancel = async |secret: &str| {
            let call = enroll_call(channel.clone(), secret.to_owned());
            reset_during_the_audit_write(&node, places, async move { drop(call.await) }).await;
        };
        cancel("unknown").await;
        assert_eq!(node.db.count(&audits("node.enroll_refused")).await, 1);
        // Cancelled after the token was used: node, event, record and token together.
        cancel(&secret).await;
        for whole in [
            "SELECT count(*) FROM execution_node".to_owned(),
            events("NODE_REGISTERED"),
            audits("node.enrolled"),
            "SELECT count(*) FROM enrollment_token WHERE used_by_node_id IS NOT NULL".to_owned(),
        ] {
            assert_eq!(node.db.count(&whole).await, 1, "{whole}");
        }
        // Both cancelled calls count: eight more are within ten per minute.
        for _ in 0..8 {
            let answer = enroll_call(channel.clone(), "unknown".into()).await;
            is(
                status_of(answer.expect_err("unknown token")),
                Code::PermissionDenied,
                "token_refused",
            );
        }
        cancel("unknown").await;
        assert_eq!(node.db.count(&audits("node.enroll_throttled")).await, 1);
        node.stop().await;
    }

    /// With every place taken, a cancelled call leaves no task behind and the token unused.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_cancelled_enroll_that_waits_for_a_place_leaves_nothing() {
        let node = start_with(Limits::default(), &SLOW).await;
        let (org, caller) = node.db.org_and_user("viewer", false).await;
        let secret = node.token(&caller, org, NodeKind::Personal, None).await;
        let places = node
            .gw
            .live
            .enroll_places
            .acquire_many(4)
            .await
            .expect("places");
        let channel = node.channel(None).await;
        let before = Arc::strong_count(&node.gw);
        let call = tokio::spawn(enroll_call(channel.clone(), secret));
        until("the handler waits", || async {
            Arc::strong_count(&node.gw) > before
        })
        .await;
        call.abort();
        until("the handler is dropped", || async {
            Arc::strong_count(&node.gw) == before
        })
        .await;
        drop(places);
        until("the places are free", || async {
            node.gw.live.enroll_places.available_permits() == 4
        })
        .await;
        let unused = "SELECT count(*) FROM enrollment_token WHERE used_at IS NULL";
        assert_eq!(node.db.count(unused).await, 1);
        node.stop().await;
    }

    /// With every place taken, a throttled call gets its answer and takes no slot of the window.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_throttled_enroll_without_a_place_leaves_its_record_to_a_later_call() {
        let node = start_with(Limits::default(), &SLOW).await;
        let places = &node.gw.live.enroll_places;
        let channel = node.channel(None).await;
        let call = async || {
            let answer = enroll_call(channel.clone(), "unknown".into()).await;
            status_of(answer.expect_err("unknown token"))
        };
        for _ in 0..10 {
            is(call().await, Code::PermissionDenied, "token_refused");
        }
        // The task of the tenth call gives its place back after the answer is made.
        let taken = places.acquire_many(4).await.expect("places");
        is(call().await, Code::ResourceExhausted, "rate_limited");
        let records = audits("node.enroll_throttled");
        assert_eq!(node.db.count(&records).await, 0);
        drop(taken);
        is(call().await, Code::ResourceExhausted, "rate_limited");
        assert_eq!(node.db.count(&records).await, 1);
        node.stop().await;
    }

    /// Makes `calls` at once while `lock` is held, which stands for a database that does not
    /// answer. Each must be answered; then `places` are all free, and the lock is let go.
    async fn past_the_limit<F: Future<Output = (Code, String)> + Send + 'static>(
        node: &Node,
        places: &Semaphore,
        lock: &str,
        calls: usize,
        call: impl Fn() -> F,
    ) -> Vec<(Code, String)> {
        let held = node.db.sql().await;
        held.batch_execute(&format!("BEGIN; {lock}"))
            .await
            .expect("lock");
        let mut running = tokio::task::JoinSet::new();
        for _ in 0..calls {
            running.spawn(call());
        }
        until("every call holds a place", || async {
            places.available_permits() == 4 - calls
        })
        .await;
        let answers = tokio::time::timeout(Duration::from_secs(15), running.join_all())
            .await
            .expect("answered at the limit");
        assert_eq!(places.available_permits(), 4);
        held.batch_execute("ROLLBACK").await.expect("unlock");
        answers
    }

    const LOCK_AUDIT: &str = "LOCK TABLE audit_record IN ACCESS EXCLUSIVE MODE";

    /// Past the limit `admit` answers `unavailable`, frees its place and gives back the slot of
    /// a record it did not write.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_accept_past_its_limit_frees_its_place_and_its_window_slot() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        node.gw.live.task_limit_ms.store(2000, Ordering::Relaxed);
        let places = &node.gw.live.places;
        let channel = channel(&node, &d).await;
        let call = || {
            let channel = channel.clone();
            async move { fetch(&channel).await }
        };
        let lock = "LOCK TABLE execution_node IN ACCESS EXCLUSIVE MODE";
        for answer in past_the_limit(&node, places, lock, 4, call).await {
            is(answer, Code::Unavailable, "unavailable");
        }
        let answers = past_the_limit(&node, places, LOCK_AUDIT, 1, call).await;
        is(answers[0].clone(), Code::Unavailable, "unavailable");
        assert_ne!(call().await.0, Code::Unavailable, "the next call works");
        assert_eq!(node.db.count(&audits("secret.denied")).await, 1);
        node.stop().await;
    }

    /// The same for `Enroll`: the transaction rolls back, so the token is still unused.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_enroll_past_its_limit_rolls_back_and_frees_its_place() {
        let node = start_with(Limits::default(), &SLOW).await;
        let (org, caller) = node.db.org_and_user("viewer", false).await;
        let secret = node.token(&caller, org, NodeKind::Personal, None).await;
        node.gw.live.task_limit_ms.store(2000, Ordering::Relaxed);
        let places = &node.gw.live.enroll_places;
        let channel = node.channel(None).await;
        let call = |secret: &str| {
            let (channel, secret) = (channel.clone(), secret.to_owned());
            async move {
                match enroll_call(channel, secret).await {
                    Ok(()) => (Code::Ok, String::new()),
                    Err(e) => status_of(e),
                }
            }
        };
        let lock = "SELECT 1 FROM enrollment_token FOR UPDATE";
        for answer in past_the_limit(&node, places, lock, 4, || call(&secret)).await {
            is(answer, Code::Unavailable, "unavailable");
        }
        assert_eq!(call(&secret).await.0, Code::Ok, "the token is unused");
        let nodes = "SELECT count(*) FROM execution_node";
        assert_eq!(node.db.count(nodes).await, 1);

        // A refusal: the slot of its record is given back.
        let answers = past_the_limit(&node, places, LOCK_AUDIT, 1, || call("unknown")).await;
        is(answers[0].clone(), Code::Unavailable, "unavailable");
        is(
            call("unknown").await,
            Code::PermissionDenied,
            "token_refused",
        );
        assert_eq!(node.db.count(&audits("node.enroll_refused")).await, 1);

        // Throttled: seven calls so far, ten a minute. The answer does not wait for the record.
        for _ in 0..3 {
            is(
                call("unknown").await,
                Code::PermissionDenied,
                "token_refused",
            );
        }
        let answers = past_the_limit(&node, places, LOCK_AUDIT, 1, || call("unknown")).await;
        is(answers[0].clone(), Code::ResourceExhausted, "rate_limited");
        node.stop().await;
    }

    /// 2.13: inside the second before the connection closes, a call is checked and refused.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_call_inside_the_closing_second_is_refused() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        let channel = channel(&node, &d).await;
        let mut stream = session(&channel).await;
        node.db
            .run("UPDATE execution_node SET status = 'disabled'")
            .await;
        stream.send(heartbeat(None)).await;
        is(
            stream.refused().await,
            Code::PermissionDenied,
            "node_disabled",
        );
        // The one call of this test, so that it has the whole second. Only the closing connection
        // answers this: a new one would answer `node_disabled`.
        let second = open(&channel).await;
        is(
            status_of(second.err().expect("a second Connect")),
            Code::InvalidArgument,
            "protocol_violation",
        );
        node.stop().await;
    }

    /// Two sweeps at once, as a heartbeat and a sweep can meet: one event per node.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_sweeps_at_once_write_one_event_per_node() {
        let node = start_with(Limits::default(), &SLOW).await;
        for _ in 0..3 {
            enrolled(&node).await;
        }
        node.db
            .run("UPDATE execution_node SET enrolled_at = now() - interval '1 hour'")
            .await;
        let past = over(&node, 0).await;
        let (mut one, mut two) = (past, past);
        let (a, b) = tokio::join!(
            sweeper::sweep(&node.gw, &mut one),
            sweeper::sweep(&node.gw, &mut two)
        );
        a.expect("first sweep");
        b.expect("second sweep");
        assert_eq!(node.db.count(&events("NODE_UNAVAILABLE")).await, 3);
        node.stop().await;
    }

    /// A row that cannot get its event (no stream) stays `online` and does not stop the sweep.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn one_node_that_cannot_be_written_does_not_stop_the_sweep() {
        let node = start_with(Limits::default(), &SLOW).await;
        let (broken, _) = (enrolled(&node).await, enrolled(&node).await);
        node.db
            .run("UPDATE execution_node SET enrolled_at = now() - interval '1 hour'")
            .await;
        node.db
            .run(&format!(
                "UPDATE event_stream SET last_seq = 0 WHERE stream_id = '{}'",
                broken.id
            ))
            .await;
        let mut past = over(&node, 0).await;
        sweeper::sweep(&node.gw, &mut past).await.expect("the tick");
        // `last_seq = 0` makes the next number 1 again, which the registration already has.
        assert_eq!(node.db.count(&events("NODE_UNAVAILABLE")).await, 1);
        let online = "SELECT count(*) FROM execution_node WHERE status = 'online'";
        assert_eq!(node.db.count(online).await, 1);
        node.stop().await;
    }

    /// The design review, condition 9: a re-enrollment that brings a node back is an event.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn only_a_re_enrollment_of_an_unreachable_personal_node_writes_node_available() {
        let node = start_with(Limits::default(), &SLOW).await;
        let cases = [
            (NodeKind::Personal, "unreachable", 1),
            (NodeKind::Personal, "online", 0),
            (NodeKind::Personal, "disabled", 0),
            (NodeKind::Shared, "unreachable", 0),
        ];
        let mut total = 0;
        for (kind, status, events_written) in cases {
            let (org, caller) = node.db.org_and_user("viewer", true).await;
            let secret = node.token(&caller, org, kind, None).await;
            let (_, answer) = enroll(&node, &secret).await.expect("enrolled");
            let id: Uuid = answer.node_id.parse().unwrap();
            node.db
                .run(&format!(
                    "UPDATE execution_node SET status = '{status}' WHERE id = '{id}'"
                ))
                .await;
            let secret = node.token(&caller, org, kind, Some(id)).await;
            enroll(&node, &secret).await.expect("re-enrolled");
            total += events_written;
            assert_eq!(
                node.db.count(&events("NODE_AVAILABLE")).await,
                total,
                "{kind:?} {status}"
            );
        }
        node.stop().await;
    }
}
