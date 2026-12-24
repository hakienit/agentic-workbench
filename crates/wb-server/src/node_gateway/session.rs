//! The `Connect` sessions (docs/specs/WB-008-tasks.md 2.10, 2.12, 2.13, 2.17): the budgets, the
//! places of the accept check, the order on the stream, one transaction per message, each with the
//! accept check first, and the duplicate or reused certificate that disables a node (ADR-0027).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc, watch};
use tonic::codegen::tokio_stream::wrappers::ReceiverStream;
use tonic::{Code, Status, Streaming};
use uuid::Uuid;
use wb_domain::entity::{ActorType, AuditOutcome};
use wb_domain::event::{
    EventPayload, NodeAvailablePayload, NodeUnavailablePayload, NodeUnavailableReason,
};
use wb_proto::pb;
use wb_proto::pb::control_message::Body as Control;
use wb_proto::pb::daemon_message::Body as Daemon;
use wb_store::StoreError;
use wb_store::audit::NewAudit;
use wb_store::db::Tx;

use crate::node_gateway::ingest;
use crate::node_gateway::pki::{CERTIFICATE_EXPIRED, NodeIdentity};
use crate::node_gateway::{Gateway, NodeConnInfo, address_key, append_node_event};

/// Calls of `FetchSecret`, `UploadArtifact`, `RenewCertificate` and the first check of `Connect`
/// that may be in the database at once. The pool has 16 connections, so these can never use it up.
const PLACES: usize = 4;
/// The same for `Enroll`, apart from them: its callers have no certificate.
const ENROLL_PLACES: usize = 4;
/// Batches that are ingested at once (2.18); apart from the others, and waited for in turn.
const INGEST_PLACES: usize = 4;
/// Batches of one node that store no new event, in one minute, over all its sessions.
const IDLE_BATCHES: u32 = 1200;
/// Old daemon streams that one `Hello` may name.
const MAX_SPOOL_STREAMS: usize = 1000;
/// Messages that may wait for the client; with fewer than 2 free before a read, the session ends.
const ANSWERS: usize = 8;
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

// ---- the budgets ----

/// A fixed window of one minute from its first count.
// ponytail: a fixed window allows twice the budget across its border; a sliding one costs a queue
// per key.
#[derive(Debug, Clone, Copy)]
struct Window {
    start: Instant,
    count: u32,
}

impl Window {
    fn new(now: Instant) -> Window {
        Window {
            start: now,
            count: 0,
        }
    }

    fn open(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) < BUDGET_WINDOW
    }

    /// Counts one; `false` when the window is full. A window that is over starts again.
    fn take(&mut self, limit: u32, now: Instant) -> bool {
        if !self.open(now) {
            *self = Window::new(now);
        }
        let within = self.count < limit;
        self.count += u32::from(within);
        within
    }
}

type NodeLocks = HashMap<Uuid, Arc<tokio::sync::Mutex<NodeState>>>;

/// Per node, certificate serial and client address.
type Windows = HashMap<(Uuid, String, Uuid), Window>;

/// The calls and `Hello` per node, certificate serial and client address. By serial, so that the
/// holder of a replaced certificate cannot use up the budget of the current one; by address, so
/// that a copy elsewhere cannot keep the daemon out. The messages after an accepted `Hello` count
/// in a window of their session instead.
/// Bounded by the handshakes of about a minute: only unexpired certificates of our CA pass.
pub struct Budget {
    limit: u32,
    /// The windows, and when those that are over were last removed.
    windows: Mutex<(Windows, Option<Instant>)>,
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

    /// Counts one call at `now`; `false` when its window is full.
    pub fn take(&self, node: Uuid, serial: &str, address: Uuid, now: Instant) -> bool {
        let mut guard = self.windows.lock().unwrap_or_else(PoisonError::into_inner);
        let (windows, swept) = &mut *guard;
        let key = (node, serial.to_owned(), address);
        // Removed when a new one is added, but the whole map is read at most once a second.
        if !windows.contains_key(&key)
            && swept.is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_secs(1))
        {
            windows.retain(|_, window| window.open(now));
            *swept = Some(now);
        }
        windows
            .entry(key)
            .or_insert_with(|| Window::new(now))
            .take(self.limit, now)
    }
}

// ---- the sessions of this process ----

/// What a session is told about itself. A state, not an event, so that nothing can be lost.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Told {
    /// When a session of another daemon process came; never changed after that.
    marked: Option<Instant>,
    /// A session of the same daemon process came: this one is over.
    ended: bool,
    /// The calls of `recheck`.
    rechecks: u64,
}

/// What the node lock guards.
#[derive(Default)]
pub(super) struct NodeState {
    /// When the connection that first used the current certificate was accepted; `None`: this
    /// process has not seen that use.
    pub(super) first_used_on: Option<Instant>,
    /// When a `Hello` was last refused as one of an older connection.
    refused_older_at: Option<Instant>,
}

/// A `Hello` of an older connection is refused at most once per node in this time (2.17).
fn older_window(backoff_max_ms: u64) -> Duration {
    Duration::from_millis(backoff_max_ms.saturating_mul(2)).max(Duration::from_secs(60))
}

struct Entry {
    session_id: Uuid,
    boot_id: Uuid,
    /// When the connection of the session was accepted.
    accepted: Instant,
    tell: watch::Sender<Told>,
}

/// What the gateway keeps in memory about connected nodes.
pub struct Live {
    pub budget: Budget,
    pub places: Arc<Semaphore>,
    /// Held by each task of `Enroll` (`enroll.rs`).
    pub enroll_places: Arc<Semaphore>,
    pub ingest_places: Arc<Semaphore>,
    /// `IDLE_BATCHES` per node.
    // ponytail: never removed, one small entry per node that this process has seen.
    idle: Mutex<HashMap<Uuid, Window>>,
    /// `TASK_LIMIT_MS`; only the tests change it.
    pub task_limit_ms: AtomicU64,
    /// All open sessions, per node.
    sessions: Mutex<HashMap<Uuid, Vec<Entry>>>,
    /// The node locks (2.17). Taken before a database connection; nobody waits for one while
    /// holding a connection, a row lock or a place.
    // ponytail: never removed, one small entry per node that this process has seen.
    locks: Mutex<NodeLocks>,
    stopping: watch::Sender<bool>,
}

impl Live {
    pub fn new(heartbeat_ms: u64) -> Live {
        Live {
            budget: Budget::new(heartbeat_ms),
            places: Arc::new(Semaphore::new(PLACES)),
            enroll_places: Arc::new(Semaphore::new(ENROLL_PLACES)),
            ingest_places: Arc::new(Semaphore::new(INGEST_PLACES)),
            idle: Mutex::default(),
            task_limit_ms: AtomicU64::new(TASK_LIMIT_MS),
            sessions: Mutex::default(),
            locks: Mutex::default(),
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

    pub(super) fn node_lock(&self, node: Uuid) -> Arc<tokio::sync::Mutex<NodeState>> {
        self.locks().entry(node).or_default().clone()
    }

    fn locks(&self) -> MutexGuard<'_, NodeLocks> {
        self.locks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn sessions(&self) -> MutexGuard<'_, HashMap<Uuid, Vec<Entry>>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A node is unsettled while it holds a marked session.
    pub(super) fn unsettled(&self, node: Uuid) -> bool {
        let sessions = self.sessions();
        let mut of_node = sessions.get(&node).into_iter().flatten();
        of_node.any(|e| e.tell.borrow().marked.is_some())
    }

    /// Counts a batch of the node that stored nothing new; `false` above the limit.
    fn idle_batch(&self, node: Uuid) -> bool {
        let now = Instant::now();
        let mut idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        let window = idle.entry(node).or_insert_with(|| Window::new(now));
        window.take(IDLE_BATCHES, now)
    }

    /// The node has an open session, marked or not.
    fn has_session(&self, node: Uuid) -> bool {
        self.sessions().get(&node).is_some_and(|of| !of.is_empty())
    }

    /// The session is open: in the map.
    pub(super) fn holds(&self, node: Uuid, session_id: Uuid) -> bool {
        let sessions = self.sessions();
        let mut of_node = sessions.get(&node).into_iter().flatten();
        of_node.any(|e| e.session_id == session_id)
    }

    /// An open, unmarked session of another daemon process has a connection accepted later than
    /// `accepted`.
    fn newer_process(&self, node: Uuid, boot_id: Uuid, accepted: Instant) -> bool {
        let sessions = self.sessions();
        let mut of_node = sessions.get(&node).into_iter().flatten();
        of_node.any(|e| {
            e.boot_id != boot_id && e.accepted > accepted && e.tell.borrow().marked.is_none()
        })
    }

    /// The newest session of the node that is not marked.
    #[cfg(test)]
    pub fn session_of(&self, node: Uuid) -> Option<Uuid> {
        let sessions = self.sessions();
        let mut of_node = sessions.get(&node)?.iter().rev();
        of_node
            .find(|e| e.tell.borrow().marked.is_none())
            .map(|e| e.session_id)
    }
}

/// The map entry and the gauge of one session, given back on every path, also a panic.
struct Registered {
    gw: Arc<Gateway>,
    node_id: Uuid,
    session_id: Uuid,
}

impl Registered {
    /// Puts an accepted `Hello` into the map: ends every session of the same daemon process and
    /// marks every other one (2.17 point 1). The caller holds the node lock.
    fn new(
        gw: &Arc<Gateway>,
        node_id: Uuid,
        boot_id: Uuid,
        accepted: Instant,
    ) -> (Registered, watch::Receiver<Told>) {
        let session_id = Uuid::now_v7();
        let (tell, told) = watch::channel(Told::default());
        let mut replaced = None;
        {
            let mut sessions = gw.live.sessions();
            let of_node = sessions.entry(node_id).or_default();
            of_node.retain(|e| {
                let same = e.boot_id == boot_id;
                if same {
                    e.tell.send_modify(|t| t.ended = true);
                }
                !same
            });
            let now = Instant::now();
            for e in of_node.iter() {
                e.tell.send_if_modified(|t| {
                    let first = t.marked.is_none();
                    if first {
                        t.marked = Some(now);
                        replaced = Some(e.session_id);
                    }
                    first
                });
            }
            of_node.push(Entry {
                session_id,
                boot_id,
                accepted,
                tell,
            });
        }
        // Once per node and window: a second process of one node is not normal.
        if let Some(old_session_id) = replaced
            && gw
                .refusals
                .reserve(node_id, "node_session_replaced", Instant::now())
        {
            tracing::warn!(
                kind = "node_session_replaced",
                node_id = %node_id,
                old_session_id = %old_session_id,
                session_id = %session_id,
                "a session of another daemon process replaced this one"
            );
        }
        gw.metrics.stream_opened();
        let registered = Registered {
            gw: gw.clone(),
            node_id,
            session_id,
        };
        (registered, told)
    }
}

impl Drop for Registered {
    fn drop(&mut self) {
        let mut sessions = self.gw.live.sessions();
        if let Some(of_node) = sessions.get_mut(&self.node_id) {
            of_node.retain(|e| e.session_id != self.session_id);
            if of_node.is_empty() {
                sessions.remove(&self.node_id);
            }
        }
        self.gw.metrics.stream_closed();
    }
}

// ---- the automatic disable ----

/// The exception of rule (d) of 2.17: a `Hello` or a renewal that was held back on the network
/// path and released late. Both must hold: it is from the daemon process that the row names (its
/// boot id, or that of the accepted `Hello` of the connection), and its connection was accepted
/// before the one that first used the current certificate. Any doubt: `false`.
pub(super) fn held_back(
    boot_id: Option<Uuid>,
    last_boot_id: Option<Uuid>,
    accepted: Instant,
    first_used_on: Option<Instant>,
) -> bool {
    boot_id.is_some()
        && boot_id == last_boot_id
        && first_used_on.is_some_and(|first| accepted < first)
}

/// Which automatic disable the verdict on the calling serial calls for: the one place of rule (d)
/// of 2.17. `late`: a late message of a marked session; else `Hello` or `RenewCertificate`, for
/// which `held_back` is the exception.
pub(super) fn disables(
    verdict: wb_store::nodes::AcceptVerdict,
    late: bool,
    held_back: bool,
) -> Option<&'static str> {
    match verdict {
        wb_store::nodes::AcceptVerdict::SupersededAfterUse if held_back && !late => None,
        wb_store::nodes::AcceptVerdict::Accepted
        | wb_store::nodes::AcceptVerdict::SupersededAfterUse
            if late =>
        {
            Some("node.duplicate_session")
        }
        wb_store::nodes::AcceptVerdict::SupersededAfterUse => Some("node.cert_reuse"),
        _ => None,
    }
}

/// The automatic disable in `tx`, whose accept check holds the row lock: the row, `NODE_UNAVAILABLE`
/// and one record (2.13). Commits.
pub(super) async fn commit_disable(
    tx: Tx<'_>,
    node: &NodeIdentity,
    conn: &NodeConnInfo,
    action: &'static str,
) -> Result<(), StoreError> {
    let outcome = wb_store::nodes::update_node_disabled(&tx, node.node_id, None, false).await?;
    if let wb_store::nodes::DisableOutcome::Disabled { node: row, at } = outcome {
        let payload = EventPayload::NodeUnavailable(NodeUnavailablePayload {
            reason: NodeUnavailableReason::Disabled,
        });
        append_node_event(&tx, node.node_id, row.organization_id, &payload, at).await?;
        let rec = NewAudit {
            organization_id: Some(row.organization_id),
            actor_type: ActorType::Node,
            actor_id: Some(node.node_id),
            action,
            target_type: "execution_node",
            target_id: Some(node.node_id.to_string()),
            outcome: AuditOutcome::Success,
            correlation_id: None,
            details: json!({ "certSerial": node.serial }),
            client_ip: conn.peer.map(|a| a.ip()),
        };
        wb_store::audit::append(&tx, &rec).await?;
    }
    wb_store::db::commit(tx).await
}

// ---- admission and refusal ----

/// What the first accept check, without a lock, is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Call {
    Connect,
    Upload,
    Secret,
}

impl Gateway {
    /// One `warn` per node and window for a refused call or stream.
    pub(super) fn log_refused(&self, node: Uuid, reason: &str, cause: &str, error: &str) {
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

    /// The limit of a task or of a message has passed. Its line has no log window: each one took
    /// 20 s to write.
    pub(super) fn past_limit(&self, node: Uuid) -> Status {
        tracing::warn!(
            kind = "node_session_refused",
            node_id = %node,
            reason = "unavailable",
            cause = "time_limit",
            "node call refused"
        );
        unavailable_status()
    }

    /// Counts one call of the certificate from this address, before any database access.
    pub(super) fn within_budget(
        &self,
        node: &NodeIdentity,
        conn: &NodeConnInfo,
    ) -> Result<(), Status> {
        let address = address_key(conn.peer.map(|a| a.ip()));
        if self
            .live
            .budget
            .take(node.node_id, &node.serial, address, Instant::now())
        {
            Ok(())
        } else {
            Err(self.refuse_unavailable(node.node_id, "budget", ""))
        }
    }

    /// `node.cert_refused`, once per node and window. The answer does not depend on it; a write
    /// that fails or is cut gives the slot back.
    async fn record_cert_refused(
        &self,
        node: &NodeIdentity,
        organization_id: Option<Uuid>,
        conn: &NodeConnInfo,
    ) {
        let rec = NewAudit {
            organization_id,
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
        if let Err(e) = self
            .record_refusal(node.node_id, "node.cert_refused", &rec)
            .await
        {
            tracing::error!(kind = "audit_failed", error = %e, "node.cert_refused not recorded");
        }
    }

    /// The answer to a failed accept check: the connection closes after it. A superseded certificate
    /// is audited. The caller has given its database connection back.
    pub(super) async fn refuse(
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
            self.record_cert_refused(node, accept.organization_id, conn)
                .await;
        }
        status
    }

    /// The answer to a verdict other than `Accepted` where it disables nothing.
    pub(super) async fn refuse_verdict(
        &self,
        node: &NodeIdentity,
        accept: wb_store::nodes::NodeAccept,
        conn: &NodeConnInfo,
    ) -> Status {
        match accept.verdict {
            wb_store::nodes::AcceptVerdict::SupersededAfterUse => {
                self.refuse_previous(node, accept.organization_id, conn)
                    .await
            }
            _ => self.refuse(node, accept, conn).await,
        }
    }

    /// The previous certificate after use where it disables nothing: a heartbeat, a report, a
    /// recheck (2.17 point 7), or what was held back (rule (d)). `unavailable`, not
    /// `certificate_superseded`, which would stop a real daemon before its next `Hello` decides.
    pub(super) async fn refuse_previous(
        &self,
        node: &NodeIdentity,
        organization_id: Option<Uuid>,
        conn: &NodeConnInfo,
    ) -> Status {
        conn.close_soon();
        self.record_cert_refused(node, organization_id, conn).await;
        self.refuse_unavailable(node.node_id, "superseded", "")
    }

    /// The answer to the call or message that made the server disable the node. The disable is
    /// committed and its database connection given back; the other sessions of the node end too.
    pub(super) fn disabled_by_server(
        self: &Arc<Self>,
        node: Uuid,
        conn: &NodeConnInfo,
        action: &str,
    ) -> Status {
        conn.close_soon();
        tracing::warn!(
            kind = "node_session_refused",
            node_id = %node,
            reason = "node_disabled",
            cause = action,
            "the node is disabled"
        );
        self.recheck(node);
        Status::permission_denied("node_disabled")
    }

    /// Tells every open session of the node to run the accept check at its next free moment. Starts
    /// a task and returns at once. The signal carries no claim, so a needless one does no harm.
    pub(super) fn recheck(self: &Arc<Self>, node_id: Uuid) {
        // No lock: no `Hello` of this node got as far as the map.
        let Some(lock) = self.live.locks().get(&node_id).cloned() else {
            return;
        };
        let gw = self.clone();
        tokio::spawn(async move {
            // Behind a `Hello` in progress, so that its session is in the map. Past the limit the
            // sessions are told anyway.
            let _held = gw.live.within_limit(lock.lock()).await;
            for e in gw.live.sessions().get(&node_id).into_iter().flatten() {
                e.tell.send_modify(|t| t.rechecks += 1);
            }
        });
    }

    /// Budget and a place, then, in a task of its own, the accept check without a lock (`Connect`,
    /// `FetchSecret`, `UploadArtifact`) and for `FetchSecret` the `secret.denied` record. A client
    /// that cancels drops only the wait: the record is still written, or its window slot given
    /// back. The place goes with the task, so cancelled calls cannot pile up. `Connect` goes on
    /// with the previous certificate after use: only its `Hello` decides.
    pub(super) async fn admit(
        self: Arc<Self>,
        node: NodeIdentity,
        conn: NodeConnInfo,
        call: Call,
    ) -> Result<wb_store::nodes::NodeAccept, Status> {
        self.within_budget(&node, &conn)?;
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
                match accept.verdict {
                    wb_store::nodes::AcceptVerdict::Accepted => {
                        conn.certified.store(true, Ordering::Relaxed)
                    }
                    // Not certified: the connection ends when no `Hello` comes (2.13).
                    wb_store::nodes::AcceptVerdict::SupersededAfterUse if call == Call::Connect => {
                    }
                    _ => return Err(gw.refuse(&node, accept, &conn).await),
                }
                if call == Call::Secret {
                    gw.record_secret_denied(&node, accept.organization_id, &conn)
                        .await?;
                }
                Ok(accept)
            };
            gw.live
                .within_limit(work)
                .await
                .unwrap_or_else(|| Err(gw.past_limit(node.node_id)))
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
        /// The old daemon streams it named.
        spool: HashSet<Uuid>,
    },
    Events(ingest::Batch),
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

/// The daemon streams of `Hello.spool_streams`; entries of another kind are ignored.
fn spool(list: Vec<pb::StreamPosition>) -> Option<HashSet<Uuid>> {
    if list.len() > MAX_SPOOL_STREAMS {
        return None;
    }
    list.into_iter()
        .filter(|s| s.kind == pb::StreamKind::Daemon as i32)
        .map(|s| Uuid::parse_str(&s.stream_id).ok())
        .collect()
}

/// Checks one message without the database and takes it apart. `first`: only `Hello` may come, and
/// after it no other `Hello`.
fn read(
    message: pb::DaemonMessage,
    first: bool,
    server: (u64, u64),
    node_id: Uuid,
) -> Result<Op, Bad> {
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
                spool: spool(hello.spool_streams).ok_or(Bad::Violation)?,
                daemon_version: hello.binary_version,
            })
        }
        (Some(Daemon::Heartbeat(beat)), false) => Ok(Op::Heartbeat {
            capacity: beat.capacity.as_ref().map(capacity),
        }),
        (Some(Daemon::CapabilityReport(report)), false) => capabilities(report.capabilities)
            .map(Op::Capabilities)
            .ok_or(Bad::Violation),
        (Some(Daemon::EventBatch(batch)), false) => ingest::read(batch, node_id)
            .map(Op::Events)
            .ok_or(Bad::Violation),
        // `CommandReceipt` comes with M4.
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
            "quarantine_flood" => "quarantine_flood",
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
    let accept = gw
        .clone()
        .admit(node.clone(), conn.clone(), Call::Connect)
        .await?;
    // The session never waits for the client: see `ANSWERS`.
    let (tx, rx) = mpsc::channel(ANSWERS);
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
                // Let in with the previous certificate and gone without a `Hello`: refused. A
                // `Hello` that disabled the node has its own record.
                let disabled = end.reason == "node_disabled";
                if accept.verdict == wb_store::nodes::AcceptVerdict::SupersededAfterUse && !disabled
                {
                    gw.live
                        .within_limit(gw.record_cert_refused(&node, accept.organization_id, &conn))
                        .await;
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

/// Resolves once the map tells this session something that `holds`; never for one that is not in
/// the map.
async fn wait_told(told: &mut Option<watch::Receiver<Told>>, holds: impl Fn(&Told) -> bool) {
    if let Some(told) = told
        && told.wait_for(|t| holds(t)).await.is_ok()
    {
        return;
    }
    std::future::pending().await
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
    let interval = Duration::from_millis(gw.config.heartbeat_ms);
    let replaced = || End::with(Status::aborted("session_replaced"), "session_replaced");
    let stopped = gw.live.stopped();
    tokio::pin!(stopped);
    // What the map tells this session, and its own message budget, once it is in the map.
    let mut told: Option<watch::Receiver<Told>> = None;
    let mut window: Option<Window> = None;
    let mut streams: Option<ingest::Streams> = None;
    let mut rechecked = 0;
    let mut heard = Instant::now();
    loop {
        let state = told.as_ref().map(|t| *t.borrow()).unwrap_or_default();
        if state.ended {
            return replaced();
        }
        if state.rechecks != rechecked {
            let began = Instant::now();
            // A new mark or end drops this work too (2.17 point 3); the check then runs again.
            tokio::select! {
                biased;
                () = wait_told(&mut told, |t| t.ended || t.marked != state.marked) => {}
                end = recheck_session(gw, node, conn) => match end {
                    Some(end) => return end,
                    // A check that hid the end of the first interval of a mark: what waits
                    // unread may be what a dead daemon left, so none of it is judged.
                    None if state.marked.is_some_and(|at| {
                        began.saturating_duration_since(at) < interval && at.elapsed() >= interval
                    }) => return replaced(),
                    None => rechecked = state.rechecks,
                },
            }
            continue;
        }
        // A marked session ends three intervals after its mark; its silence means nothing.
        let deadline = match state.marked {
            Some(at) => at + interval * 3,
            None => heard + lease,
        };
        if tx.capacity() < 2 {
            // It holds what waits for it, so it does not keep its connection.
            conn.close_soon();
            return End::refused(gw.refuse_unavailable(node.node_id, "not_reading", ""));
        }
        let next = tokio::select! {
            biased;
            () = wait_told(&mut told, |t| *t != state) => continue,
            () = &mut stopped => return End::with(unavailable_status(), "server_stopping"),
            () = tx.closed() => return End { reason: "closed", status: None },
            next = tokio::time::timeout_at(deadline.into(), inbound.message()) => next,
        };
        let message = match next {
            Err(_) if state.marked.is_some() => return replaced(),
            Err(_) => {
                // A silent peer must not keep its place (2.7).
                conn.close_soon();
                return End::with(unavailable_status(), "silent");
            }
            Ok(Ok(Some(message))) => message,
            Ok(Ok(None)) => {
                return End {
                    reason: "closed",
                    status: None,
                };
            }
            // Over the cap (`OUT_OF_RANGE`) or not decodable (`INTERNAL`); the text of `tonic`
            // is never passed on. Anything else is a lost client.
            Ok(Err(e)) if matches!(e.code(), Code::OutOfRange | Code::Internal) => {
                return End::violation();
            }
            Ok(Err(_)) => {
                return End {
                    reason: "closed",
                    status: None,
                };
            }
        };
        heard = Instant::now();
        // A marked session: before the content is looked at, and whatever its budget says. Inside
        // one interval it is what a dead daemon left behind; later two processes are alive.
        if let Some(at) = told.as_ref().and_then(|t| t.borrow().marked) {
            if at.elapsed() < interval {
                continue;
            }
            return duplicate(gw, node, conn).await;
        }
        // The message is taken apart here, before anything waits again.
        let op = match read(message, session.is_none(), server, node.node_id) {
            Ok(op) => op,
            Err(Bad::Violation) => return End::violation(),
            Err(Bad::Upgrade) => {
                return End::with(
                    Status::failed_precondition("upgrade_required"),
                    "upgrade_required",
                );
            }
        };
        // A batch does not count in the budget (2.18): one at a time and 4 places bound it.
        let within = match (&op, &mut window) {
            (Op::Events(_), _) => Ok(()),
            (_, Some(window)) => window
                .take(gw.live.budget.limit, heard)
                .then_some(())
                .ok_or_else(|| gw.refuse_unavailable(node.node_id, "budget", "")),
            (_, None) => gw.within_budget(node, conn),
        };
        if let Err(status) = within {
            return End::refused(status);
        }
        let op = match (op, &streams) {
            (Op::Events(batch), Some(streams)) => {
                // Also the wait for a place ends on a stop, a gone client, a mark or an end. A
                // transaction that is cut rolls back; without an answer the daemon sends again.
                let answered = tokio::select! {
                    biased;
                    () = wait_told(&mut told, |t| t.ended || t.marked.is_some()) => continue,
                    () = &mut stopped => {
                        return End::with(unavailable_status(), "server_stopping");
                    }
                    () = tx.closed() => return End { reason: "closed", status: None },
                    answered = gw
                        .live
                        .within_limit(ingest::store(gw, node, conn, streams, batch)) => answered,
                };
                let answered = match answered {
                    None => return End::with(gw.past_limit(node.node_id), "time_limit"),
                    Some(Err(status)) => return End::refused(status),
                    Some(Ok(answered)) => answered,
                };
                heard = Instant::now();
                if let Some(reply) = answered.reply
                    && tx.try_send(Ok(reply)).is_err()
                {
                    return End {
                        reason: "closed",
                        status: None,
                    };
                }
                if answered.flood {
                    conn.close_soon();
                    return End::refused(Status::resource_exhausted("quarantine_flood"));
                }
                // The window is of the node; a marked session never ends because of it.
                let marked = told.as_ref().is_some_and(|t| t.borrow().marked.is_some());
                if answered.stored == 0 && !gw.live.idle_batch(node.node_id) && !marked {
                    return End::refused(gw.refuse_unavailable(node.node_id, "budget", ""));
                }
                continue;
            }
            (op, _) => op,
        };
        // The limit is around the whole message, with the wait for the node lock (2.17).
        let handled = tokio::select! {
            biased;
            // Its transaction rolls back.
            () = wait_told(&mut told, |t| t.ended || t.marked.is_some()) => continue,
            handled = gw.live.within_limit(handle(gw, node, conn, op)) => handled,
        };
        let accepted = match handled {
            None => return End::with(gw.past_limit(node.node_id), "time_limit"),
            Some(Err(status)) => return End::refused(status),
            Some(Ok(accepted)) => accepted,
        };
        // Its own work is not silence of the peer.
        heard = Instant::now();
        if let Some(hello) = accepted {
            let session_id = hello.registered.session_id;
            told = Some(hello.told);
            window = Some(Window::new(Instant::now()));
            streams = Some(hello.streams);
            *session = Some(hello.registered);
            tracing::info!(
                kind = "node_session_started",
                node_id = %node.node_id,
                session_id = %session_id,
                daemon_version = hello.daemon_version,
                "node session started"
            );
            if tx.try_send(Ok(welcome(gw, session_id, hello.now))).is_err() {
                return End {
                    reason: "closed",
                    status: None,
                };
            }
        }
    }
}

/// An accepted `Hello`: its session is in the map.
struct Accepted {
    registered: Registered,
    told: watch::Receiver<Told>,
    now: time::OffsetDateTime,
    daemon_version: String,
    streams: ingest::Streams,
}

/// One message. A `Hello` holds the node lock over its transaction and the map entry together, so
/// that two of them end in the map and in the row in the same order.
async fn handle(
    gw: &Arc<Gateway>,
    node: &NodeIdentity,
    conn: &NodeConnInfo,
    op: Op,
) -> Result<Option<Accepted>, Status> {
    let Op::Hello {
        boot_id,
        ref daemon_version,
        ref spool,
        ..
    } = op
    else {
        apply(gw, node, conn, op, None).await?;
        return Ok(None);
    };
    let daemon_version = daemon_version.clone();
    let streams = ingest::Streams {
        own: boot_id,
        declared: spool.clone(),
    };
    let lock = gw.live.node_lock(node.node_id);
    let mut held = lock.lock().await;
    let (now, first_use) = apply(gw, node, conn, op, Some(&mut held)).await?;
    // No `await` from the commit to here, so neither a limit nor a signal can part the two.
    if first_use {
        held.first_used_on = Some(conn.accepted);
    }
    let (registered, told) = Registered::new(gw, node.node_id, boot_id, conn.accepted);
    conn.opened(registered.session_id, boot_id);
    Ok(Some(Accepted {
        registered,
        told,
        now,
        daemon_version,
        streams,
    }))
}

/// The accept check of `recheck`, without a lock. `None`: the session goes on.
async fn recheck_session(gw: &Gateway, node: &NodeIdentity, conn: &NodeConnInfo) -> Option<End> {
    let work = async {
        let accept = async {
            let db = gw.db.client().await?;
            wb_store::nodes::get_node_accept(&db, node.node_id, &node.serial, node.not_after, false)
                .await
        }
        .await;
        match accept {
            Err(e) => Some(gw.refuse_unavailable(node.node_id, "database", &e.to_string())),
            Ok(accept) => match accept.verdict {
                wb_store::nodes::AcceptVerdict::Accepted => None,
                _ => Some(gw.refuse_verdict(node, accept, conn).await),
            },
        }
    };
    match gw.live.within_limit(work).await {
        None => Some(End::with(gw.past_limit(node.node_id), "time_limit")),
        Some(status) => status.map(End::refused),
    }
}

/// A message of a marked session, one heartbeat interval or more after the mark: two processes hold
/// the certificate (2.17 points 4 and 5). Ends the session.
async fn duplicate(gw: &Arc<Gateway>, node: &NodeIdentity, conn: &NodeConnInfo) -> End {
    let work = async {
        let mut db = gw.db.client().await?;
        let tx = wb_store::db::begin(&mut db).await?;
        let accept =
            wb_store::nodes::get_node_accept(&tx, node.node_id, &node.serial, node.not_after, true)
                .await?;
        if let Some(action) = disables(accept.verdict, true, false) {
            commit_disable(tx, node, conn, action).await?;
            drop(db);
            return Ok(gw.disabled_by_server(node.node_id, conn, action));
        }
        drop(tx);
        drop(db);
        Ok::<_, StoreError>(gw.refuse(node, accept, conn).await)
    };
    match gw.live.within_limit(work).await {
        None => End::with(gw.past_limit(node.node_id), "time_limit"),
        Some(Ok(status)) => End::refused(status),
        Some(Err(e)) => {
            End::refused(gw.refuse_unavailable(node.node_id, "database", &e.to_string()))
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
/// Returns database time and whether a `Hello` was the first use of its certificate, or the status
/// that ends the session. `held`: what the node lock guards, for a `Hello`.
async fn apply(
    gw: &Arc<Gateway>,
    node: &NodeIdentity,
    conn: &NodeConnInfo,
    op: Op,
    held: Option<&mut NodeState>,
) -> Result<(time::OffsetDateTime, bool), Status> {
    let failed =
        |e: wb_store::StoreError| gw.refuse_unavailable(node.node_id, "database", &e.to_string());
    let mut db = gw.db.client().await.map_err(failed)?;
    let tx = wb_store::db::begin(&mut db).await.map_err(failed)?;
    let accept =
        wb_store::nodes::get_node_accept(&tx, node.node_id, &node.serial, node.not_after, true)
            .await
            .map_err(failed)?;
    if accept.verdict != wb_store::nodes::AcceptVerdict::Accepted {
        // A heartbeat or a report never disables (2.10).
        if let Op::Hello { boot_id, .. } = &op
            && let Some(action) = disables(
                accept.verdict,
                false,
                held_back(
                    Some(*boot_id),
                    accept.last_boot_id,
                    conn.accepted,
                    held.and_then(|h| h.first_used_on),
                ),
            )
        {
            commit_disable(tx, node, conn, action)
                .await
                .map_err(failed)?;
            drop(db);
            return Err(gw.disabled_by_server(node.node_id, conn, action));
        }
        drop(tx);
        drop(db);
        return Err(gw.refuse_verdict(node, accept, conn).await);
    }
    // A late `Hello` of a dead process: a live one of another process is on a newer connection.
    // Before anything is stored. Not for the first use of the current certificate.
    if let Op::Hello { boot_id, .. } = &op
        && let Some(held) = held
        && !(accept.current_unused && !accept.previous)
        && gw.live.newer_process(node.node_id, *boot_id, conn.accepted)
        && held
            .refused_older_at
            .is_none_or(|at| at.elapsed() >= older_window(gw.config.reconnect_backoff_max_ms))
    {
        held.refused_older_at = Some(Instant::now());
        conn.close_soon();
        // No log window: at most one per node and minute.
        tracing::warn!(
            kind = "node_session_refused",
            node_id = %node.node_id,
            reason = "unavailable",
            cause = "older_connection",
            "node call refused"
        );
        return Err(unavailable_status());
    }
    if let Op::Hello { boot_id, .. } = &op {
        if wb_store::events::get_stream_id_taken(&tx, *boot_id, node.node_id)
            .await
            .map_err(failed)?
        {
            let organization = accept.organization_id.unwrap_or_default();
            let details = json!({ "count": 1, "reason": "boot_id_taken" });
            let rec = ingest::refusal(node, organization, conn, "event.stream_owner", details);
            gw.commit_refusal(tx, node.node_id, "event.stream_owner", &rec)
                .await
                .map_err(failed)?;
            return Err(violation_status());
        }
        // Never while a session is open (2.18): else a copy could fill the hour and stay, and the
        // returning daemon would be refused before anything is marked.
        if !gw.live.has_session(node.node_id)
            && wb_store::events::count_quarantined(&tx, node.node_id)
                .await
                .map_err(failed)?
                >= ingest::PLACEHOLDERS_PER_HOUR
        {
            conn.close_soon();
            return Err(Status::resource_exhausted("quarantine_flood"));
        }
    }
    let mut now = time::OffsetDateTime::UNIX_EPOCH;
    let mut back = false;
    let mut first_use = false;
    match op {
        Op::Hello {
            boot_id,
            daemon_version,
            capacity,
            capabilities,
            spool: _,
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
            first_use = wb_store::nodes::update_node_first_use(&tx, node.node_id, &node.serial)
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
        // `drive` sends it to `ingest::store`.
        Op::Events(_) => return Err(violation_status()),
    }
    wb_store::db::commit(tx).await.map_err(failed)?;
    if back {
        tracing::info!(kind = "node_available", node_id = %node.node_id, "node is back online");
    }
    Ok((now, first_use))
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
    use crate::api::state::testing::Capture;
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

    /// A session of the daemon process `boot`.
    async fn session_as(channel: &Channel, boot: Uuid) -> Peer {
        let mut stream = open(channel).await.expect("connect");
        stream.send(hello_of(boot)).await;
        stream.welcome().await;
        stream
    }

    fn hello_of(boot: Uuid) -> pb::DaemonMessage {
        let mut hello = hello_with("0.1.0", Vec::new());
        hello.boot_id = boot.to_string();
        message(Daemon::Hello(hello))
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
        let here = address_key(Some("192.0.2.1".parse().unwrap()));
        let there = address_key(Some("192.0.2.2".parse().unwrap()));
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        for i in 0..22 {
            assert!(budget.take(one, "01", here, at(i * 1000)), "{i}");
        }
        assert!(!budget.take(one, "01", here, at(59_000)), "full");
        assert!(budget.take(two, "01", here, at(59_000)), "per node");
        assert!(budget.take(one, "02", here, at(59_000)), "per serial");
        assert!(budget.take(one, "01", there, at(59_000)), "per address");
        assert!(budget.take(one, "01", here, at(60_000)), "the next window");
    }

    #[test]
    fn a_window_that_is_over_leaves_at_the_next_new_one_at_most_once_a_second() {
        let budget = Budget::new(60_000);
        let start = Instant::now();
        let nodes = [(); 4].map(|()| Uuid::now_v7());
        let take = |node: usize, ms| {
            budget.take(
                nodes[node],
                "01",
                Uuid::nil(),
                start + Duration::from_millis(ms),
            );
            let windows = budget.windows.lock().unwrap();
            windows
                .0
                .contains_key(&(nodes[0], "01".to_owned(), Uuid::nil()))
        };
        assert!(take(0, 0));
        assert!(take(1, 59_500), "still open");
        assert!(take(2, 60_200), "over, but the map was read 0.7 s ago");
        assert!(!take(3, 60_600), "read again, and removed");
    }

    #[test]
    fn only_these_verdicts_disable() {
        let (reuse, duplicate) = (Some("node.cert_reuse"), Some("node.duplicate_session"));
        assert_eq!(
            disables(wb_store::nodes::AcceptVerdict::Accepted, false, false),
            None
        );
        assert_eq!(
            disables(wb_store::nodes::AcceptVerdict::Accepted, true, false),
            duplicate
        );
        assert_eq!(
            disables(
                wb_store::nodes::AcceptVerdict::SupersededAfterUse,
                false,
                false
            ),
            reuse
        );
        assert_eq!(
            disables(
                wb_store::nodes::AcceptVerdict::SupersededAfterUse,
                false,
                true
            ),
            None
        );
        // The exception is for `Hello` and renewal only.
        assert_eq!(
            disables(
                wb_store::nodes::AcceptVerdict::SupersededAfterUse,
                true,
                true
            ),
            duplicate
        );
        for verdict in [
            wb_store::nodes::AcceptVerdict::Disabled,
            wb_store::nodes::AcceptVerdict::Expired,
            wb_store::nodes::AcceptVerdict::OtherSerial,
            wb_store::nodes::AcceptVerdict::UnknownNode,
        ] {
            assert_eq!(disables(verdict, false, false), None);
            assert_eq!(disables(verdict, true, false), None);
        }
    }

    #[test]
    fn held_back_needs_the_same_process_and_an_older_connection() {
        let (boot, other) = (Uuid::now_v7(), Uuid::now_v7());
        let old = Instant::now();
        let new = old + Duration::from_secs(1);
        assert!(held_back(Some(boot), Some(boot), old, Some(new)));
        assert!(
            !held_back(Some(other), Some(boot), old, Some(new)),
            "another process"
        );
        assert!(!held_back(None, None, old, Some(new)), "no accepted Hello");
        assert!(
            !held_back(Some(boot), Some(boot), new, Some(old)),
            "after the first use"
        );
        assert!(
            !held_back(Some(boot), Some(boot), new, Some(new)),
            "the first use itself"
        );
        assert!(
            !held_back(Some(boot), Some(boot), old, None),
            "first use not seen"
        );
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
        let read = |m, first| read(m, first, server, Uuid::nil());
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
        // The messages after `Hello` have 22 of their own.
        for i in 1..=23 {
            stream.send(heartbeat(Some(capacity_of(i, 0)))).await;
        }
        is(stream.refused().await, Code::Unavailable, "unavailable");
        let last = "SELECT capacity_total::bigint FROM execution_node";
        assert_eq!(node.db.count(last).await, 22);
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_new_session_replaces_the_old_one_and_each_end_gives_back() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        let boot = Uuid::now_v7();
        let mut old = session_as(&channel(&node, &d).await, boot).await;
        let first = node.gw.live.session_of(d.id).expect("first");
        // The second daemon runs on a runtime of its own, so that it can vanish.
        let (runtime, new) = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let runtime = tokio::runtime::Runtime::new().expect("runtime");
                    let new = runtime
                        .block_on(async { session_as(&channel(&node, &d).await, boot).await });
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

    // ---- part C: disabling, duplicates, renewal ----

    /// Time rules run on an interval of 5 s; 44 calls a minute.
    const TIMED: [(&str, &str); 1] = [("WB_HEARTBEAT_MS", "5000")];
    const INTERVAL: Duration = Duration::from_secs(5);
    const DISABLED: &str = "SELECT count(*) FROM execution_node WHERE status = 'disabled'";
    /// Statements of this database that wait for a lock; a row lock does not name its database.
    const WAITING: &str = "SELECT count(*) FROM pg_locks l JOIN pg_stat_activity a USING (pid)
        WHERE NOT l.granted AND a.datname = current_database()";
    const LOCK_ROW: &str = "BEGIN; SELECT 1 FROM execution_node FOR UPDATE";

    /// The row as if the certificate of `d` had been renewed and the new one used.
    async fn used_after(node: &Node) {
        node.db
            .run(
                "UPDATE execution_node SET prev_cert_serial = cert_serial, cert_serial = '0102',
                   cert_first_used_at = now()",
            )
            .await;
    }

    fn with_certificate(d: &Node_, cert: String, key: String, serial: String) -> Node_ {
        Node_ {
            id: d.id,
            org: d.org,
            cert,
            key,
            serial,
        }
    }

    /// `d` with a current certificate that is past half of its life: issued two hours ago, with one
    /// left.
    async fn aged(node: &Node, d: &Node_) -> Node_ {
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("key");
        let csr = rcgen::CertificateParams::default()
            .serialize_request(&key)
            .expect("csr");
        let public = crate::node_gateway::pki::node_key(csr.der()).expect("P-256");
        let now = time::OffsetDateTime::now_utc()
            .replace_nanosecond(0)
            .expect("whole seconds");
        let cert = node
            .gw
            .ca
            .sign_node(
                d.id,
                &public,
                now - time::Duration::hours(2),
                now + time::Duration::hours(1),
            )
            .expect("signed");
        node.db
            .run(&format!(
                "UPDATE execution_node SET cert_serial = '{}',
                   cert_expires_at = now() + interval '1 hour'",
                cert.serial
            ))
            .await;
        with_certificate(d, cert.pem, key.serialize_pem(), cert.serial)
    }

    async fn renew_with(channel: &Channel, csr_der: Vec<u8>) -> (Code, String) {
        let mut client = NodeGatewayClient::new(channel.clone());
        let call = client.renew_certificate(pb::RenewCertificateRequest { csr_der });
        status_of(call.await.expect_err("refused"))
    }

    async fn renew_refused(channel: &Channel) -> (Code, String) {
        renew_with(channel, request("", "").1.csr_der).await
    }

    async fn renewed(channel: &Channel, d: &Node_) -> Node_ {
        let (key, request) = request("", "");
        let answer = NodeGatewayClient::new(channel.clone())
            .renew_certificate(pb::RenewCertificateRequest {
                csr_der: request.csr_der,
            })
            .await
            .expect("renewed")
            .into_inner();
        with_certificate(
            d,
            answer.client_certificate_pem,
            key.serialize_pem(),
            answer.cert_serial,
        )
    }

    async fn row_names(node: &Node, current: &str, previous: &str) -> bool {
        let sql = format!(
            "SELECT count(*) FROM execution_node
               WHERE cert_serial = '{current}' AND prev_cert_serial = '{previous}'"
        );
        node.db.count(&sql).await == 1
    }

    async fn disabled_by(node: &Node, d: &Node_, action: &str) {
        count_is(node, DISABLED, 1).await;
        let record = format!(
            "{} AND organization_id = '{}' AND actor_type = 'node' AND outcome = 'success'
               AND details->>'certSerial' = '{}'",
            audits(action),
            d.org,
            d.serial
        );
        assert_eq!(node.db.count(&record).await, 1, "{action}");
        assert_eq!(node.db.count(&events("NODE_UNAVAILABLE")).await, 1);
        assert_eq!(node.db.count(&audits("node.disabled")).await, 0);
        assert_eq!(node.db.count(&audits("node.cert_refused")).await, 0);
    }

    async fn not_disabled(node: &Node) {
        assert_eq!(node.db.count(DISABLED).await, 0);
        assert_eq!(node.db.count(&audits("node.cert_reuse")).await, 0);
        assert_eq!(node.db.count(&audits("node.duplicate_session")).await, 0);
    }

    async fn stored(node: &Node, capacity: u32) {
        let sql = format!("SELECT count(*) FROM execution_node WHERE capacity_total = {capacity}");
        count_is(node, &sql, 1).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn messages_of_a_replaced_session_inside_the_first_interval_are_dropped() {
        let node = start_with(Limits::default(), &TIMED).await;
        let d = enrolled(&node).await;
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let mut old = session_as(&channel(&node, &d).await, a).await;
        let mut new = session_as(&channel(&node, &d).await, b).await;
        old.send(heartbeat(Some(capacity_of(9, 9)))).await;
        new.send(heartbeat(Some(capacity_of(3, 0)))).await;
        stored(&node, 3).await;
        tokio::time::sleep(INTERVAL + Duration::from_millis(500)).await;
        not_disabled(&node).await;
        let leftover = "SELECT count(*) FROM execution_node WHERE capacity_total = 9";
        assert_eq!(node.db.count(leftover).await, 0, "dropped");

        // The control: the same message after the interval.
        old.send(heartbeat(Some(capacity_of(9, 9)))).await;
        is(old.refused().await, Code::PermissionDenied, "node_disabled");
        is(new.refused().await, Code::PermissionDenied, "node_disabled");
        disabled_by(&node, &d, "node.duplicate_session").await;
        for boot in [a, b] {
            for table in ["audit_record", "platform_event"] {
                let sql = format!("SELECT count(*) FROM {table} t WHERE t::text LIKE '%{boot}%'");
                assert_eq!(node.db.count(&sql).await, 0, "no boot id in {table}");
            }
        }
        node.stop().await;
    }

    /// A slow database call of the dead process must not make the message behind it look late.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_leftover_behind_a_slow_database_call_is_read_at_once_and_dropped() {
        let node = start_with(Limits::default(), &TIMED).await;
        let d = enrolled(&node).await;
        let mut old = session(&channel(&node, &d).await).await;
        // The row locks queue: the new `Hello`, then a second holder, then the old heartbeat.
        // Holders from the app pool: the pool of `sql` has two, and `count` needs one.
        let first = node.db.app.client().await.expect("pool");
        first.batch_execute(LOCK_ROW).await.expect("lock");
        let other = channel(&node, &d).await;
        let new = tokio::spawn(async move { session(&other).await });
        count_is(&node, WAITING, 1).await;
        let second = node.db.app.client().await.expect("pool");
        let second = tokio::spawn(async move {
            second.batch_execute(LOCK_ROW).await.expect("lock");
            second
        });
        count_is(&node, WAITING, 2).await;
        old.send(heartbeat(Some(capacity_of(5, 0)))).await;
        old.send(heartbeat(Some(capacity_of(6, 0)))).await;
        count_is(&node, WAITING, 3).await;
        first.batch_execute("COMMIT").await.expect("unlock");
        let _new = new.await.expect("the new session");
        let second = second.await.expect("the second holder");
        tokio::time::sleep(INTERVAL + Duration::from_secs(1)).await;
        second.batch_execute("COMMIT").await.expect("unlock");
        is(old.refused().await, Code::Aborted, "session_replaced");
        not_disabled(&node).await;
        let leftovers = "SELECT count(*) FROM execution_node WHERE capacity_total IN (5, 6)";
        assert_eq!(node.db.count(leftovers).await, 0);
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_second_hello_of_the_same_boot_ends_the_old_session_and_disables_nothing() {
        let node = start_with(Limits::default(), &TIMED).await;
        let d = enrolled(&node).await;
        let boot = Uuid::now_v7();
        let mut old = session_as(&channel(&node, &d).await, boot).await;
        let new = session_as(&channel(&node, &d).await, boot).await;
        is(old.refused().await, Code::Aborted, "session_replaced");
        assert!(!node.gw.live.unsettled(d.id), "ended, never marked");
        new.send(heartbeat(Some(capacity_of(3, 0)))).await;
        stored(&node, 3).await;
        not_disabled(&node).await;
        node.stop().await;
    }

    /// 2.17 point 7, and the next `Hello` with that certificate decides.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_heartbeat_with_the_previous_certificate_is_refused_and_does_not_disable() {
        let node = start_with(Limits::default(), &TIMED).await;
        let d = enrolled(&node).await;
        let channel = channel(&node, &d).await;
        let mut stream = session(&channel).await;
        used_after(&node).await;
        stream.send(heartbeat(Some(capacity_of(9, 9)))).await;
        is(stream.refused().await, Code::Unavailable, "unavailable");
        not_disabled(&node).await;
        assert_eq!(node.db.count(&audits("node.cert_refused")).await, 1);
        // The connection is gone: the same channel gets a second `Connect`.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let mut again = open(&channel).await.expect("let in until its Hello");
        again.send(hello()).await;
        is(
            again.refused().await,
            Code::PermissionDenied,
            "node_disabled",
        );
        count_is(&node, DISABLED, 1).await;
        assert_eq!(node.db.count(&audits("node.cert_reuse")).await, 1);
        assert_eq!(node.db.count(&audits("node.cert_refused")).await, 1);
        node.stop().await;
    }

    /// `enroll --force` on another machine while the old daemon still runs.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_session_of_a_node_enrolled_again_is_refused_and_does_not_disable() {
        let node = start_with(Limits::default(), &TIMED).await;
        let (org, caller) = node.db.org_and_user("viewer", false).await;
        let secret = node.token(&caller, org, NodeKind::Personal, None).await;
        let (key, first) = enroll(&node, &secret).await.expect("enrolled");
        let id: Uuid = first.node_id.parse().expect("node id");
        let pem = (first.client_certificate_pem, key.serialize_pem());
        let mut old = session(&node.channel(Some((&pem.0, &pem.1))).await).await;
        let secret = node.token(&caller, org, NodeKind::Personal, Some(id)).await;
        let (key, again) = enroll(&node, &secret).await.expect("enrolled again");
        let pem = (again.client_certificate_pem, key.serialize_pem());
        let new = session(&node.channel(Some((&pem.0, &pem.1))).await).await;
        tokio::time::sleep(INTERVAL + Duration::from_millis(500)).await;
        old.send(heartbeat(None)).await;
        is(
            old.refused().await,
            Code::Unauthenticated,
            "certificate_superseded",
        );
        not_disabled(&node).await;
        new.send(heartbeat(Some(capacity_of(3, 0)))).await;
        stored(&node, 3).await;
        node.stop().await;
    }

    /// Rule (d) of 2.17, one case each; `Connect` is open before the row changes, so that the
    /// transaction of `Hello` decides.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn only_the_current_or_the_previous_certificate_can_disable_the_node() {
        let node = start_with(Limits::default(), &TIMED).await;
        let d = enrolled(&node).await;

        // No certificate.
        let none = open(&node.channel(None).await)
            .await
            .err()
            .expect("refused");
        is(
            status_of(none),
            Code::Unauthenticated,
            "certificate_required",
        );
        // A certificate of another CA, and an expired one of ours: the handshake fails.
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("key");
        let mut params = rcgen::CertificateParams::default();
        params.subject_alt_names = vec![rcgen::SanType::URI(
            format!("urn:wb:node:{}", d.id).try_into().expect("uri"),
        )];
        params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ClientAuth];
        let foreign = params.self_signed(&key).expect("self signed").pem();
        let csr = rcgen::CertificateParams::default()
            .serialize_request(&key)
            .expect("csr");
        let public = crate::node_gateway::pki::node_key(csr.der()).expect("P-256");
        let now = time::OffsetDateTime::now_utc();
        let expired = node
            .gw
            .ca
            .sign_node(
                d.id,
                &public,
                now - time::Duration::hours(2),
                now - time::Duration::hours(1),
            )
            .expect("signed")
            .pem;
        used_after(&node).await;
        for cert in [foreign, expired] {
            match node.try_channel(Some((&cert, &key.serialize_pem()))).await {
                None => {}
                Some(channel) => assert!(open(&channel).await.is_err()),
            }
        }
        not_disabled(&node).await;

        let reset = format!(
            "UPDATE execution_node SET cert_serial = '{}', prev_cert_serial = NULL,
               cert_expires_at = now() + interval '1 day', cert_first_used_at = NULL",
            d.serial
        );
        for (change, reason) in [
            // Enrolled again: no previous serial.
            (
                "UPDATE execution_node SET cert_serial = '0102', prev_cert_serial = NULL",
                "certificate_superseded",
            ),
            // Two renewals old.
            (
                "UPDATE execution_node SET cert_serial = '0102', prev_cert_serial = '0304',
                   cert_first_used_at = now()",
                "certificate_superseded",
            ),
            (
                "UPDATE execution_node SET cert_expires_at = now() - interval '1 second'",
                "certificate_expired",
            ),
        ] {
            node.db.run(&reset).await;
            let mut stream = open(&channel(&node, &d).await).await.expect("connect");
            node.db.run(change).await;
            stream.send(hello()).await;
            is(stream.refused().await, Code::Unauthenticated, reason);
            not_disabled(&node).await;
        }

        // The control: the previous one after use.
        node.db.run(&reset).await;
        let mut stream = open(&channel(&node, &d).await).await.expect("connect");
        used_after(&node).await;
        stream.send(hello()).await;
        is(
            stream.refused().await,
            Code::PermissionDenied,
            "node_disabled",
        );
        count_is(&node, DISABLED, 1).await;
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_hellos_at_once_end_with_the_map_and_the_row_naming_the_same_session() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        let held = node.db.sql().await;
        held.batch_execute(LOCK_ROW).await.expect("lock");
        let start = |boot| {
            let daemon = channel(&node, &d);
            async move {
                let stream = open(&daemon.await).await.expect("connect");
                stream.send(hello_of(boot)).await;
                stream
            }
        };
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let mut one = start(a).await;
        count_is(&node, WAITING, 1).await;
        let mut two = start(b).await;
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert_eq!(
            node.db.count(WAITING).await,
            1,
            "the second waits for the node lock, not in the database"
        );
        held.batch_execute("COMMIT").await.expect("unlock");
        one.welcome().await;
        let second = two.welcome().await.session_id;
        let named = format!("SELECT count(*) FROM execution_node WHERE last_boot_id = '{b}'");
        assert_eq!(node.db.count(&named).await, 1);
        let newest = node.gw.live.session_of(d.id).expect("a session");
        assert_eq!(newest.to_string(), second);
        node.stop().await;
    }

    /// 8C-06: the session sends nothing after the disable.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_disable_committed_while_a_hello_waits_for_the_row_closes_that_session() {
        let node = start_with(Limits::default(), &SLOW).await;
        let (org, caller) = node.db.org_and_user("viewer", false).await;
        let secret = node.token(&caller, org, NodeKind::Personal, None).await;
        let (key, answer) = enroll(&node, &secret).await.expect("enrolled");
        let id: Uuid = answer.node_id.parse().expect("node id");
        let held = node.db.sql().await;
        held.batch_execute(LOCK_ROW).await.expect("lock");
        let daemon = node
            .channel(Some((&answer.client_certificate_pem, &key.serialize_pem())))
            .await;
        let mut stream = open(&daemon).await.expect("connect");
        stream.send(hello()).await;
        count_is(&node, WAITING, 1).await;
        let disable = tokio::spawn(crate::node_gateway::admin::disable(
            node.gw.clone(),
            caller,
            id,
            true,
        ));
        count_is(&node, WAITING, 2).await;
        held.batch_execute("COMMIT").await.expect("unlock");
        stream.welcome().await;
        disable.await.expect("task").expect("disabled");
        is(
            stream.refused().await,
            Code::PermissionDenied,
            "node_disabled",
        );
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_message_past_the_limit_ends_the_session_and_frees_the_node_lock() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        node.gw.live.task_limit_ms.store(1500, Ordering::Relaxed);
        let lock = node.gw.live.node_lock(d.id);
        let held = lock.clone().lock_owned().await;
        let mut stream = open(&channel(&node, &d).await).await.expect("connect");
        stream.send(hello()).await;
        is(stream.refused().await, Code::Unavailable, "unavailable");
        drop(held);
        assert!(lock.try_lock().is_ok(), "nobody is left holding it");
        let named = "SELECT count(*) FROM execution_node WHERE last_boot_id IS NOT NULL";
        assert_eq!(node.db.count(named).await, 0);

        // Every message, not only `Hello`.
        let mut stream = session(&channel(&node, &d).await).await;
        let row = node.db.sql().await;
        row.batch_execute(LOCK_ROW).await.expect("lock");
        stream.send(heartbeat(None)).await;
        is(stream.refused().await, Code::Unavailable, "unavailable");
        row.batch_execute("ROLLBACK").await.expect("unlock");
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_recheck_signals_past_a_held_node_lock_and_a_failed_check_ends_the_session() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        node.gw.live.task_limit_ms.store(1000, Ordering::Relaxed);
        let mut stream = session(&channel(&node, &d).await).await;
        let lock = node.gw.live.node_lock(d.id);
        let held = lock.lock().await;
        node.db
            .run("UPDATE execution_node SET status = 'disabled'")
            .await;
        node.gw.recheck(d.id);
        is(
            stream.refused().await,
            Code::PermissionDenied,
            "node_disabled",
        );
        drop(held);

        node.db
            .run("UPDATE execution_node SET status = 'online'")
            .await;
        let mut stream = session(&channel(&node, &d).await).await;
        // An accepted check: the session goes on.
        node.gw.recheck(d.id);
        stream.send(heartbeat(Some(capacity_of(3, 0)))).await;
        stored(&node, 3).await;
        let table = node.db.sql().await;
        table
            .batch_execute("BEGIN; LOCK TABLE execution_node IN ACCESS EXCLUSIVE MODE")
            .await
            .expect("lock");
        node.gw.recheck(d.id);
        is(stream.refused().await, Code::Unavailable, "unavailable");
        table.batch_execute("ROLLBACK").await.expect("unlock");
        node.stop().await;
    }

    /// `certificate_superseded` here would stop a real daemon before its `Hello` decides.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_recheck_of_the_previous_certificate_is_unavailable_and_disables_nothing() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        let mut stream = session(&channel(&node, &d).await).await;
        used_after(&node).await;
        node.gw.recheck(d.id);
        is(stream.refused().await, Code::Unavailable, "unavailable");
        not_disabled(&node).await;
        assert_eq!(node.db.count(&audits("node.cert_refused")).await, 1);
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_connection_is_certified_only_by_an_accepted_check() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        let now = time::OffsetDateTime::now_utc();
        let identity = NodeIdentity {
            node_id: d.id,
            serial: d.serial.clone(),
            not_after: now + time::Duration::hours(1),
            not_before: now - time::Duration::hours(1),
        };
        let check = async |call| {
            let conn = NodeConnInfo::new(None);
            let answer = node
                .gw
                .clone()
                .admit(identity.clone(), conn.clone(), call)
                .await;
            (answer.is_ok(), conn.certified.load(Ordering::Relaxed))
        };
        assert_eq!(check(Call::Connect).await, (true, true));
        used_after(&node).await;
        assert_eq!(check(Call::Connect).await, (true, false));
        assert_eq!(check(Call::Upload).await, (false, false));
        node.db
            .run("UPDATE execution_node SET status = 'disabled'")
            .await;
        assert_eq!(check(Call::Connect).await, (false, false));
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stream_let_in_with_the_previous_certificate_that_ends_without_hello_is_recorded() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        used_after(&node).await;
        let stream = open(&channel(&node, &d).await).await.expect("let in");
        drop(stream);
        count_is(&node, &audits("node.cert_refused"), 1).await;
        not_disabled(&node).await;
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_cert_refused_record_that_is_cut_gives_its_slot_back() {
        let node = start_with(Limits::default(), &SLOW).await;
        let d = enrolled(&node).await;
        node.db
            .run("UPDATE execution_node SET cert_serial = '0102'")
            .await;
        // Below the second after which the refused connection closes.
        node.gw.live.task_limit_ms.store(700, Ordering::Relaxed);
        let daemon = channel(&node, &d).await;
        let call = || {
            let daemon = daemon.clone();
            async move { fetch(&daemon).await }
        };
        let answers = past_the_limit(&node, &node.gw.live.places, LOCK_AUDIT, 1, call).await;
        is(answers[0].clone(), Code::Unavailable, "unavailable");
        is(
            fetch(&channel(&node, &d).await).await,
            Code::Unauthenticated,
            "certificate_superseded",
        );
        assert_eq!(node.db.count(&audits("node.cert_refused")).await, 1);
        node.stop().await;
    }

    /// 8C-22 and attack B: a lost answer is repeated, but not while the daemon may be about to use
    /// the certificate it did get.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_previous_certificate_renews_again_only_after_an_interval() {
        let node = start_with(Limits::default(), &TIMED).await;
        let first = enrolled(&node).await;
        let s = aged(&node, &first).await;
        let daemon = channel(&node, &s).await;
        let stream = session(&daemon).await;
        let n = renewed(&daemon, &s).await;
        assert!(row_names(&node, &n.serial, &s.serial).await);
        let record = format!(
            "{} AND actor_type = 'node' AND details->>'certSerial' = '{}'
               AND details->>'prevCertSerial' = '{}'",
            audits("node.cert_renewed"),
            n.serial,
            s.serial
        );
        assert_eq!(node.db.count(&record).await, 1);
        is(
            renew_refused(&daemon).await,
            Code::Unavailable,
            "session_unsettled",
        );
        assert!(row_names(&node, &n.serial, &s.serial).await);
        stream.send(heartbeat(None)).await;
        tokio::time::sleep(INTERVAL + Duration::from_millis(500)).await;
        stream.send(heartbeat(Some(capacity_of(3, 0)))).await;
        let again = renewed(&daemon, &s).await;
        assert!(row_names(&node, &again.serial, &s.serial).await);

        // The daemon takes the new one into use: the same process, a new connection.
        let mut next = open(&channel(&node, &again).await).await.expect("connect");
        next.send(hello()).await;
        next.welcome().await;
        let used = "SELECT count(*) FROM execution_node WHERE cert_first_used_at IS NOT NULL";
        assert_eq!(node.db.count(used).await, 1);
        not_disabled(&node).await;
        node.stop().await;
    }

    /// Attack A: a renewed certificate cannot renew at once; neither can a bad CSR.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_certificate_younger_than_half_its_life_gets_bad_request() {
        let node = start_with(Limits::default(), &TIMED).await;
        let first = enrolled(&node).await;
        let s = aged(&node, &first).await;
        let daemon = channel(&node, &s).await;
        let stream = session(&daemon).await;
        is(
            renew_with(&daemon, vec![1, 2, 3]).await,
            Code::InvalidArgument,
            "bad_request",
        );
        let t = renewed(&daemon, &s).await;
        drop(stream);
        until("gone", || async { node.gw.live.session_of(s.id).is_none() }).await;
        let thief = channel(&node, &t).await;
        let _stream = session(&thief).await;
        // Twice on the same connection: the refusal does not close it.
        for _ in 0..2 {
            is(
                renew_refused(&thief).await,
                Code::InvalidArgument,
                "bad_request",
            );
        }
        assert!(row_names(&node, &t.serial, &s.serial).await);
        assert_eq!(node.db.count(&audits("node.cert_renewed")).await, 1);
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_renewal_needs_an_open_session_on_its_own_connection() {
        let node = start_with(Limits::default(), &TIMED).await;
        let first = enrolled(&node).await;
        let s = aged(&node, &first).await;
        let without = channel(&node, &s).await;
        is(
            renew_refused(&without).await,
            Code::Unavailable,
            "session_unsettled",
        );
        // A session of the node on another connection is not enough.
        let mut stream = session(&channel(&node, &s).await).await;
        is(
            renew_refused(&without).await,
            Code::Unavailable,
            "session_unsettled",
        );
        assert_eq!(node.db.count(&audits("node.cert_renewed")).await, 0);

        // The previous certificate after use disables, with or without a session.
        used_after(&node).await;
        is(
            renew_refused(&without).await,
            Code::PermissionDenied,
            "node_disabled",
        );
        disabled_by(&node, &s, "node.cert_reuse").await;
        is(
            stream.refused().await,
            Code::PermissionDenied,
            "node_disabled",
        );
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_renewal_while_unsettled_or_while_the_node_lock_is_taken_gets_session_unsettled() {
        let node = start_with(Limits::default(), &TIMED).await;
        let first = enrolled(&node).await;
        let s = aged(&node, &first).await;
        let daemon = channel(&node, &s).await;
        let boot = Uuid::now_v7();
        let _stream = session_as(&daemon, boot).await;
        let lock = node.gw.live.node_lock(s.id);
        let held = lock.lock().await;
        is(
            renew_refused(&daemon).await,
            Code::Unavailable,
            "session_unsettled",
        );
        drop(held);
        let _other = session(&channel(&node, &s).await).await;
        is(
            renew_refused(&daemon).await,
            Code::Unavailable,
            "session_unsettled",
        );
        assert_eq!(node.db.count(&audits("node.cert_renewed")).await, 0);
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_renewal_over_the_budget_or_without_a_place_takes_no_database_connection() {
        let node = start_with(Limits::default(), &SLOW).await;
        let (d, other) = (enrolled(&node).await, enrolled(&node).await);
        let channel_of_d = channel(&node, &d).await;
        for _ in 0..22 {
            is(
                renew_refused(&channel_of_d).await,
                Code::Unavailable,
                "session_unsettled",
            );
        }
        let mut held = Vec::new();
        for _ in 0..8 {
            held.push(node.db.app.client().await.expect("pool"));
        }
        is(
            renew_refused(&channel_of_d).await,
            Code::Unavailable,
            "unavailable",
        );
        let places = node.gw.live.places.acquire_many(4).await.expect("places");
        let second = channel(&node, &other).await;
        is(
            renew_refused(&second).await,
            Code::Unavailable,
            "unavailable",
        );
        drop((places, held));
        is(
            renew_refused(&second).await,
            Code::Unavailable,
            "session_unsettled",
        );
        assert_eq!(node.gw.live.places.available_permits(), 4);
        node.stop().await;
    }

    /// 2.13: a copy that uses up the shared budget neither ends the open sessions nor saves itself
    /// from the late message, also one over the budget of its session.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_used_up_budget_does_not_hide_the_late_message() {
        let node = start_with(Limits::default(), &TIMED).await;
        let d = enrolled(&node).await;
        let mut old = session(&channel(&node, &d).await).await;
        for i in 1..=44 {
            old.send(heartbeat(Some(capacity_of(i, 0)))).await;
        }
        stored(&node, 44).await;
        let new = session(&channel(&node, &d).await).await;
        let spent = channel(&node, &d).await;
        while fetch(&spent).await.0 != Code::Unavailable {}
        new.send(heartbeat(Some(capacity_of(3, 0)))).await;
        stored(&node, 3).await;
        for _ in 0..3 {
            old.send(heartbeat(None)).await;
        }
        tokio::time::sleep(INTERVAL + Duration::from_millis(500)).await;
        not_disabled(&node).await;
        old.send(heartbeat(None)).await;
        is(old.refused().await, Code::PermissionDenied, "node_disabled");
        disabled_by(&node, &d, "node.duplicate_session").await;
        node.stop().await;
    }

    /// A daemon of the process `boot` renews and takes the new certificate into use: the previous
    /// one, `s`, is now refused to everything that is not held back.
    async fn renewed_and_used(node: &Node, s: &Node_, boot: Uuid) -> (Peer, Node_) {
        let daemon = channel(node, s).await;
        let _old = session_as(&daemon, boot).await;
        let n = renewed(&daemon, s).await;
        let next = session_as(&channel(node, &n).await, boot).await;
        (next, n)
    }

    async fn refused_as_held_back(node: &Node) {
        not_disabled(node).await;
        assert_eq!(node.db.count(&audits("node.cert_refused")).await, 1);
    }

    /// 2.17 rule (d): a `Hello` held back on the network path and released after the renewal.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_held_back_hello_is_refused_and_a_newer_connection_disables() {
        let node = start_with(Limits::default(), &TIMED).await;
        let first = enrolled(&node).await;
        let s = aged(&node, &first).await;
        let boot = Uuid::now_v7();
        let old = channel(&node, &s).await;
        let mut held = open(&old).await.expect("connect");
        let (_next, n) = renewed_and_used(&node, &s, boot).await;
        held.send(hello_of(boot)).await;
        is(held.refused().await, Code::Unavailable, "unavailable");
        refused_as_held_back(&node).await;
        // The connection closes: the same channel gets a new one, and there the same process with
        // the previous certificate disables.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let mut again = open(&old).await.expect("a new connection");
        // Only the first use counts, not a later `Hello` with the current certificate.
        let _later = session_as(&channel(&node, &n).await, boot).await;
        again.send(hello_of(boot)).await;
        is(
            again.refused().await,
            Code::PermissionDenied,
            "node_disabled",
        );
        count_is(&node, DISABLED, 1).await;
        assert_eq!(node.db.count(&audits("node.cert_reuse")).await, 1);
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn another_boot_id_on_an_old_connection_disables() {
        let node = start_with(Limits::default(), &TIMED).await;
        let first = enrolled(&node).await;
        let s = aged(&node, &first).await;
        let mut held = open(&channel(&node, &s).await).await.expect("connect");
        let (_next, _n) = renewed_and_used(&node, &s, Uuid::now_v7()).await;
        held.send(hello_of(Uuid::now_v7())).await;
        is(
            held.refused().await,
            Code::PermissionDenied,
            "node_disabled",
        );
        count_is(&node, DISABLED, 1).await;
        node.stop().await;
    }

    /// The same for `RenewCertificate`, which takes the boot id of the `Hello` of its connection.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_held_back_renewal_is_refused_and_one_without_a_hello_disables() {
        let node = start_with(Limits::default(), &TIMED).await;
        let first = enrolled(&node).await;
        let s = aged(&node, &first).await;
        let boot = Uuid::now_v7();
        let old = channel(&node, &s).await;
        let mut old_stream = session_as(&old, boot).await;
        let (_next, _n) = renewed_and_used(&node, &s, boot).await;
        is(
            old_stream.refused().await,
            Code::Aborted,
            "session_replaced",
        );
        is(renew_refused(&old).await, Code::Unavailable, "unavailable");
        refused_as_held_back(&node).await;
        // Any doubt disables: a new connection has no accepted `Hello`.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        is(
            renew_refused(&old).await,
            Code::PermissionDenied,
            "node_disabled",
        );
        count_is(&node, DISABLED, 1).await;
        node.stop().await;
    }

    #[test]
    fn an_older_connection_is_refused_again_after_the_longer_of_a_minute_and_two_ceilings() {
        assert_eq!(older_window(1_000), Duration::from_secs(60));
        assert_eq!(older_window(30_000), Duration::from_secs(60));
        assert_eq!(older_window(45_000), Duration::from_secs(90));
    }

    /// A `Hello` of a dead process that arrives late: a live one is on a newer connection.
    // One thread, so that the capture sees what the listener logs.
    #[tokio::test]
    async fn a_late_hello_of_an_older_connection_changes_nothing_and_only_once() {
        let logs = Capture::default();
        let _guard = tracing::subscriber::set_default(logs.clone());
        let older_lines = || {
            let refused = logs.of_kind("node_session_refused");
            let older = refused.iter().filter(|e| {
                e.iter()
                    .any(|(k, v)| k == "cause" && v == "older_connection")
            });
            older.count()
        };
        let node = start_with(Limits::default(), &TIMED).await;
        let d = enrolled(&node).await;
        // Accepted in this order.
        let again = channel(&node, &d).await;
        let late = channel(&node, &d).await;
        let next = channel(&node, &d).await;
        let same = channel(&node, &d).await;
        let live = channel(&node, &d).await;
        let boot = Uuid::now_v7();
        let _first = session_as(&live, boot).await;
        // The same daemon process is never refused.
        let live = session_as(&same, boot).await;
        live.send(heartbeat(Some(capacity_of(3, 0)))).await;
        stored(&node, 3).await;

        let mut stream = open(&late).await.expect("connect");
        stream.send(hello()).await;
        is(stream.refused().await, Code::Unavailable, "unavailable");
        assert_eq!(older_lines(), 1);
        // The connection is closed: a second `Connect` on the channel is the first of a new one.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        drop(open(&late).await.expect("a new connection"));
        let named = format!("SELECT count(*) FROM execution_node WHERE last_boot_id = '{boot}'");
        assert_eq!(node.db.count(&named).await, 1);
        assert_eq!(
            node.db.count("SELECT count(*) FROM node_capability").await,
            0
        );
        assert!(!node.gw.live.unsettled(d.id), "no mark");
        live.send(heartbeat(Some(capacity_of(4, 0)))).await;
        stored(&node, 4).await;
        not_disabled(&node).await;

        // A further one inside the window is accepted and marks.
        let _next = session(&next).await;
        assert!(node.gw.live.unsettled(d.id));
        // And after the window it is refused again.
        let past = older_window(node.gw.config.reconnect_backoff_max_ms) + Duration::from_secs(1);
        node.gw.live.node_lock(d.id).lock().await.refused_older_at =
            Instant::now().checked_sub(past);
        let mut stream = open(&again).await.expect("connect");
        stream.send(hello()).await;
        is(stream.refused().await, Code::Unavailable, "unavailable");
        assert_eq!(older_lines(), 2, "one for each refusal");
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_previous_certificate_is_refused_on_an_older_connection_too() {
        let node = start_with(Limits::default(), &TIMED).await;
        let first = enrolled(&node).await;
        let s = aged(&node, &first).await;
        let daemon = channel(&node, &s).await;
        let _daemon = session(&daemon).await;
        renewed(&daemon, &s).await;
        let older = channel(&node, &s).await;
        let _newer = session(&channel(&node, &s).await).await;
        let mut stream = open(&older).await.expect("connect");
        stream.send(hello()).await;
        is(stream.refused().await, Code::Unavailable, "unavailable");
        not_disabled(&node).await;
        node.stop().await;
    }

    /// Neither the first use of the current certificate nor a marked session counts.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_first_use_and_a_connection_behind_a_marked_session_are_accepted() {
        let node = start_with(Limits::default(), &TIMED).await;
        let first = enrolled(&node).await;
        let s = aged(&node, &first).await;
        let daemon = channel(&node, &s).await;
        let _daemon = session(&daemon).await;
        let n = renewed(&daemon, &s).await;
        let used_first = channel(&node, &n).await;
        let between = channel(&node, &n).await;
        let _marked_later = session(&channel(&node, &s).await).await;
        let _first_use = session(&used_first).await;
        // The only newer connection is that of a marked session.
        let _between = session(&between).await;
        not_disabled(&node).await;
        node.stop().await;
    }

    /// The check hides the end of the first interval: nothing behind it is judged.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_leftover_behind_a_slow_check_disables_nothing() {
        let node = start_with(Limits::default(), &TIMED).await;
        let d = enrolled(&node).await;
        let mut old = session(&channel(&node, &d).await).await;
        let new = session(&channel(&node, &d).await).await;
        let table = node.db.sql().await;
        table
            .batch_execute("BEGIN; LOCK TABLE execution_node IN ACCESS EXCLUSIVE MODE")
            .await
            .expect("lock");
        node.gw.recheck(d.id);
        tokio::time::sleep(Duration::from_millis(300)).await;
        old.send(heartbeat(Some(capacity_of(9, 9)))).await;
        tokio::time::sleep(INTERVAL + Duration::from_secs(1)).await;
        table.batch_execute("ROLLBACK").await.expect("unlock");
        is(old.refused().await, Code::Aborted, "session_replaced");
        not_disabled(&node).await;
        let leftover = "SELECT count(*) FROM execution_node WHERE capacity_total = 9";
        assert_eq!(node.db.count(leftover).await, 0);
        new.send(heartbeat(Some(capacity_of(3, 0)))).await;
        stored(&node, 3).await;
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn after_a_quick_check_a_late_message_still_disables() {
        let node = start_with(Limits::default(), &TIMED).await;
        let d = enrolled(&node).await;
        let mut old = session(&channel(&node, &d).await).await;
        let _new = session(&channel(&node, &d).await).await;
        // One inside the first interval, one that starts after it.
        node.gw.recheck(d.id);
        tokio::time::sleep(INTERVAL + Duration::from_millis(500)).await;
        node.gw.recheck(d.id);
        tokio::time::sleep(Duration::from_millis(500)).await;
        old.send(heartbeat(None)).await;
        is(old.refused().await, Code::PermissionDenied, "node_disabled");
        disabled_by(&node, &d, "node.duplicate_session").await;
        node.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_budget_used_up_from_another_address_keeps_nobody_out() {
        let node = start_with(Limits::default(), &TIMED).await;
        let d = enrolled(&node).await;
        let elsewhere = address_key(Some("192.0.2.9".parse().unwrap()));
        let budget = &node.gw.live.budget;
        while budget.take(d.id, &d.serial, elsewhere, Instant::now()) {}
        let _stream = session(&channel(&node, &d).await).await;
        used_after(&node).await;
        let mut stream = open(&channel(&node, &d).await).await.expect("connect");
        stream.send(hello()).await;
        is(
            stream.refused().await,
            Code::PermissionDenied,
            "node_disabled",
        );
        count_is(&node, DISABLED, 1).await;
        node.stop().await;
    }

    /// Part D: ingest of the daemon streams (2.18).
    mod part_d {
        use std::collections::HashSet;

        use wb_proto::Message;

        use super::*;
        use crate::node_gateway::ingest::tests::{event, events, valid};

        /// Captures the lines of this thread. With one subscriber alive, `tracing` decides whether
        /// a line is wanted from the thread that reaches it first, which can be another test
        /// without one; a second subscriber that stays alive ends that.
        fn captured() -> (
            Capture,
            tracing::Dispatch,
            tracing::subscriber::DefaultGuard,
        ) {
            let logs = Capture::default();
            let second = tracing::Dispatch::new(Capture::default());
            let guard = tracing::subscriber::set_default(logs.clone());
            (logs, second, guard)
        }

        fn batch(events: Vec<pb::PlatformEvent>) -> pb::DaemonMessage {
            message(Daemon::EventBatch(pb::EventBatch { events }))
        }

        /// `n` events of `stream` from `from`, with claimed ids made here.
        fn of(stream: Uuid, from: u64, n: u64) -> pb::DaemonMessage {
            batch(events(stream, from, n))
        }

        fn declaring(boot: Uuid, streams: &[Uuid]) -> pb::DaemonMessage {
            let mut hello = hello_with("0.1.0", Vec::new());
            hello.boot_id = boot.to_string();
            hello.spool_streams = streams
                .iter()
                .map(|s| pb::StreamPosition {
                    stream_id: s.to_string(),
                    kind: pb::StreamKind::Daemon as i32,
                    last_seq: 0,
                })
                .collect();
            message(Daemon::Hello(hello))
        }

        async fn declared_session(channel: &Channel, boot: Uuid, streams: &[Uuid]) -> Peer {
            let mut peer = open(channel).await.expect("connect");
            peer.send(declaring(boot, streams)).await;
            peer.welcome().await;
            peer
        }

        async fn reply(peer: &mut Peer) -> Control {
            let next = peer.next().await.expect("an answer");
            next.and_then(|m| m.body).expect("a body")
        }

        async fn acked(peer: &mut Peer, stream: Uuid, seq: u64) {
            let want = Control::EventAck(pb::EventAck {
                stream_id: stream.to_string(),
                acked_seq: seq,
            });
            assert_eq!(reply(peer).await, want);
        }

        async fn rewound(peer: &mut Peer, stream: Uuid, from: u64) {
            let want = Control::StreamRewind(pb::StreamRewind {
                stream_id: stream.to_string(),
                from_seq: from,
            });
            assert_eq!(reply(peer).await, want);
        }

        /// The `retry_after_ms` of a `Rejected`.
        async fn rejected(peer: &mut Peer, stream: Uuid, seq: u64, reason: &str) -> Option<u64> {
            match reply(peer).await {
                Control::Rejected(r) => {
                    assert_eq!(
                        (r.stream_id, r.seq, r.reason.as_str()),
                        (stream.to_string(), seq, reason)
                    );
                    r.retry_after_ms
                }
                other => panic!("not rejected: {other:?}"),
            }
        }

        async fn flood_ends(peer: &mut Peer) {
            is(
                peer.refused().await,
                Code::ResourceExhausted,
                "quarantine_flood",
            );
        }

        fn rows(stream: Uuid) -> String {
            format!("SELECT count(*) FROM platform_event WHERE stream_id = '{stream}'")
        }

        fn streams(stream: Uuid, last_seq: u64) -> String {
            format!(
                "SELECT count(*) FROM event_stream
                 WHERE stream_id = '{stream}' AND kind = 'daemon' AND last_seq = {last_seq}"
            )
        }

        fn any_stream(stream: Uuid) -> String {
            format!("SELECT count(*) FROM event_stream WHERE stream_id = '{stream}'")
        }

        /// A daemon stream of `d` with `n` placeholders, made `age` minutes ago.
        async fn seed(node: &Node, d: &Node_, n: u64, age: u32) -> Uuid {
            let stream = Uuid::now_v7();
            let (id, org) = (d.id, d.org);
            node.db
                .run(&format!(
                    "WITH s AS (
                         INSERT INTO event_stream (stream_id, kind, organization_id, node_id,
                                                   last_seq, created_at)
                         VALUES ('{stream}', 'daemon', '{org}', '{id}', {n},
                                 now() - interval '{age} minutes')
                         RETURNING stream_id)
                     INSERT INTO platform_event (stream_id, seq, event_id, event_type,
                         schema_version, organization_id, node_id, source_type, source_id,
                         correlation_id, occurred_at, payload, disposition, recorded_at)
                     SELECT s.stream_id, g, gen_random_uuid(), 'UNKNOWN', 1, '{org}', '{id}',
                            'daemon', '{id}', gen_random_uuid(), now(), '{{}}'::jsonb,
                            'quarantined', now() - interval '{age} minutes'
                     FROM s, generate_series(1, {n}) g"
                ))
                .await;
            stream
        }

        /// `n` empty daemon streams of `d`.
        async fn seed_streams(node: &Node, d: &Node_, n: u32) {
            node.db
                .run(&format!(
                    "INSERT INTO event_stream (stream_id, kind, organization_id, node_id)
                     SELECT gen_random_uuid(), 'daemon', '{}', '{}' FROM generate_series(1, {n})",
                    d.org, d.id
                ))
                .await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_batch_is_stored_as_placeholders_and_acked_after_the_commit() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            let channel = channel(&node, &d).await;
            let boot = Uuid::now_v7();
            let mut peer = session_as(&channel, boot).await;
            assert_eq!(node.db.count(&any_stream(boot)).await, 0, "no row at Hello");

            let content = valid(d.id, boot, 1, "content.of.the.sender.example");
            let claimed = content.event_id.clone();
            let held = node.db.sql().await;
            held.batch_execute(&format!("BEGIN; {LOCK_AUDIT}"))
                .await
                .expect("lock");
            peer.send(batch(vec![content, event(boot, 2), event(boot, 3)]))
                .await;
            count_is(&node, WAITING, 1).await;
            let early = tokio::time::timeout(Duration::from_millis(500), peer.from.message()).await;
            assert!(early.is_err(), "no answer before the commit: {early:?}");
            held.batch_execute("COMMIT").await.expect("unlock");
            acked(&mut peer, boot, 3).await;

            let placeholder = format!(
                "{} AND disposition = 'quarantined' AND node_id = '{id}' AND organization_id = '{}'
                 AND source_type = 'daemon' AND source_id = '{id}' AND schema_version = 1
                 AND workspace_id IS NULL AND project_id IS NULL AND workflow_run_id IS NULL
                 AND task_id IS NULL AND execution_id IS NULL AND worker_id IS NULL
                 AND fence IS NULL AND causation_id IS NULL AND event_id::text <> payload->>'claimedEventId'
                 AND (payload->>'bytes')::int > 0 AND length(payload->>'sha256') = 64",
                rows(boot),
                d.org,
                id = d.id,
            );
            assert_eq!(node.db.count(&placeholder).await, 3);
            let first = format!(
                "{} AND seq = 1 AND event_type = 'EXECUTION_PROGRESS'
                 AND payload->>'eventType' = 'EXECUTION_PROGRESS'
                 AND payload->>'reason' = 'not_dispatched' AND payload->>'claimedEventId' = '{claimed}'",
                rows(boot)
            );
            assert_eq!(node.db.count(&first).await, 1);
            let second = format!(
                "{} AND seq = 2 AND event_type = 'UNKNOWN' AND payload->>'reason' = 'invalid'",
                rows(boot)
            );
            assert_eq!(node.db.count(&second).await, 1);
            assert_eq!(node.db.count(&streams(boot, 3)).await, 1);
            let leaked = "SELECT (SELECT count(*) FROM platform_event p
                                  WHERE p::text LIKE '%content.of.the%')
                               + (SELECT count(*) FROM audit_record a
                                  WHERE a::text LIKE '%content.of.the%')";
            assert_eq!(node.db.count(leaked).await, 0);

            // The record of the first batch of the window; the second batch writes none.
            peer.send(of(boot, 4, 1)).await;
            acked(&mut peer, boot, 4).await;
            let record = format!(
                "{} AND organization_id = '{}' AND actor_type = 'node' AND outcome = 'denied'
                 AND target_id = '{}' AND client_ip IS NOT NULL AND details->>'count' = '3'
                 AND details->>'reason' = 'invalid' AND details->>'certSerial' = '{}'",
                audits("event.quarantined"),
                d.org,
                d.id,
                d.serial
            );
            assert_eq!(node.db.count(&record).await, 1);
            assert_eq!(node.db.count(&audits("event.quarantined")).await, 1);
            node.stop().await;
        }

        /// 8D-04, and the integrity record of a different event under a stored number.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_batch_sent_again_adds_no_row_and_another_event_id_is_audited() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            let channel = channel(&node, &d).await;
            let boot = Uuid::now_v7();
            let mut peer = session_as(&channel, boot).await;
            let first = events(boot, 1, 3);
            let mut upper = first.clone();
            for e in &mut upper {
                e.stream_id = e.stream_id.to_uppercase();
            }
            // The answer holds the parsed id, never the received text.
            peer.send(batch(upper)).await;
            acked(&mut peer, boot, 3).await;
            peer.send(batch(first.clone())).await;
            acked(&mut peer, boot, 3).await;
            assert_eq!(node.db.count(&rows(boot)).await, 3);
            assert_eq!(node.db.count(&audits("event.integrity")).await, 0);

            // Overlapping: 2 and 3 are stored, 4 is new.
            let mut overlap = first[1..].to_vec();
            overlap.push(event(boot, 4));
            peer.send(batch(overlap)).await;
            acked(&mut peer, boot, 4).await;
            assert_eq!(node.db.count(&rows(boot)).await, 4);
            assert_eq!(node.db.count(&audits("event.integrity")).await, 0);

            // Numbers 2 and 3 under other event ids: acknowledged, not stored, audited.
            peer.send(of(boot, 2, 2)).await;
            acked(&mut peer, boot, 4).await;
            assert_eq!(node.db.count(&rows(boot)).await, 4);
            let record = format!(
                "{} AND details->>'count' = '2' AND details->>'certSerial' = '{}'
                 AND client_ip IS NOT NULL",
                audits("event.integrity"),
                d.serial
            );
            assert_eq!(node.db.count(&record).await, 1);
            node.stop().await;
        }

        /// 8D-05.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_gap_asks_for_the_next_number_and_stores_nothing() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            let channel = channel(&node, &d).await;
            let boot = Uuid::now_v7();
            let mut peer = session_as(&channel, boot).await;
            peer.send(of(boot, 5, 1)).await;
            rewound(&mut peer, boot, 1).await;
            assert_eq!(
                node.db.count(&any_stream(boot)).await,
                0,
                "no row for a gap on a new stream"
            );
            peer.send(of(boot, 1, 2)).await;
            acked(&mut peer, boot, 2).await;
            peer.send(of(boot, 4, 2)).await;
            rewound(&mut peer, boot, 3).await;
            assert_eq!(node.db.count(&rows(boot)).await, 2);
            assert_eq!(node.db.count(&streams(boot, 2)).await, 1);
            node.stop().await;
        }

        /// 8D-06.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn another_node_cannot_touch_a_stream() {
            let node = start_with(Limits::default(), &SLOW).await;
            let a = enrolled(&node).await;
            let b = enrolled(&node).await;
            let (of_a, of_b) = (channel(&node, &a).await, channel(&node, &b).await);
            let boot_a = Uuid::now_v7();
            let mut peer_a = session_as(&of_a, boot_a).await;
            peer_a.send(of(boot_a, 1, 2)).await;
            acked(&mut peer_a, boot_a, 2).await;

            // B names it as its own boot id.
            let mut intruder = open(&of_b).await.expect("connect");
            intruder.send(hello_of(boot_a)).await;
            is(
                intruder.refused().await,
                Code::InvalidArgument,
                "protocol_violation",
            );
            let record = format!(
                "{} AND target_id = '{}' AND details->>'reason' = 'boot_id_taken'",
                audits("event.stream_owner"),
                b.id
            );
            assert_eq!(node.db.count(&record).await, 1);

            // B declares it, then sends on it and on a stream it did not declare.
            let undeclared = Uuid::now_v7();
            let fresh = channel(&node, &b).await;
            let mut peer_b = declared_session(&fresh, Uuid::now_v7(), &[boot_a]).await;
            peer_b.send(of(boot_a, 3, 1)).await;
            assert_eq!(rejected(&mut peer_b, boot_a, 3, "stream_owner").await, None);
            peer_b.send(of(undeclared, 1, 1)).await;
            rejected(&mut peer_b, undeclared, 1, "stream_owner").await;
            assert_eq!(node.db.count(&any_stream(undeclared)).await, 0);
            // The stream of a node is no daemon stream.
            peer_b.send(of(a.id, 1, 1)).await;
            rejected(&mut peer_b, a.id, 1, "stream_owner").await;

            assert_eq!(node.db.count(&rows(boot_a)).await, 2);
            assert_eq!(node.db.count(&streams(boot_a, 2)).await, 1);
            let owned = format!(
                "SELECT count(*) FROM event_stream WHERE stream_id = '{boot_a}' AND node_id = '{}'",
                a.id
            );
            assert_eq!(node.db.count(&owned).await, 1);
            // The session goes on.
            peer_b.send(heartbeat(Some(capacity_of(7, 0)))).await;
            let beat = format!(
                "SELECT count(*) FROM execution_node WHERE id = '{}' AND capacity_total = 7",
                b.id
            );
            count_is(&node, &beat, 1).await;

            // The boot id of another node that has no event yet is taken too.
            let c = enrolled(&node).await;
            let boot_c = Uuid::now_v7();
            let of_c = channel(&node, &c).await;
            let _c = session_as(&of_c, boot_c).await;
            let again = channel(&node, &b).await;
            let mut intruder = open(&again).await.expect("connect");
            intruder.send(hello_of(boot_c)).await;
            is(
                intruder.refused().await,
                Code::InvalidArgument,
                "protocol_violation",
            );
            // Declared, it still gets no row: C has said `Hello` with it.
            let again = channel(&node, &b).await;
            let mut peer_b = declared_session(&again, Uuid::now_v7(), &[boot_c]).await;
            peer_b.send(of(boot_c, 1, 1)).await;
            rejected(&mut peer_b, boot_c, 1, "stream_owner").await;
            assert_eq!(node.db.count(&any_stream(boot_c)).await, 0);
            node.stop().await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_batch_or_a_hello_that_breaks_the_form_is_a_violation() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            let boot = Uuid::now_v7();
            let mut nameless = event(boot, 1);
            nameless.stream_id = "not-a-uuid".to_owned();
            let cases = [
                events(boot, 1, 501),
                Vec::new(),
                vec![event(boot, 1), event(Uuid::now_v7(), 2)],
                vec![event(boot, 1), event(boot, 3)],
                vec![event(boot, 0)],
                vec![event(boot, i64::MAX as u64 + 1)],
                vec![nameless],
            ];
            for case in cases {
                let mut peer = session_as(&channel(&node, &d).await, boot).await;
                peer.send(batch(case)).await;
                is(
                    peer.refused().await,
                    Code::InvalidArgument,
                    "protocol_violation",
                );
            }
            assert_eq!(node.db.count(&any_stream(boot)).await, 0);

            // `Hello.spool_streams`: too many, and no UUID.
            let many: Vec<_> = (0..1001).map(|_| Uuid::now_v7()).collect();
            let mut not_uuid = declaring(boot, &[boot]);
            let Some(Daemon::Hello(hello)) = &mut not_uuid.body else {
                unreachable!()
            };
            hello.spool_streams[0].stream_id = "x".to_owned();
            for bad in [declaring(boot, &many), not_uuid.clone()] {
                let mut peer = open(&channel(&node, &d).await).await.expect("connect");
                peer.send(bad).await;
                is(
                    peer.refused().await,
                    Code::InvalidArgument,
                    "protocol_violation",
                );
            }
            // 1,000 are taken, and an entry of another kind is ignored.
            let mut other_kind = not_uuid;
            let Some(Daemon::Hello(hello)) = &mut other_kind.body else {
                unreachable!()
            };
            hello.spool_streams[0].kind = pb::StreamKind::Worker as i32;
            for good in [declaring(boot, &many[..1000]), other_kind] {
                let mut peer = open(&channel(&node, &d).await).await.expect("connect");
                peer.send(good).await;
                peer.welcome().await;
            }
            node.stop().await;
        }

        /// The message cap: one event of 65,536 bytes and its 8 bytes of wrappers.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn one_event_of_64_kib_passes_and_a_byte_more_does_not() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            let channel = channel(&node, &d).await;
            let boot = Uuid::now_v7();
            let sized = |seq, bytes: usize| {
                let mut e = event(boot, seq);
                e.correlation_id = "c".repeat(bytes - e.encoded_len() - 8);
                let short = bytes - e.encoded_len();
                e.correlation_id.push_str(&"c".repeat(short));
                assert_eq!(e.encoded_len(), bytes);
                batch(vec![e])
            };
            assert_eq!(sized(1, 65_536).encoded_len(), 65_544);
            let mut peer = session_as(&channel, boot).await;
            peer.send(sized(1, 65_536)).await;
            acked(&mut peer, boot, 1).await;
            assert_eq!(sized(2, 65_537).encoded_len(), 65_545);
            peer.send(sized(2, 65_537)).await;
            is(
                peer.refused().await,
                Code::InvalidArgument,
                "protocol_violation",
            );
            assert_eq!(node.db.count(&rows(boot)).await, 1);
            node.stop().await;
        }

        #[test]
        fn idle_batches_are_counted_per_node_up_to_1200_a_minute() {
            let live = Live::new(60_000);
            let (one, two) = (Uuid::now_v7(), Uuid::now_v7());
            for _ in 0..1200 {
                assert!(live.idle_batch(one));
            }
            assert!(!live.idle_batch(one), "the 1,201st");
            assert!(live.idle_batch(two), "another node");
        }

        /// A batch is not in the budget of the session (22 a minute here). A batch that stores
        /// nothing new counts for the node, over its sessions.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn batches_without_a_new_event_are_limited_per_node_not_per_session() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            let boot = Uuid::now_v7();
            let mut peer = session_as(&channel(&node, &d).await, boot).await;
            for seq in 1..=30 {
                peer.send(of(boot, seq, 1)).await;
                acked(&mut peer, boot, seq).await;
            }
            // All but two of the minute of this node.
            for _ in 0..1198 {
                assert!(node.gw.live.idle_batch(d.id));
            }
            let again = events(boot, 1, 1);
            peer.send(batch(again.clone())).await;
            acked(&mut peer, boot, 30).await;
            drop(peer);

            let mut peer = session_as(&channel(&node, &d).await, boot).await;
            peer.send(batch(again.clone())).await;
            acked(&mut peer, boot, 30).await;
            // Still a new event: not counted.
            peer.send(of(boot, 31, 1)).await;
            acked(&mut peer, boot, 31).await;
            peer.send(batch(again)).await;
            acked(&mut peer, boot, 31).await;
            is(peer.refused().await, Code::Unavailable, "unavailable");
            node.stop().await;
        }

        #[tokio::test]
        async fn a_client_that_does_not_read_its_answers_is_ended() {
            let (logs, _second, _log) = captured();
            let one_per_address = Limits {
                per_address: 1,
                ..Limits::default()
            };
            let node = start_with(one_per_address, &SLOW).await;
            let d = enrolled(&node).await;
            // A client with a window of 1 KiB, so that a few answers that it does not read fill it.
            // It has a runtime of its own: dropping that is what closes its connection.
            let tls = tonic::transport::ClientTlsConfig::new()
                .ca_certificate(tonic::transport::Certificate::from_pem(node.gw.ca.pem()))
                .identity(tonic::transport::Identity::from_pem(&d.cert, &d.key));
            let narrow =
                tonic::transport::Endpoint::from_shared(format!("https://127.0.0.1:{}", node.port))
                    .expect("url")
                    .tls_config(tls)
                    .expect("tls")
                    .initial_stream_window_size(1024);
            let client = tokio::runtime::Runtime::new().expect("runtime");
            client.spawn(async move {
                // The connection of the enrollment can still hold the one place.
                let narrow = loop {
                    match narrow.connect().await {
                        Ok(channel) => break channel,
                        Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                    }
                };
                let peer = session_as(&narrow, Uuid::now_v7()).await;
                let foreign = batch(events(Uuid::now_v7(), 1, 1));
                let Peer { to, from: _unread } = peer;
                while to.send(foreign.clone()).await.is_ok() {}
                std::future::pending::<()>().await;
            });
            let ended = || {
                logs.of_kind("node_session_ended").len() == 1
                    && logs
                        .of_kind("node_session_refused")
                        .iter()
                        .any(|e| e.iter().any(|(k, v)| k == "cause" && v == "not_reading"))
            };
            until("ended for not reading", || async { ended() }).await;
            // The one place of the address is free again, while the client is still there.
            until("the place is given back", || async {
                let identity = Some((d.cert.as_str(), d.key.as_str()));
                node.try_channel(identity).await.is_some()
            })
            .await;
            client.shutdown_background();
            node.stop().await;
        }

        /// 2.18 (e).
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn ingest_never_takes_more_than_its_places() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            let other = enrolled(&node).await;
            let boot = Uuid::now_v7();
            let mut peer = session_as(&channel(&node, &d).await, boot).await;
            let beating = session(&channel(&node, &other).await).await;
            let places = node.gw.live.ingest_places.clone();
            let held = places.clone().acquire_many_owned(4).await.expect("places");
            assert_eq!(places.available_permits(), 0, "there are 4");
            // All connections of the pool but one.
            let mut taken = Vec::new();
            for _ in 0..7 {
                taken.push(node.db.app.client().await.expect("connection"));
            }
            peer.send(of(boot, 1, 1)).await;
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert_eq!(node.db.count(&rows(boot)).await, 0);
            // The last connection is free: the batch that waits holds none.
            beating.send(heartbeat(Some(capacity_of(7, 0)))).await;
            let beat = format!(
                "SELECT count(*) FROM execution_node WHERE id = '{}' AND capacity_total = 7",
                other.id
            );
            count_is(&node, &beat, 1).await;
            drop(held);
            acked(&mut peer, boot, 1).await;
            drop(taken);
            node.stop().await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_wait_for_a_place_ends_with_a_stop_a_gone_client_or_a_newer_session() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            let boot = Uuid::now_v7();
            let _held = node
                .gw
                .live
                .ingest_places
                .clone()
                .acquire_many_owned(4)
                .await
                .expect("places");
            let ended = |n| open_streams(&node, n);

            let mut old = session_as(&channel(&node, &d).await, boot).await;
            old.send(of(boot, 1, 1)).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            // The same process again: the old session is ended while it waits.
            let new = session_as(&channel(&node, &d).await, boot).await;
            is(old.refused().await, Code::Aborted, "session_replaced");

            new.send(of(boot, 1, 1)).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(ended(1));
            let began = Instant::now();
            drop(new);
            until("the gone client", || async { ended(0) }).await;
            assert!(
                began.elapsed() < Duration::from_secs(5),
                "not by the limit of 20 s"
            );

            let mut peer = session_as(&channel(&node, &d).await, boot).await;
            peer.send(of(boot, 1, 1)).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            let began = Instant::now();
            node.gw.live.stop();
            is(peer.refused().await, Code::Unavailable, "unavailable");
            assert!(began.elapsed() < Duration::from_secs(5), "at once");
            assert_eq!(node.db.count(&rows(boot)).await, 0);
            node.stop().await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_batch_that_is_cut_before_the_commit_is_stored_by_the_next_one() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            let boot = Uuid::now_v7();
            let sent = events(boot, 1, 3);
            let peer = session_as(&channel(&node, &d).await, boot).await;
            let held = node.db.sql().await;
            held.batch_execute(&format!("BEGIN; {LOCK_AUDIT}"))
                .await
                .expect("lock");
            peer.send(batch(sent.clone())).await;
            count_is(&node, WAITING, 1).await;
            drop(peer);
            until("cut", || async { open_streams(&node, 0) }).await;
            held.batch_execute("COMMIT").await.expect("unlock");
            count_is(&node, WAITING, 0).await;
            assert_eq!(node.db.count(&rows(boot)).await, 0, "rolled back");
            assert_eq!(node.db.count(&any_stream(boot)).await, 0);

            let mut peer = session_as(&channel(&node, &d).await, boot).await;
            peer.send(batch(sent)).await;
            acked(&mut peer, boot, 3).await;
            assert_eq!(node.db.count(&rows(boot)).await, 3);
            // The window of the record was given back by the cut transaction.
            assert_eq!(node.db.count(&audits("event.quarantined")).await, 1);
            node.stop().await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_reconnect_during_a_batch_stores_it_once() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            let boot = Uuid::now_v7();
            let sent = events(boot, 1, 3);
            let old = session_as(&channel(&node, &d).await, boot).await;
            let held = node.db.sql().await;
            held.batch_execute(&format!("BEGIN; {LOCK_AUDIT}"))
                .await
                .expect("lock");
            old.send(batch(sent.clone())).await;
            count_is(&node, WAITING, 1).await;
            let mut new = open(&channel(&node, &d).await).await.expect("connect");
            new.send(hello_of(boot)).await;
            count_is(&node, WAITING, 2).await;
            held.batch_execute("COMMIT").await.expect("unlock");
            new.welcome().await;
            new.send(batch(sent)).await;
            acked(&mut new, boot, 3).await;
            assert_eq!(node.db.count(&rows(boot)).await, 3);
            assert_eq!(node.db.count(&audits("event.integrity")).await, 0);
            node.stop().await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_disable_during_a_batch_ends_the_session_and_leaves_no_half_batch() {
            let node = start_with(Limits::default(), &SLOW).await;
            for batch_first in [true, false] {
                let (org, caller) = node.db.org_and_user("viewer", false).await;
                let secret = node.token(&caller, org, NodeKind::Personal, None).await;
                let (key, answer) = enroll(&node, &secret).await.expect("enrolled");
                let id: Uuid = answer.node_id.parse().expect("node id");
                let daemon = node
                    .channel(Some((&answer.client_certificate_pem, &key.serialize_pem())))
                    .await;
                let boot = Uuid::now_v7();
                let mut peer = session_as(&daemon, boot).await;
                let disable =
                    || crate::node_gateway::admin::disable(node.gw.clone(), caller, id, true);
                let held = node.db.sql().await;
                let task = if batch_first {
                    // The batch holds the row and waits to commit.
                    held.batch_execute(&format!("BEGIN; {LOCK_AUDIT}"))
                        .await
                        .expect("lock");
                    peer.send(of(boot, 1, 3)).await;
                    count_is(&node, WAITING, 1).await;
                    let task = tokio::spawn(disable());
                    count_is(&node, WAITING, 2).await;
                    task
                } else {
                    // The disable waits for the row in front of the batch.
                    held.batch_execute(LOCK_ROW).await.expect("lock");
                    let task = tokio::spawn(disable());
                    count_is(&node, WAITING, 1).await;
                    peer.send(of(boot, 1, 3)).await;
                    count_is(&node, WAITING, 2).await;
                    task
                };
                held.batch_execute("COMMIT").await.expect("unlock");
                task.await.expect("task").expect("disabled");
                if batch_first {
                    acked(&mut peer, boot, 3).await;
                }
                is(
                    peer.refused().await,
                    Code::PermissionDenied,
                    "node_disabled",
                );
                let whole = if batch_first { 3 } else { 0 };
                assert_eq!(node.db.count(&rows(boot)).await, whole);
                assert_eq!(
                    node.db.count(&any_stream(boot)).await,
                    i64::from(batch_first)
                );
            }
            node.stop().await;
        }

        /// 2.17 point 3: a mark by another process drops the batch, also while it waits for a place.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_mark_by_another_process_drops_the_batch_without_an_answer() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            let boot = Uuid::now_v7();
            let mut old = session_as(&channel(&node, &d).await, boot).await;
            let places = node.gw.live.ingest_places.clone();
            let held = places.acquire_many_owned(4).await.expect("places");
            old.send(of(boot, 1, 3)).await;
            // Behind the batch, unread.
            old.send(heartbeat(Some(capacity_of(9, 9)))).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            let _new = session_as(&channel(&node, &d).await, Uuid::now_v7()).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            drop(held);
            let answered = tokio::time::timeout(Duration::from_secs(1), old.from.message()).await;
            assert!(answered.is_err(), "no answer: {answered:?}");
            assert_eq!(node.db.count(&rows(boot)).await, 0);
            let beat = format!(
                "SELECT count(*) FROM execution_node WHERE id = '{}' AND capacity_total = 9",
                d.id
            );
            assert_eq!(
                node.db.count(&beat).await,
                0,
                "the early heartbeat is dropped"
            );
            assert_eq!(node.db.count(&audits("node.duplicate_session")).await, 0);
            node.stop().await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_batch_past_the_limit_stores_nothing_and_takes_no_place() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            let boot = Uuid::now_v7();
            let mut peer = session_as(&channel(&node, &d).await, boot).await;
            let places = node.gw.live.ingest_places.clone();
            let held = places.clone().acquire_many_owned(4).await.expect("places");
            node.gw.live.task_limit_ms.store(500, Ordering::Relaxed);
            peer.send(of(boot, 1, 3)).await;
            is(peer.refused().await, Code::Unavailable, "unavailable");
            drop(held);
            // The waiter that was dropped takes none of them.
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(places.available_permits(), 4);
            assert_eq!(node.db.count(&rows(boot)).await, 0);
            node.stop().await;
        }

        /// A record whose transaction did not commit is written by the next one.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_batch_whose_commit_fails_gives_its_audit_slots_back() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            let boot = Uuid::now_v7();
            let sent = events(boot, 1, 2);
            node.db
                .run(
                    "CREATE FUNCTION no_commit() RETURNS trigger LANGUAGE plpgsql
                     AS $$ BEGIN RAISE EXCEPTION 'no commit'; END $$",
                )
                .await;
            node.db
                .run(
                    "CREATE CONSTRAINT TRIGGER no_commit AFTER INSERT ON platform_event
                     DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
                     WHEN (NEW.disposition = 'quarantined') EXECUTE FUNCTION no_commit()",
                )
                .await;
            let mut peer = session_as(&channel(&node, &d).await, boot).await;
            peer.send(batch(sent.clone())).await;
            is(peer.refused().await, Code::Unavailable, "unavailable");
            assert_eq!(node.db.count(&rows(boot)).await, 0);
            assert_eq!(node.db.count(&audits("event.quarantined")).await, 0);
            node.db
                .run("DROP TRIGGER no_commit ON platform_event")
                .await;

            let mut peer = session_as(&channel(&node, &d).await, boot).await;
            peer.send(batch(sent)).await;
            acked(&mut peer, boot, 2).await;
            assert_eq!(node.db.count(&audits("event.quarantined")).await, 1);
            node.stop().await;
        }

        /// The stream quota says nothing at `Hello` today: a second process is let in while a
        /// session is open, and the copy is still found.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_full_stream_window_lets_a_second_process_in_and_the_copy_is_found() {
            let node = start_with(Limits::default(), &TIMED).await;
            let d = enrolled(&node).await;
            let mut first = session(&channel(&node, &d).await).await;
            seed_streams(&node, &d, 20).await;
            let boot = Uuid::now_v7();
            let mut second = session_as(&channel(&node, &d).await, boot).await;
            assert_eq!(node.db.count(&any_stream(boot)).await, 0, "no row");
            tokio::time::sleep(INTERVAL + Duration::from_millis(500)).await;
            second.send(heartbeat(None)).await;
            first.send(heartbeat(None)).await;
            is(
                first.refused().await,
                Code::PermissionDenied,
                "node_disabled",
            );
            is(
                second.refused().await,
                Code::PermissionDenied,
                "node_disabled",
            );
            assert_eq!(node.db.count(&audits("node.duplicate_session")).await, 1);
            node.stop().await;
        }

        /// Today, until the PM decides on a check at `Hello`: let in, refused at the batch.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_new_boot_id_in_a_full_stream_window_is_refused_at_its_batch() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            seed_streams(&node, &d, 20).await;
            let boot = Uuid::now_v7();
            let mut peer = session_as(&channel(&node, &d).await, boot).await;
            peer.send(of(boot, 1, 1)).await;
            rejected(&mut peer, boot, 1, "stream_quota").await;
            assert_eq!(node.db.count(&any_stream(boot)).await, 0);
            node.stop().await;
        }

        /// 2.18 (f).
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn two_nodes_that_claim_one_new_stream_get_one_row_and_one_stream_owner() {
            let node = start_with(Limits::default(), &SLOW).await;
            let a = enrolled(&node).await;
            let b = enrolled(&node).await;
            let stream = Uuid::now_v7();
            let of_a = channel(&node, &a).await;
            let of_b = channel(&node, &b).await;
            let mut first = declared_session(&of_a, Uuid::now_v7(), &[stream]).await;
            let mut second = declared_session(&of_b, Uuid::now_v7(), &[stream]).await;
            // The first has made the row and waits to commit; the second waits for that row.
            let held = node.db.sql().await;
            held.batch_execute(&format!("BEGIN; {LOCK_AUDIT}"))
                .await
                .expect("lock");
            first.send(of(stream, 1, 2)).await;
            count_is(&node, WAITING, 1).await;
            second.send(of(stream, 1, 2)).await;
            count_is(&node, WAITING, 2).await;
            held.batch_execute("COMMIT").await.expect("unlock");
            acked(&mut first, stream, 2).await;
            rejected(&mut second, stream, 1, "stream_owner").await;
            assert_eq!(node.db.count(&rows(stream)).await, 2);
            let owned = format!("{} AND node_id = '{}'", any_stream(stream), a.id);
            assert_eq!(node.db.count(&owned).await, 1);
            node.stop().await;
        }

        /// The store path itself, without the session layer that lets only one session of a node
        /// work at a time.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn two_transactions_of_one_node_on_one_stream_store_each_number_once() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            let stream = Uuid::now_v7();
            let identity = NodeIdentity {
                node_id: d.id,
                serial: d.serial.clone(),
                not_before: time::OffsetDateTime::now_utc(),
                not_after: time::OffsetDateTime::now_utc() + time::Duration::days(1),
            };
            let conn = NodeConnInfo::new(None);
            let named = ingest::Streams {
                own: stream,
                declared: HashSet::new(),
            };
            let one = events(stream, 1, 500);
            let store = || {
                let batch = ingest::read(
                    pb::EventBatch {
                        events: one.clone(),
                    },
                    d.id,
                );
                ingest::store(&node.gw, &identity, &conn, &named, batch.expect("form"))
            };
            let (a, b) = tokio::join!(store(), store());
            let (a, b) = (a.expect("stored"), b.expect("stored"));
            let all = pb::ControlMessage {
                body: Some(Control::EventAck(pb::EventAck {
                    stream_id: stream.to_string(),
                    acked_seq: 500,
                })),
            };
            assert_eq!([&a.reply, &b.reply], [&Some(all.clone()), &Some(all)]);
            let mut stored = [a.stored, b.stored];
            stored.sort_unstable();
            assert_eq!(stored, [0, 500]);
            assert_eq!(node.db.count(&rows(stream)).await, 500);
            assert_eq!(node.db.count(&streams(stream, 500)).await, 1);
            assert_eq!(node.db.count(&audits("event.integrity")).await, 0);
            node.stop().await;
        }

        /// 8D-10.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_batch_that_fills_the_hour_is_acked_and_ends_the_session() {
            let node = start_with(Limits::default(), &SLOW).await;
            // Exactly to 1,000: acknowledged whole. Placeholders older than an hour do not count.
            let d = enrolled(&node).await;
            seed(&node, &d, 1000, 61).await;
            let boot = Uuid::now_v7();
            let mut peer = session_as(&channel(&node, &d).await, boot).await;
            seed(&node, &d, 998, 59).await;
            peer.send(of(boot, 1, 2)).await;
            acked(&mut peer, boot, 2).await;
            flood_ends(&mut peer).await;
            let record = format!(
                "{} AND target_id = '{}' AND client_ip IS NOT NULL AND details->>'count' = '1000'
                 AND details->>'certSerial' = '{}'",
                audits("node.quarantine_flood"),
                d.id,
                d.serial
            );
            assert_eq!(node.db.count(&record).await, 1);

            // Across 1,000: stored and acknowledged up to the limit. `_open` stays for what follows.
            let d = enrolled(&node).await;
            let _open = session(&channel(&node, &d).await).await;
            let boot = Uuid::now_v7();
            let mut peer = session_as(&channel(&node, &d).await, boot).await;
            let old = seed(&node, &d, 999, 1).await;
            peer.send(of(boot, 1, 3)).await;
            acked(&mut peer, boot, 1).await;
            flood_ends(&mut peer).await;
            assert_eq!(node.db.count(&rows(boot)).await, 1);
            assert_eq!(node.db.count(&streams(boot, 1)).await, 1);

            // A full hour and an open session: nothing of a new stream is stored, no row, no ack.
            // A batch of stored numbers is acknowledged first.
            let other = Uuid::now_v7();
            let daemon = channel(&node, &d).await;
            let mut peer = session_as(&daemon, other).await;
            peer.send(of(other, 1, 1)).await;
            flood_ends(&mut peer).await;
            assert_eq!(node.db.count(&any_stream(other)).await, 0);
            // The connection closes: a second `Connect` on the channel is the first of a new one.
            tokio::time::sleep(Duration::from_millis(1500)).await;
            drop(open(&daemon).await.expect("a new connection"));
            let mut peer = session_as(&channel(&node, &d).await, boot).await;
            peer.send(of(boot, 1, 1)).await;
            acked(&mut peer, boot, 1).await;
            flood_ends(&mut peer).await;
            assert_eq!(node.db.count(&rows(old)).await, 999);
            // Three floods of this node in the window, one record.
            let records = format!(
                "{} AND target_id = '{}'",
                audits("node.quarantine_flood"),
                d.id
            );
            assert_eq!(node.db.count(&records).await, 1);
            node.stop().await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_full_hour_refuses_a_hello_only_while_no_session_is_open() {
            let node = start_with(Limits::default(), &TIMED).await;
            let d = enrolled(&node).await;
            seed(&node, &d, 1000, 1).await;
            let daemon = channel(&node, &d).await;
            let mut peer = open(&daemon).await.expect("connect");
            peer.send(hello()).await;
            flood_ends(&mut peer).await;
            assert_eq!(node.db.count(&audits("node.quarantine_flood")).await, 0);
            let stored = format!(
                "SELECT count(*) FROM execution_node WHERE id = '{}' AND last_boot_id IS NOT NULL",
                d.id
            );
            assert_eq!(node.db.count(&stored).await, 0, "nothing stored");
            // The connection is closed: a second `Connect` on the channel is the first of a new one.
            tokio::time::sleep(Duration::from_millis(1500)).await;
            drop(open(&daemon).await.expect("a new connection"));

            // With an open session a second process is let in, and the copy is still found.
            let d = enrolled(&node).await;
            let thief = channel(&node, &d).await;
            let first = session(&thief).await;
            seed(&node, &d, 1000, 1).await;
            let boot = Uuid::now_v7();
            let mut second = session_as(&channel(&node, &d).await, boot).await;
            assert_eq!(node.db.count(&any_stream(boot)).await, 0, "no row");
            tokio::time::sleep(INTERVAL + Duration::from_millis(500)).await;
            second.send(heartbeat(None)).await;
            first.send(heartbeat(None)).await;
            is(
                second.refused().await,
                Code::PermissionDenied,
                "node_disabled",
            );
            assert_eq!(node.db.count(&audits("node.duplicate_session")).await, 1);
            node.stop().await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_flooded_node_is_still_disabled_by_a_reused_certificate() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            seed(&node, &d, 1000, 1).await;
            used_after(&node).await;
            let mut peer = open(&channel(&node, &d).await).await.expect("connect");
            peer.send(hello()).await;
            is(
                peer.refused().await,
                Code::PermissionDenied,
                "node_disabled",
            );
            assert_eq!(node.db.count(&audits("node.cert_reuse")).await, 1);
            node.stop().await;
        }

        /// 8D-11, at the batch.
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_stream_quota_rejects_a_batch_and_keeps_the_other_streams_going() {
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            seed_streams(&node, &d, 19).await;
            let (boot, old) = (Uuid::now_v7(), Uuid::now_v7());
            let daemon = channel(&node, &d).await;
            let mut peer = declared_session(&daemon, boot, &[old]).await;
            peer.send(of(boot, 1, 1)).await;
            acked(&mut peer, boot, 1).await;
            peer.send(of(old, 1, 1)).await;
            let retry = rejected(&mut peer, old, 1, "stream_quota").await;
            assert!(retry.is_some_and(|ms| (1..=3_600_000).contains(&ms)));
            assert_eq!(node.db.count(&any_stream(old)).await, 0);
            peer.send(of(boot, 2, 1)).await;
            acked(&mut peer, boot, 2).await;
            drop(peer);
            // The same process is let in again.
            let mut peer = declared_session(&channel(&node, &d).await, boot, &[old]).await;
            peer.send(of(boot, 3, 1)).await;
            acked(&mut peer, boot, 3).await;
            // A stream that leaves the window frees its place.
            node.db
                .run(&format!(
                    "UPDATE event_stream SET created_at = now() - interval '61 minutes'
                     WHERE stream_id = '{boot}'"
                ))
                .await;
            peer.send(of(old, 1, 1)).await;
            acked(&mut peer, old, 1).await;
            node.stop().await;
        }

        /// The boot id is in `stream_id` and `last_boot_id` only.
        #[tokio::test]
        async fn no_boot_id_reaches_a_log_a_payload_or_an_audit_record() {
            let (logs, _second, _log) = captured();
            let node = start_with(Limits::default(), &SLOW).await;
            let d = enrolled(&node).await;
            let b = enrolled(&node).await;
            let (boot, old) = (Uuid::now_v7(), Uuid::now_v7());
            let daemon = channel(&node, &d).await;
            let mut peer = declared_session(&daemon, boot, &[old]).await;
            seed(&node, &d, 997, 1).await;
            peer.send(of(boot, 1, 1)).await;
            acked(&mut peer, boot, 1).await;
            peer.send(of(boot, 1, 1)).await;
            acked(&mut peer, boot, 1).await;
            let mut other =
                declared_session(&channel(&node, &b).await, Uuid::now_v7(), &[boot]).await;
            other.send(of(boot, 2, 1)).await;
            rejected(&mut other, boot, 2, "stream_owner").await;
            let again = channel(&node, &b).await;
            let mut intruder = open(&again).await.expect("connect");
            intruder.send(hello_of(boot)).await;
            is(
                intruder.refused().await,
                Code::InvalidArgument,
                "protocol_violation",
            );
            peer.send(of(old, 1, 5)).await;
            acked(&mut peer, old, 2).await;
            flood_ends(&mut peer).await;

            for action in [
                "event.quarantined",
                "event.integrity",
                "event.stream_owner",
                "node.quarantine_flood",
            ] {
                assert!(node.db.count(&audits(action)).await >= 1, "{action}");
            }
            // The capture works: else the assertions below would prove nothing.
            assert!(!logs.of_kind("node_session_started").is_empty());
            assert!(!logs.of_kind("node_session_refused").is_empty());
            let logged = format!("{:?}", logs.0.lock().expect("lines"));
            for id in [boot, old] {
                let id = id.to_string();
                assert!(!logged.contains(&id), "a log line holds a stream id");
                let found = format!(
                    "SELECT (SELECT count(*) FROM audit_record a WHERE a::text LIKE '%{id}%')
                          + (SELECT count(*) FROM platform_event p
                             WHERE p.payload::text LIKE '%{id}%' OR p.source_id LIKE '%{id}%')"
                );
                assert_eq!(node.db.count(&found).await, 0);
            }
            node.stop().await;
        }
    }
}
