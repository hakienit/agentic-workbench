//! `wb-daemon run`: one `Connect` stream at a time, and what follows when it ends
//! (docs/specs/WB-008-tasks.md 2.7, 2.11 and 2.12). Nothing that the peer says is printed or
//! stored: a refusal is matched against the reasons of 2.7 and answered with a text of this file.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::Duration;

use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, MissedTickBehavior};
use tonic::codegen::tokio_stream::wrappers::ReceiverStream;
use tonic::transport::{Channel, Identity};
use tonic::{Code, Streaming};
use uuid::Uuid;
use wb_proto::pb::{self, node_gateway_client::NodeGatewayClient};
use wb_proto::pb::{
    Capability, CapabilityReport, Capacity, ControlMessage, DaemonMessage, EventBatch, Heartbeat,
    Hello, StreamPosition, Welcome, control_message, daemon_message,
};

use crate::adapters::{self, Adapters};
use crate::enroll::{self, CONNECT_LIMIT, MAX_MESSAGE};
use crate::failpoint::{self, Env};
use crate::renew::{self, Answer, Renewed};
use crate::spool::{Gauge, Spool};
use crate::state::{self, BACKOFF_MAX_MS, FILE_LIMIT, HEARTBEAT_MS, Loaded, Saved, within};
use crate::supervisor::{Setup, Supervisor};
use crate::{Failure, config, grants, identity, profile};

/// The call and the `Welcome`.
const WELCOME_LIMIT: Duration = Duration::from_secs(30);
/// How long a stop waits for the server to end the stream.
const CLOSE_LIMIT: Duration = Duration::from_secs(2);
/// How soon the session looks again for what it could not take without waiting: the lock of the
/// spool, or the end of the adapter check.
const RETRY: Duration = Duration::from_millis(50);
const PROTOCOL_VERSION: u32 = 1;
/// Smallest, largest and default `eventAckTimeoutMs` of `Welcome` (2.18).
const ACK_MS: (u64, u64, u64) = (1_000, 300_000, 30_000);
/// The longest time for which a stream is not sent.
const HOLD: Duration = Duration::from_secs(3_600);

/// Tests wait for this one.
const ALL_STORED: &str = "all events of the spool are stored";
const DAMAGED: &str = "warning: a part of the spool is damaged; it is kept and not sent";
const HELD_OWNER: &str = "events are held: the control plane does not take a stream of the spool";
const HELD_QUOTA: &str = "events are held: the control plane limits new streams";
const HELD_REFUSED: &str = "events are held: the control plane refused a batch";
const HELD_BEHIND: &str = "events are held: the control plane asks for acknowledged events";
const HELD_STUCK: &str = "events are held: the control plane makes no progress";

/// An open stream: what goes out, what comes in, the `Welcome`, and the channel under it.
type Open = (
    mpsc::Sender<DaemonMessage>,
    Streaming<ControlMessage>,
    Welcome,
    Channel,
);

/// The batch that has no answer yet; a session has at most one.
struct Flight {
    stream: Uuid,
    /// Its first number: the acknowledged one plus 1.
    first: u64,
    deadline: Instant,
}

/// The spool and how its streams are sent (2.18). Kept across reconnects. No line that it prints
/// holds a stream id, which is a boot id, or anything of an event.
struct Outbox {
    /// Shared with the supervisor, which holds it during an `fsync`: the session never waits.
    spool: Arc<Mutex<Spool>>,
    own: Uuid,
    gauge: Arc<Gauge>,
    /// The test feed is on: no event is sent (10.1).
    muted: bool,
    /// Not sent before this time.
    held: BTreeMap<Uuid, Instant>,
    /// Each of these lines is printed once per process.
    printed: BTreeSet<&'static str>,
}

/// What there is to send now.
enum Turn {
    /// The spool is in use: later.
    Busy,
    Nothing,
    Batch(Uuid, Vec<pb::PlatformEvent>),
}

/// `None`: another thread holds the lock.
fn lock_if_free(spool: &Mutex<Spool>) -> Option<MutexGuard<'_, Spool>> {
    match spool.try_lock() {
        Ok(spool) => Some(spool),
        // A panic ends the process (`guard` in `main.rs`).
        Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

impl Outbox {
    /// Before the supervisor shares the spool.
    fn new(spool: Spool, muted: bool) -> Outbox {
        Outbox {
            own: spool.own(),
            gauge: spool.gauge(),
            spool: Arc::new(Mutex::new(spool)),
            muted,
            held: BTreeMap::new(),
            printed: BTreeSet::new(),
        }
    }

    fn say_once(&mut self, log: &dyn Fn(&str), line: &'static str) {
        if self.printed.insert(line) {
            log(line);
        }
    }

    fn say_damage(&mut self, log: &dyn Fn(&str)) {
        if self.gauge.damaged() {
            self.say_once(log, DAMAGED);
        }
    }

    /// The old streams for `Hello`; `None`: the spool is in use.
    fn declared(&self) -> Option<Vec<(Uuid, u64)>> {
        lock_if_free(&self.spool).map(|spool| spool.declared())
    }

    /// The next batch: the old streams that `Hello` named, by age, then the own one.
    fn next(&mut self, declared: &[(Uuid, u64)]) -> Turn {
        if self.muted {
            return Turn::Nothing;
        }
        let Some(mut spool) = lock_if_free(&self.spool) else {
            return Turn::Busy;
        };
        let now = Instant::now();
        for stream in declared.iter().map(|d| d.0).chain([self.own]) {
            if self.held.get(&stream).is_some_and(|until| *until > now) {
                continue;
            }
            let events = spool.batch(stream);
            if !events.is_empty() {
                return Turn::Batch(stream, events);
            }
        }
        Turn::Nothing
    }

    fn hold(&mut self, log: &dyn Fn(&str), stream: Uuid, wait: Duration, line: &'static str) {
        self.held.insert(stream, Instant::now() + wait);
        self.say_once(log, line);
    }

    /// Takes the answer to the batch in flight, one that `answers` accepted. `false`: the spool is
    /// in use, and nothing was done.
    fn answered(
        &mut self,
        log: &dyn Fn(&str),
        flight: &Flight,
        answer: &control_message::Body,
    ) -> bool {
        let stream = flight.stream;
        let shared = Arc::clone(&self.spool);
        let Some(mut spool) = lock_if_free(&shared) else {
            return false;
        };
        match answer {
            control_message::Body::EventAck(ack) => {
                // The last number that can be sent.
                let (last, _) = spool.position(stream);
                // More than can be read here: events were lost here, on any stream. Not a lost
                // session, or one bad record would keep the node out until a restart.
                if ack.acked_seq > last {
                    // Before the `ack`, which then deletes nothing.
                    spool.mark_damaged(stream);
                }
                if ack.acked_seq < flight.first {
                    self.hold(log, stream, HOLD, HELD_STUCK);
                } else {
                    spool.ack(stream, ack.acked_seq);
                }
            }
            // A server that has not stored what it acknowledged, or an answer that is not to be
            // trusted: nothing is deleted on its word.
            control_message::Body::StreamRewind(_) => {
                self.hold(log, stream, HOLD, HELD_BEHIND);
            }
            control_message::Body::Rejected(no) => match no.reason.as_str() {
                "stream_quota" => {
                    let ms = no.retry_after_ms.unwrap_or(u64::MAX).max(1_000);
                    let wait = Duration::from_millis(ms).min(HOLD);
                    self.hold(log, stream, wait, HELD_QUOTA);
                }
                "stream_owner" => self.hold(log, stream, HOLD, HELD_OWNER),
                _ => self.hold(log, stream, HOLD, HELD_REFUSED),
            },
            _ => {}
        }
        self.say_damage(log);
        if spool.all_stored() {
            log(ALL_STORED);
        }
        true
    }
}

/// Whether this is an answer to the batch in flight. Anything else, a command of the server among
/// it, ends the session: nothing here starts work on a server's word before M4.
fn answers(flight: &Flight, message: &control_message::Body) -> bool {
    let stream = match message {
        control_message::Body::EventAck(ack) => &ack.stream_id,
        control_message::Body::StreamRewind(back) => &back.stream_id,
        control_message::Body::Rejected(no) => &no.stream_id,
        _ => return false,
    };
    *stream == flight.stream.to_string()
}

/// What survives a session.
struct Pace {
    outbox: Outbox,
    /// Failed attempts since the last session that beat.
    failures: u32,
    /// The next check whether the certificate is due (2.11 step 2). A reconnect does not move it.
    renewal_at: Instant,
    /// The identity that the session has stored; the next attempt uses it.
    renewed: Option<Box<Renewed>>,
    /// The last line about a renewal that was printed; the same one is not printed again.
    said: Option<&'static str>,
}

impl Pace {
    fn say(&mut self, log: &dyn Fn(&str), line: &'static str) {
        if self.said != Some(line) {
            self.said = Some(line);
            log(line);
        }
    }
}

/// The renewal call that runs, if one does.
type InFlight<'a> = Option<Pin<Box<dyn Future<Output = Answer> + 'a>>>;

async fn answer(call: &mut InFlight<'_>) -> Answer {
    match call {
        Some(call) => call.await,
        None => std::future::pending().await,
    }
}

/// What follows a session.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Next {
    /// A random wait that grows with each failure.
    Retry,
    /// The whole ceiling, and this state meanwhile.
    Wait(&'static str),
    Disabled,
    Reenroll,
    /// At once: the certificate was renewed.
    Again,
    /// Exit 1: `identity/` no longer holds the certificate in use.
    Changed,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct End {
    next: Next,
    why: &'static str,
}

fn lost(why: &'static str) -> End {
    End {
        next: Next::Retry,
        why,
    }
}

/// The table of 2.7. A pair that is not in it is a lost connection.
fn refused(code: Code, reason: &str) -> End {
    let (next, why) = match (code, reason) {
        (Code::Unauthenticated, "certificate_required") => {
            (Next::Retry, "the control plane asks for a certificate")
        }
        (Code::Unauthenticated, "certificate_expired") => {
            (Next::Reenroll, "the certificate has expired")
        }
        (Code::Unauthenticated, "certificate_superseded") => {
            (Next::Reenroll, "the certificate is no longer accepted")
        }
        (Code::PermissionDenied, "node_disabled") => (Next::Disabled, "the node is disabled"),
        (Code::FailedPrecondition, "upgrade_required") => (
            Next::Wait("upgrade_required"),
            "the control plane does not accept this version",
        ),
        (Code::InvalidArgument, "protocol_violation") => {
            (Next::Retry, "the control plane refused a message")
        }
        (Code::Unavailable, "unavailable") => (Next::Retry, "the control plane is not available"),
        (Code::Aborted, "session_replaced") => (
            Next::Wait("connecting"),
            "another session of this node took over",
        ),
        (Code::ResourceExhausted, "quarantine_flood" | "stream_quota") => (
            Next::Wait("connecting"),
            "the control plane limits this node",
        ),
        _ => return lost("the connection was lost"),
    };
    End { next, why }
}

/// Random in `[0, min(ceiling, 2^failures s)]`.
fn backoff(failures: u32, ceiling_ms: u64, random: u32) -> Duration {
    let cap = ceiling_ms.min(1_000 << failures.min(20));
    Duration::from_millis(u64::from(random) % (cap + 1))
}

/// Writes `state.json` when its content changes. A failure is one warning, not a stop.
struct Report<'a> {
    data: &'a Path,
    /// Of the key in use.
    pubkey_sha256: String,
    now: Saved,
    written: Option<Saved>,
    warned: bool,
    log: &'a dyn Fn(&str),
}

impl Report<'_> {
    fn set(&mut self, state: &'static str) {
        self.now.state = state;
        if self.written == Some(self.now) {
            return;
        }
        match state::write(self.data, self.now, &self.pubkey_sha256) {
            Ok(()) => self.written = Some(self.now),
            Err(e) if !self.warned => {
                self.warned = true;
                (self.log)(&format!("warning: cannot write state.json: {}", e.kind()));
            }
            Err(_) => {}
        }
    }
}

/// What `serve` needs of the supervisor; a test gives its own.
pub trait Workers: Send + Sync + 'static {
    /// Called on the runtime thread: it never waits.
    fn running(&self) -> u32;
    /// Blocks until every attempt is closed, at most `STOP_LIMIT`.
    fn stop_all(&self, reason: &'static str);
    /// The last deletion pass of a daemon that ends by itself (10.4). After `stop_all`; it blocks,
    /// and a signal does not wait for it.
    fn sweep_last(&self);
}

impl Workers for Supervisor {
    fn running(&self) -> u32 {
        Supervisor::running(self)
    }

    fn stop_all(&self, reason: &'static str) {
        Supervisor::stop_all(self, reason);
    }

    fn sweep_last(&self) {
        Supervisor::sweep_last(self);
    }
}

/// What a session needs. Only a renewal changes it, and only the identity.
struct Node<'a> {
    data: &'a Path,
    identity: Loaded,
    ca: Vec<u8>,
    version: String,
    keepalive: (Duration, Duration),
    /// One for each process.
    boot_id: Uuid,
    /// The failpoint `daemon.renew_discard`.
    renew_discard: Option<&'static str>,
    /// The bytes of the spool, without its lock.
    gauge: Arc<Gauge>,
    max_workers: u32,
    workers: Arc<dyn Workers>,
    adapters: Arc<Adapters>,
}

impl Node<'_> {
    fn capacity(&self) -> Capacity {
        let high = self.gauge.high();
        Capacity {
            max_workers: if high { 0 } else { self.max_workers },
            running_workers: self.workers.running(),
            spool_used_percent: self.gauge.used_percent(),
            disk_free_bytes: rustix::fs::statvfs(self.data)
                .map_or(0, |s| s.f_bavail.saturating_mul(s.f_frsize)),
            health: if high || self.gauge.damaged() {
                "degraded".to_owned()
            } else {
                "ok".to_owned()
            },
            // Damage has no reason word in 04 section 7.2.
            health_reasons: if high {
                vec!["spool_high".to_owned()]
            } else {
                Vec::new()
            },
            ..Default::default()
        }
    }

    /// The whole set: a report replaces the one before it, so a key that is left out is gone.
    fn capabilities(&self) -> Vec<Capability> {
        let capability = |key: &str, value: &str| Capability {
            key: key.to_owned(),
            value: serde_json::from_value(value.into()).ok(),
        };
        let mut capabilities = vec![
            capability("host/os", std::env::consts::OS),
            capability("host/arch", std::env::consts::ARCH),
            capability("daemon/version", &self.version),
        ];
        let mut entries = self.adapters.capabilities();
        entries.extend(profile::image_capabilities());
        capabilities.extend(adapters::within_report(entries));
        capabilities.extend(consented(&grants::granted(self.data)));
        capabilities.extend(profile::capability());
        capabilities.extend(profile::contained_capability());
        capabilities
    }

    fn hello(&self, declared: &[(Uuid, u64)]) -> DaemonMessage {
        DaemonMessage {
            body: Some(daemon_message::Body::Hello(Hello {
                protocol_version: PROTOCOL_VERSION,
                binary_version: self.version.clone(),
                boot_id: self.boot_id.to_string(),
                capabilities: self.capabilities(),
                capacity: Some(self.capacity()),
                spool_streams: declared
                    .iter()
                    .map(|(stream, last)| StreamPosition {
                        stream_id: stream.to_string(),
                        kind: pb::StreamKind::Daemon.into(),
                        last_seq: *last,
                    })
                    .collect(),
                ..Default::default()
            })),
        }
    }

    /// A new connection, `Hello`, and the `Welcome` of the server.
    async fn open(&self, hello: DaemonMessage) -> Result<Open, End> {
        let identity = Identity::from_pem(&self.identity.cert_pem, &self.identity.key_pem);
        let (interval, timeout) = self.keepalive;
        // A new channel for each attempt: a `Channel` that is kept reconnects on its own, past
        // the backoff and the expiry check.
        let channel = enroll::connect(
            &self.identity.url,
            &self.ca,
            Some(identity),
            CONNECT_LIMIT,
            |endpoint| {
                endpoint
                    .http2_keep_alive_interval(interval)
                    .keep_alive_timeout(timeout)
                    .keep_alive_while_idle(true)
            },
        )
        .await;
        let channel = match channel {
            Ok(channel) => channel,
            Err(why) => return Err(lost(why)),
        };
        let (outbound, requests) = mpsc::channel(4);
        // Queued before the call, so no client and server wait for each other (2.12).
        if outbound.try_send(hello).is_err() {
            return Err(lost("the connection was lost"));
        }
        let opened = tokio::time::timeout(WELCOME_LIMIT, async {
            let mut inbound = NodeGatewayClient::new(channel.clone())
                .max_decoding_message_size(MAX_MESSAGE)
                .connect(ReceiverStream::new(requests))
                .await?
                .into_inner();
            let first = inbound.message().await?;
            Ok::<_, tonic::Status>((first, inbound))
        })
        .await;
        let (first, inbound) = match opened {
            Ok(Ok(opened)) => opened,
            Ok(Err(status)) => return Err(refused(status.code(), status.message())),
            Err(_) => return Err(lost("the control plane did not answer in time")),
        };
        let Some(control_message::Body::Welcome(welcome)) = first.and_then(|m| m.body) else {
            return Err(lost("the connection was lost"));
        };
        Ok((outbound, inbound, welcome, channel))
    }

    /// One session, to its end. `failures` restarts at the first heartbeat tick, not at `Welcome`: a
    /// server that welcomes and ends the stream at once gets growing waits. `None`: stopped.
    async fn session(
        &self,
        report: &mut Report<'_>,
        pace: &mut Pace,
        mut stop: Pin<&mut impl Future<Output = ()>>,
    ) -> Option<End> {
        let declared = loop {
            if let Some(declared) = pace.outbox.declared() {
                break declared;
            }
            tokio::select! {
                () = stop.as_mut() => return None,
                () = tokio::time::sleep(RETRY) => {}
            }
        };
        // `Hello` does not wait for the adapter check: it carries what is known, and one report
        // follows. Asked before `Hello` is made, so that no end of the check is missed.
        let mut report_due = !self.adapters.checked();
        let hello = self.hello(&declared);
        // What the control plane was told last.
        let mut sent = match &hello.body {
            Some(daemon_message::Body::Hello(hello)) => hello.capabilities.clone(),
            _ => Vec::new(),
        };
        let (outbound, mut inbound, welcome, channel) = tokio::select! {
            () = stop.as_mut() => return None,
            opened = self.open(hello) => match opened {
                Ok(opened) => opened,
                Err(end) => return Some(end),
            },
        };

        report.now.heartbeat_ms = within(Some(welcome.heartbeat_interval_ms), HEARTBEAT_MS);
        report.now.backoff_max_ms = within(Some(welcome.reconnect_backoff_max_ms), BACKOFF_MAX_MS);
        report.set("connected");
        (report.log)("connected to the control plane");

        let every = Duration::from_millis(report.now.heartbeat_ms);
        let mut ticks = tokio::time::interval_at(Instant::now() + every, every);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // A branch of this loop and no task of its own: it ends with the session, and its lock too.
        let mut renewal: InFlight<'_> = None;
        let ack_limit = Duration::from_millis(within(Some(welcome.event_ack_timeout_ms), ACK_MS));
        let mut flight: Option<Flight> = None;
        // An answer that waits for the spool; no new batch leaves meanwhile.
        let mut waiting: Option<(Flight, control_message::Body)> = None;
        loop {
            let mut busy = false;
            if let Some((sent, answer)) = waiting.take()
                && !pace.outbox.answered(report.log, &sent, &answer)
            {
                waiting = Some((sent, answer));
                busy = true;
            }
            let turn = if flight.is_none() && waiting.is_none() {
                pace.outbox.next(&declared)
            } else {
                Turn::Nothing
            };
            busy |= matches!(turn, Turn::Busy);
            if let Turn::Batch(stream, events) = turn {
                let first = events[0].sequence;
                let batch = daemon_message::Body::EventBatch(EventBatch { events });
                // Full: at the next turn of the loop.
                if outbound
                    .try_send(DaemonMessage { body: Some(batch) })
                    .is_ok()
                {
                    let deadline = Instant::now() + ack_limit;
                    flight = Some(Flight {
                        stream,
                        first,
                        deadline,
                    });
                }
            }
            // Damage can show only when a segment is read.
            pace.outbox.say_damage(report.log);
            if report_due && self.adapters.checked() {
                // Unchanged since `Hello` or the last report: nothing to say.
                let now = self.capabilities();
                report_due = false;
                if now != sent {
                    let report = CapabilityReport {
                        capabilities: now.clone(),
                    };
                    let body = daemon_message::Body::CapabilityReport(report);
                    match outbound.try_send(DaemonMessage { body: Some(body) }) {
                        Ok(()) => sent = now,
                        Err(_) => report_due = true,
                    }
                }
            }
            let deadline = flight.as_ref().map_or_else(Instant::now, |f| f.deadline);
            tokio::select! {
                // The answer of a renewal is taken before an end of the stream that is ready too.
                biased;
                () = stop.as_mut() => {
                    // Half-close, then wait for the server to end the stream: the runtime ends
                    // with `serve`, and would drop the connection in the middle of this.
                    drop(outbound);
                    let _ = tokio::time::timeout(CLOSE_LIMIT, async {
                        while let Ok(Some(_)) = inbound.message().await {}
                    })
                    .await;
                    return None;
                }
                answer = answer(&mut renewal) => {
                    renewal = None;
                    match answer {
                        // No `await` from the store to here and to the return: the old
                        // certificate is not used again, and the old stream is not read.
                        Answer::Renewed(new) => {
                            report.pubkey_sha256.clone_from(&new.pubkey_sha256);
                            report.written = None;
                            report.set("connected");
                            (report.log)(renew::RENEWED);
                            pace.said = None;
                            pace.renewed = Some(new);
                            return Some(End { next: Next::Again, why: renew::RENEWED });
                        }
                        Answer::Soon(line) => {
                            pace.say(report.log, line);
                            pace.renewal_at = Instant::now() + every;
                        }
                        Answer::Later(line) => pace.say(report.log, line),
                        Answer::Changed => {
                            return Some(End { next: Next::Changed, why: "identity changed" });
                        }
                        Answer::Disabled => {
                            return Some(refused(Code::PermissionDenied, "node_disabled"));
                        }
                        Answer::Reenroll => {
                            return Some(refused(Code::Unauthenticated, "certificate_superseded"));
                        }
                    }
                }
                () = tokio::time::sleep_until(pace.renewal_at), if renewal.is_none() => {
                    pace.renewal_at = Instant::now() + renew::check_every(&self.identity);
                    if renew::is_due(&self.identity) {
                        renewal = Some(Box::pin(renew::renew(
                            self.data,
                            &self.identity,
                            &self.ca,
                            channel.clone(),
                            self.renew_discard,
                        )));
                    }
                }
                _ = ticks.tick() => {
                    pace.failures = 0;
                    // A grant sends no signal: the file is read again, and a change is reported.
                    report_due = true;
                    let body = daemon_message::Body::Heartbeat(Heartbeat {
                        capacity: Some(self.capacity()),
                        running: Vec::new(),
                    });
                    // Full: the transport is stalled, and the keepalive decides. Closed: the
                    // answer of the server says why.
                    let _ = outbound.try_send(DaemonMessage { body: Some(body) });
                }
                message = inbound.message() => {
                    let end = match message {
                        Err(status) => refused(status.code(), status.message()),
                        Ok(Some(ControlMessage { body: Some(answer) })) => {
                            if let Some(sent) = flight.take_if(|sent| answers(sent, &answer)) {
                                waiting = Some((sent, answer));
                                continue;
                            }
                            lost("the connection was lost")
                        }
                        // The end of the stream, an answer to nothing, or a message of M4.
                        Ok(_) => lost("the connection was lost"),
                    };
                    // A call that still runs is dropped, and made again in the next session.
                    if renewal.is_some() {
                        pace.renewal_at = Instant::now();
                    }
                    return Some(end);
                }
                // A probe ended, a withdrawal or SIGHUP: at once, not at the next heartbeat.
                () = profile::changed() => report_due = true,
                () = tokio::time::sleep(RETRY), if busy || report_due => {}
                () = tokio::time::sleep_until(deadline), if flight.is_some() => {
                    if renewal.is_some() {
                        pace.renewal_at = Instant::now();
                    }
                    return Some(lost("the control plane did not answer a batch in time"));
                }
            }
        }
    }

    /// One attempt after another. `None`: stopped.
    async fn attempts(
        &mut self,
        report: &mut Report<'_>,
        outbox: Outbox,
        mut stop: Pin<&mut impl Future<Output = ()>>,
    ) -> Option<Failure> {
        let mut pace = Pace {
            outbox,
            failures: 0,
            renewal_at: Instant::now(),
            renewed: None,
            said: None,
        };
        loop {
            if self.identity.expired() {
                report.set("reenroll_required");
                return Some(Failure::ReenrollRequired);
            }
            let end = self.session(report, &mut pace, stop.as_mut()).await?;
            if let Some(new) = pace.renewed.take() {
                let identity = &mut self.identity;
                identity.key_pem = new.key_pem;
                identity.cert_pem = new.cert_pem;
                identity.not_before = new.not_before;
                identity.not_after = new.not_after;
                identity.pubkey_sha256 = new.pubkey_sha256;
                pace.renewal_at = Instant::now() + renew::check_every(identity);
            }
            let ceiling = report.now.backoff_max_ms;
            let (state, wait) = match end.next {
                Next::Retry => {
                    // The low 32 bits of a new UUIDv7 are random.
                    let random = Uuid::now_v7().as_u128() as u32;
                    ("connecting", backoff(pace.failures, ceiling, random))
                }
                Next::Wait(state) => (state, Duration::from_millis(ceiling)),
                Next::Disabled => {
                    report.set("disabled");
                    return Some(Failure::NodeDisabled);
                }
                Next::Reenroll => {
                    report.set("reenroll_required");
                    return Some(Failure::ReenrollRequired);
                }
                Next::Again => continue,
                // `state.json` is left to the identity that is there now.
                Next::Changed => {
                    return Some(Failure::Failed("identity changed, start again".to_owned()));
                }
            };
            report.set(state);
            (report.log)(&format!(
                "{}; next attempt in {} ms",
                end.why,
                wait.as_millis()
            ));
            pace.failures = pace.failures.saturating_add(1);
            tokio::select! {
                () = stop.as_mut() => return None,
                () = tokio::time::sleep(wait) => {}
            }
        }
    }
}

/// Whether the stored key is no longer `in_use`: an `enroll --force` ran beside this process. The
/// server can refuse the old certificate before that `enroll` has stored the new one, so this waits
/// up to 5 s for `enroll.lock`, which `enroll` holds until the store.
async fn replaced(data: &Path, in_use: &str) -> bool {
    let mut lock = identity::lock_enroll(data);
    for _ in 0..50 {
        if lock.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        lock = identity::lock_enroll(data);
    }
    identity::current(data)
        .ok()
        .flatten()
        .and_then(|dir| state::load(data, &dir).ok())
        .is_some_and(|stored| stored.pubkey_sha256 != in_use)
}

/// Every worker is told to stop, on a thread of its own, after every end of the sessions; with
/// `by_itself` the last deletion pass follows on that thread. A second signal ends the wait, and
/// with it the daemon (10.6): then the answer is `true`.
async fn stop_workers(
    workers: Arc<dyn Workers>,
    reason: &'static str,
    by_itself: bool,
    signals: &mut mpsc::Receiver<()>,
) -> bool {
    let (done, stopped) = oneshot::channel();
    std::thread::spawn(move || {
        workers.stop_all(reason);
        if by_itself {
            workers.sweep_last();
        }
        let _ = done.send(());
    });
    tokio::select! {
        _ = stopped => false,
        _ = signals.recv() => true,
    }
}

/// `wb-worker` next to the daemon's own file. Resolved first: a daemon that was started through a
/// link does not look next to the link.
fn worker_beside(exe: &Path) -> std::io::Result<PathBuf> {
    Ok(std::fs::canonicalize(exe)?.with_file_name("wb-worker"))
}

/// `run` as the tests use it: the lock is free again when it returns.
#[cfg(test)]
async fn serve(
    data: &Path,
    env: Env<'_>,
    signals: &mut mpsc::Receiver<()>,
    log: &dyn Fn(&str),
    supervise: impl FnOnce(Setup) -> Result<Arc<dyn Workers>, Failure> + Send + 'static,
) -> Result<String, Failure> {
    let _lock = identity::lock_run(data)?;
    serve_locked(data, env, signals, log, supervise).await
}

/// The capability `consent/projects`: the ids of the granted projects, without a path. Without a
/// grant there is no key. `grants::granted` hands them over sorted and at most 100, which keeps the
/// value within the 4 KiB of the server (WB-010 part C, section 4).
fn consented(projects: &[Uuid]) -> Option<Capability> {
    if projects.is_empty() {
        return None;
    }
    let ids: Vec<String> = projects.iter().map(Uuid::to_string).collect();
    Some(Capability {
        key: "consent/projects".to_owned(),
        value: serde_json::from_value(ids.into()).ok(),
    })
}

/// WB-010 part C: every worker holds a proxy with 64 connections, so the daemon needs `256 + 160 x
/// max_workers` descriptors. It raises its soft limit that far, as far as the hard limit allows,
/// and does not start with less.
fn enough_descriptors(
    max_workers: u32,
    get: impl Fn() -> Rlimit,
    set: impl FnOnce(Rlimit) -> rustix::io::Result<()>,
) -> Result<(), Failure> {
    let need = 256 + 160 * u64::from(max_workers);
    // `None`: no limit.
    let short = |limit: &Rlimit| limit.current.filter(|current| *current < need);
    let found = get();
    if short(&found).is_none() {
        return Ok(());
    }
    // What counts is what is in force afterwards.
    let _ = set(Rlimit {
        current: Some(found.maximum.map_or(need, |maximum| maximum.min(need))),
        maximum: found.maximum,
    });
    match short(&get()) {
        None => Ok(()),
        Some(has) => Err(Failure::Config(format!(
            "the limit of open descriptors is {has}, and max_workers = {max_workers} needs {need}: \
             raise the limit, or lower max_workers in daemon.toml"
        ))),
    }
}

/// From the lock to the end, or until a signal. The start checks are done and the caller holds the
/// lock of `run`. `supervise` starts the supervisor.
async fn serve_locked(
    data: &Path,
    env: Env<'_>,
    signals: &mut mpsc::Receiver<()>,
    log: &dyn Fn(&str),
    supervise: impl FnOnce(Setup) -> Result<Arc<dyn Workers>, Failure> + Send + 'static,
) -> Result<String, Failure> {
    let failed = |why: String| Failure::Failed(format!("{}: {why}", data.display()));
    // Under `enroll.lock`, so that key and certificate come from one set.
    let (identity, ca) = {
        let _enroll = identity::lock_enroll(data)?;
        identity::recover(data).map_err(|e| failed(e.to_string()))?;
        let dir = identity::current(data)
            .map_err(|e| failed(e.to_string()))?
            .ok_or_else(|| failed("not enrolled: run wb-daemon enroll first".to_owned()))?;
        let ca = identity::read_small(&dir.join("ca.pem"), FILE_LIMIT as u64)
            .ok()
            .and_then(|pem| enroll::der_of(&pem))
            .ok_or_else(|| failed("ca.pem is not a valid certificate".to_owned()))?;
        (state::load(data, &dir)?, ca)
    };
    let config = config::read(data)?;
    enough_descriptors(
        config.max_workers,
        || getrlimit(Resource::Nofile),
        |limit| setrlimit(Resource::Nofile, limit),
    )?;
    let binaries: Vec<PathBuf> = config.binaries.values().cloned().collect();
    let feed = failpoint::feed(env, &binaries)?;
    if let Some(line) = failpoint::skip_warning(feed.as_ref()) {
        log(line);
    }
    // One for each process; it also names the own stream of the spool.
    let boot_id = Uuid::now_v7();
    let (mut spool, moved) =
        Spool::open(data, identity.node_id, boot_id, failpoint::spool_cap(env))?;
    if let Some(line) = moved {
        log(line);
    }
    if let Some((events, appended)) = failpoint::test_events(env, identity.node_id) {
        spool
            .append(events)
            .map_err(|_| failed("the test events do not fit in the spool".to_owned()))?;
        log(&appended);
    }
    spool.set_sync_delay(failpoint::disk_delay(env));
    let mut outbox = Outbox::new(spool, feed.is_some());
    outbox.say_damage(log);
    let mut worker = match failpoint::worker_bin(env) {
        Some(worker) => worker,
        None => std::env::current_exe()
            .and_then(|exe| worker_beside(&exe))
            .map_err(|e| failed(format!("cannot find wb-worker: {e}")))?,
    };
    // Without an adapter the worker is never started, and nothing of an installation changes.
    if !config.binaries.is_empty()
        && let Some(resolved) = config::program(&worker)?
    {
        worker = resolved;
    }
    let adapters = Adapters::new(worker.clone(), config.binaries)
        .renamed(config.renamed)
        .contained(config.container, config.images);
    let adapters = Arc::new(adapters);
    let checked = Arc::clone(&adapters);
    let kept = data.to_path_buf();
    std::thread::spawn(move || checked.check_for(&kept));
    let setup = Setup {
        data: data.to_path_buf(),
        node_id: identity.node_id,
        kind: identity.kind,
        boot_id,
        max_workers: config.max_workers,
        worker,
        adapters: Arc::clone(&adapters),
        spool: Arc::clone(&outbox.spool),
        gauge: Arc::clone(&outbox.gauge),
        feed,
    };
    // Returns after the work that a crash left; before the first connection. On its own thread, so
    // that a stop signal is heard meanwhile: the next start does that work again (10.3).
    let (started, supervisor) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = started.send(supervise(setup));
    });
    let workers = tokio::select! {
        biased;
        workers = supervisor => {
            workers.map_err(|_| failed("the supervisor did not start".to_owned()))??
        }
        _ = signals.recv() => return Ok(String::new()),
    };
    let mut node = Node {
        data,
        identity,
        ca,
        version: failpoint::daemon_version(env),
        keepalive: failpoint::keepalive(env),
        boot_id,
        renew_discard: failpoint::renew_discard(env),
        gauge: Arc::clone(&outbox.gauge),
        max_workers: config.max_workers,
        workers: Arc::clone(&workers),
        adapters,
    };
    let mut report = Report {
        data,
        pubkey_sha256: node.identity.pubkey_sha256.clone(),
        now: state::read(data, &node.identity.pubkey_sha256),
        written: None,
        warned: false,
        log,
    };
    // A new `run` always connects (T-22); the server decides.
    report.set("connecting");

    let ended = {
        let stop = std::pin::pin!(async {
            let _ = signals.recv().await;
        });
        node.attempts(&mut report, outbox, stop).await
    };
    let reason = match ended {
        Some(Failure::NodeDisabled) => "disabled",
        _ => "stopped",
    };
    // Not after a signal: `ended` is `None` then, and the next start deletes what is left.
    let by_itself = matches!(
        ended,
        Some(Failure::NodeDisabled | Failure::ReenrollRequired)
    );
    let at_once = stop_workers(workers, reason, by_itself, signals).await;
    match ended {
        // After a signal that ended the wait, nothing waits for `enroll.lock` either.
        Some(Failure::ReenrollRequired)
            if !at_once && replaced(data, &node.identity.pubkey_sha256).await =>
        {
            Err(Failure::IdentityChanged)
        }
        Some(failure) => Err(failure),
        None => {
            report.set("connecting");
            Ok(String::new())
        }
    }
}

/// SIGTERM and SIGINT end the stream; exit 0.
pub async fn run(data: &Path, env: Env<'_>) -> Result<String, Failure> {
    let failed = |e: std::io::Error| Failure::Failed(format!("cannot handle signals: {e}"));
    let mut terminate = signal(SignalKind::terminate()).map_err(failed)?;
    let mut interrupt = signal(SignalKind::interrupt()).map_err(failed)?;
    // `reload` of the service sends it. Unhandled it would end the daemon.
    let mut hangup = signal(SignalKind::hangup()).map_err(failed)?;
    tokio::spawn(async move {
        while hangup.recv().await.is_some() {
            profile::probe_now();
        }
    });
    // The signals themselves: a second one ends the wait for the workers.
    let (send, mut signals) = mpsc::channel(2);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = interrupt.recv() => {}
            }
            if send.send(()).await.is_err() {
                break;
            }
        }
    });
    // Not `eprintln!`: it panics when the reader of stderr is gone.
    let log = |line: &str| {
        let _ = writeln!(std::io::stderr(), "wb-daemon: {line}");
    };
    let supervise = |setup| {
        let probe = profile::Probe::new(&setup);
        let supervisor = Supervisor::start(setup)?;
        // Only now: the supervisor has listed `work/`.
        probe.start();
        Ok(Arc::new(supervisor) as Arc<dyn Workers>)
    };
    // Never dropped: threads of the supervisor can still write `commands.log` when this returns, so
    // the lock lasts as long as the process. A second daemon could choose a second result.
    std::mem::forget(identity::lock_run(data)?);
    // Resolved once: the launcher refuses a link in a path of an attempt (1.4).
    let data = &std::fs::canonicalize(data)
        .map_err(|e| Failure::Failed(format!("{}: {e}", data.display())))?;
    profile::prepare(data, &log);
    serve_locked(data, env, &mut signals, &log, supervise).await
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    use rcgen::{CertificateParams, ExtendedKeyUsagePurpose, PublicKeyData};
    use tonic::transport::server::TcpIncoming;
    use tonic::transport::{Certificate, Server, ServerTlsConfig};
    use tonic::{Request, Response, Status, Streaming};
    use wb_proto::pb;
    use wb_proto::pb::node_gateway_server::{NodeGateway, NodeGatewayServer};
    use x509_parser::prelude::FromDer;
    use x509_parser::time::ASN1Time;

    use super::*;
    use crate::enroll::testing::{Ca, CsrKey, node_params, p256};
    use crate::identity::testing::TempDir;
    use crate::spool::WorkerStream;

    fn now() -> i64 {
        ASN1Time::now().timestamp()
    }

    /// `offset` seconds from now, in the type that `rcgen` takes.
    macro_rules! at_offset {
        ($offset:expr) => {
            rcgen::date_time_ymd(1970, 1, 1)
                + Duration::from_secs(now().saturating_add($offset).unsigned_abs())
        };
    }

    /// What the fake does with one `RenewCertificate`. The last one repeats.
    #[derive(Clone, Copy)]
    enum Renew {
        /// A certificate for the CSR that ends in 4000 s.
        Issue,
        OtherKey,
        OtherCa,
        /// Ends at this time, in seconds since 1970.
        EndsAt(i64),
        Refuse(Code, &'static str),
        Hang,
        /// `Issue`, and then the open stream ends with `unavailable`.
        IssueThenCut,
        /// `Issue` in an answer above `MAX_MESSAGE`.
        IssueHuge,
        /// A certificate that is due at once and checked every second.
        IssueDue,
    }

    /// What the fake does with one `Connect`. The last step repeats.
    #[derive(Clone)]
    enum Step {
        /// Refuses the call.
        Call(Code, &'static str),
        /// The step, once the test says so.
        Held(Arc<tokio::sync::Notify>, Box<Step>),
        /// Answers the call, reads `Hello`, sends these, then ends with the status or stays.
        Stream(Vec<pb::control_message::Body>, Option<(Code, &'static str)>),
    }

    #[derive(Default)]
    struct Seen {
        /// The client certificate of each `Connect`.
        calls: Vec<Vec<u8>>,
        messages: Vec<daemon_message::Body>,
        /// Request streams that the client ended.
        closed: u32,
        /// The client certificate of each `RenewCertificate`.
        renewals: Vec<Vec<u8>>,
        /// Every certificate that the fake issued.
        issued: Vec<Vec<u8>>,
    }

    /// What the fake says to an `EventBatch`; `None`: nothing.
    type Answerer = Box<dyn FnMut(&[pb::PlatformEvent]) -> Option<control_message::Body> + Send>;

    #[derive(Clone)]
    struct Fake {
        answer: Arc<Mutex<Answerer>>,
        ca: Arc<Ca>,
        steps: Arc<Mutex<VecDeque<Step>>>,
        renewals: Arc<Mutex<VecDeque<Renew>>>,
        /// Ends the open stream with `unavailable`.
        cut: Arc<tokio::sync::Notify>,
        seen: Arc<Mutex<Seen>>,
    }

    fn next<T: Clone>(queue: &Mutex<VecDeque<T>>) -> T {
        let mut queue = queue.lock().unwrap();
        if queue.len() > 1 {
            queue.pop_front().unwrap()
        } else {
            queue[0].clone()
        }
    }

    #[tonic::async_trait]
    impl NodeGateway for Fake {
        type ConnectStream = tonic::codegen::BoxStream<pb::ControlMessage>;

        async fn connect(
            &self,
            request: Request<Streaming<DaemonMessage>>,
        ) -> Result<Response<Self::ConnectStream>, Status> {
            let cert = request.peer_certs().unwrap()[0].to_vec();
            self.seen.lock().unwrap().calls.push(cert);
            let mut step = next(&self.steps);
            while let Step::Held(gate, then) = step {
                gate.notified().await;
                step = *then;
            }
            let (send, end) = match step {
                Step::Call(code, reason) => return Err(Status::new(code, reason)),
                Step::Held(..) => unreachable!(),
                Step::Stream(send, end) => (send, end),
            };
            let (tx, rx) = mpsc::channel(8);
            let seen = self.seen.clone();
            let answer = self.answer.clone();
            let cut = self.cut.clone();
            let mut inbound = request.into_inner();
            tokio::spawn(async move {
                let Ok(Some(hello)) = inbound.message().await else {
                    return;
                };
                seen.lock().unwrap().messages.extend(hello.body);
                for body in send {
                    let message = pb::ControlMessage { body: Some(body) };
                    let _ = tx.send(Ok(message)).await;
                }
                if let Some((code, reason)) = end {
                    let _ = tx.send(Err(Status::new(code, reason))).await;
                    return;
                }
                loop {
                    let message = tokio::select! {
                        message = inbound.message() => message,
                        () = cut.notified() => {
                            let _ = tx.send(Err(Status::unavailable("unavailable"))).await;
                            return;
                        }
                    };
                    match message {
                        Ok(Some(message)) => {
                            let reply = match &message.body {
                                Some(daemon_message::Body::EventBatch(batch)) => {
                                    (answer.lock().unwrap())(&batch.events)
                                }
                                _ => None,
                            };
                            seen.lock().unwrap().messages.extend(message.body);
                            if let Some(body) = reply {
                                let message = pb::ControlMessage { body: Some(body) };
                                let _ = tx.send(Ok(message)).await;
                            }
                        }
                        // Only a clean end of the request stream counts.
                        Ok(None) => break seen.lock().unwrap().closed += 1,
                        Err(_) => break,
                    }
                }
            });
            Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
        }

        async fn enroll(
            &self,
            _: Request<pb::EnrollRequest>,
        ) -> Result<Response<pb::EnrollResponse>, Status> {
            Err(Status::unimplemented(""))
        }

        async fn renew_certificate(
            &self,
            request: Request<pb::RenewCertificateRequest>,
        ) -> Result<Response<pb::RenewCertificateResponse>, Status> {
            let peer = request.peer_certs().unwrap()[0].to_vec();
            self.seen.lock().unwrap().renewals.push(peer);
            let renewal = next(&self.renewals);
            let (mut end, mut other_key, mut other_ca) = (at_offset!(4_000), false, false);
            let mut from = at_offset!(-1);
            match renewal {
                Renew::Issue | Renew::IssueThenCut | Renew::IssueHuge => {}
                // A life of 3550 s, of which 2500 s are over.
                Renew::IssueDue => (from, end) = (at_offset!(-2_500), at_offset!(1_050)),
                Renew::OtherKey => other_key = true,
                Renew::OtherCa => other_ca = true,
                Renew::EndsAt(time) => end = at_offset!(time - now()),
                Renew::Refuse(code, reason) => return Err(Status::new(code, reason)),
                Renew::Hang => std::future::pending().await,
            }
            let csr = request.into_inner().csr_der;
            let (_, csr) =
                x509_parser::certification_request::X509CertificationRequest::from_der(&csr)
                    .unwrap();
            let key = if other_key {
                p256().der_bytes().to_vec()
            } else {
                csr.certification_request_info
                    .subject_pki
                    .subject_public_key
                    .data
                    .to_vec()
            };
            let mut params = node_params(&Uuid::from_u128(1).to_string());
            params.not_before = from;
            params.not_after = end;
            let foreign = Ca::new();
            let issuer = if other_ca { &foreign } else { &self.ca };
            let cert = params.signed_by(&CsrKey(key), &issuer.issuer).unwrap();
            self.seen.lock().unwrap().issued.push(cert.der().to_vec());
            if matches!(renewal, Renew::IssueThenCut) {
                let cut = self.cut.clone();
                tokio::spawn(async move {
                    // After the answer, and only to a stream that is open now.
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    cut.notify_waiters();
                });
            }
            Ok(Response::new(pb::RenewCertificateResponse {
                client_certificate_pem: cert.pem(),
                cert_serial: if matches!(renewal, Renew::IssueHuge) {
                    "0".repeat(MAX_MESSAGE)
                } else {
                    String::new()
                },
                ..Default::default()
            }))
        }

        async fn upload_artifact(
            &self,
            _: Request<Streaming<pb::ArtifactChunk>>,
        ) -> Result<Response<pb::ArtifactReceipt>, Status> {
            Err(Status::unimplemented(""))
        }

        async fn fetch_secret(
            &self,
            _: Request<pb::FetchSecretRequest>,
        ) -> Result<Response<pb::FetchSecretResponse>, Status> {
            Err(Status::unimplemented(""))
        }
    }

    /// A listener that demands a client certificate of `ca`.
    fn listen(ca: &Arc<Ca>, chain: (String, String), steps: Vec<Step>) -> (u16, Fake) {
        listen_renewing(
            ca,
            chain,
            steps,
            vec![Renew::Refuse(Code::Unimplemented, "")],
        )
    }

    fn listen_renewing(
        ca: &Arc<Ca>,
        (chain, key): (String, String),
        steps: Vec<Step>,
        renewals: Vec<Renew>,
    ) -> (u16, Fake) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let fake = Fake {
            answer: Arc::new(Mutex::new(Box::new(|events| Some(ack_all(events))))),
            ca: ca.clone(),
            renewals: Arc::new(Mutex::new(renewals.into())),
            cut: Arc::default(),
            steps: Arc::new(Mutex::new(steps.into())),
            seen: Arc::default(),
        };
        let listener = tokio::net::TcpListener::from_std(listener).unwrap();
        let tls = ServerTlsConfig::new()
            .identity(Identity::from_pem(chain, key))
            .client_ca_root(Certificate::from_pem(&ca.pem));
        tokio::spawn(
            Server::builder()
                .tls_config(tls)
                .unwrap()
                .add_service(NodeGatewayServer::new(fake.clone()))
                .serve_with_incoming(TcpIncoming::from(listener)),
        );
        (port, fake)
    }

    /// An enrolled data directory; returns the DER of its client certificate.
    fn enrolled(data: &Path, ca: &Ca, port: u16, not_after_year: i32) -> Vec<u8> {
        let mut params = CertificateParams::new(Vec::new()).unwrap();
        params.not_after = rcgen::date_time_ymd(not_after_year, 1, 1);
        store_identity(data, ca, port, params)
    }

    /// An identity that was issued `-from` seconds ago and ends in `to` seconds.
    fn enrolled_for(data: &Path, ca: &Ca, port: u16, from: i64, to: i64) -> Vec<u8> {
        let mut params = CertificateParams::new(Vec::new()).unwrap();
        params.not_before = at_offset!(from);
        params.not_after = at_offset!(to);
        store_identity(data, ca, port, params)
    }

    /// Due for renewal, with a life that is over an hour: the next check is in an hour.
    fn enrolled_due(data: &Path, ca: &Ca, port: u16) -> Vec<u8> {
        enrolled_for(data, ca, port, -3_000, 1_000)
    }

    fn store_identity(data: &Path, ca: &Ca, port: u16, mut params: CertificateParams) -> Vec<u8> {
        let key = p256();
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        let cert = params.signed_by(&key, &ca.issuer).unwrap();
        let url = identity::parse_url(&format!("https://127.0.0.1:{port}")).unwrap();
        let toml = identity::node_toml(Uuid::from_u128(1), &url, identity::Kind::Unknown);
        identity::store(data, [&key.serialize_pem(), &cert.pem(), &ca.pem, &toml]).unwrap();
        cert.der().to_vec()
    }

    fn welcome(heartbeat_ms: u64, ceiling_ms: u64) -> pb::control_message::Body {
        control_message::Body::Welcome(pb::Welcome {
            heartbeat_interval_ms: heartbeat_ms,
            reconnect_backoff_max_ms: ceiling_ms,
            ..Default::default()
        })
    }

    fn state_file(data: &Path) -> serde_json::Value {
        let text = std::fs::read_to_string(data.join("state.json")).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    struct Ran {
        result: Result<String, Failure>,
        lines: Vec<String>,
    }

    thread_local! {
        /// The lines of the daemon that `until` runs. Its runtime is the thread of the test.
        static LINES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// How often the daemon has printed `line`.
    fn said(line: &str) -> usize {
        LINES.with_borrow(|lines| lines.iter().filter(|l| *l == line).count())
    }

    const CONNECTED: &str = "connected to the control plane";

    /// Holds once `reached` has held and the daemon has then beaten twice more, so that it had the
    /// time to do what it must not do.
    fn two_beats_after(fake: &Fake, reached: impl Fn() -> bool) -> impl Fn() -> bool {
        let since = std::cell::Cell::new(None);
        move || {
            if since.get().is_none() && reached() {
                since.set(Some(beats(fake)));
            }
            since.get().is_some_and(|n| beats(fake) >= n + 2)
        }
    }

    /// Runs `serve` until it ends by itself, or stops it once `done` holds. `done` must hold only
    /// after the daemon has done what the test asserts: what the server has seen is not enough,
    /// since the daemon may not have read the answer yet. Use `said`, `state_file` or a heartbeat.
    async fn until(data: &Path, done: impl Fn() -> bool) -> Ran {
        until_with(data, &|_| None, done).await
    }

    const LAST: &str = "sweep_last";

    /// A supervisor that only records.
    #[derive(Default)]
    struct Idle {
        running: AtomicU32,
        stops: Mutex<Vec<&'static str>>,
        /// `stop_all` does not return.
        hang: AtomicBool,
        /// `sweep_last` does not return.
        hang_last: AtomicBool,
        /// What `serve` handed over.
        setup: Mutex<Option<Setup>>,
    }

    impl Workers for Idle {
        fn running(&self) -> u32 {
            self.running.load(Ordering::Relaxed)
        }

        fn stop_all(&self, reason: &'static str) {
            self.stops.lock().unwrap().push(reason);
            if self.hang.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(60));
            }
        }

        /// Recorded among the stops, so that the order shows.
        fn sweep_last(&self) {
            self.stops.lock().unwrap().push(LAST);
            if self.hang_last.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(60));
            }
        }
    }

    impl Idle {
        fn stops(&self) -> Vec<&'static str> {
            self.stops.lock().unwrap().clone()
        }

        /// The spool that the daemon shares with its supervisor.
        fn spool(&self) -> Option<Arc<Mutex<Spool>>> {
            let setup = self.setup.lock().unwrap();
            setup.as_ref().map(|setup| Arc::clone(&setup.spool))
        }
    }

    fn supervised(
        idle: &Arc<Idle>,
    ) -> impl FnOnce(Setup) -> Result<Arc<dyn Workers>, Failure> + use<> {
        let idle = Arc::clone(idle);
        move |setup| {
            *idle.setup.lock().unwrap() = Some(setup);
            Ok(idle as Arc<dyn Workers>)
        }
    }

    async fn until_with(data: &Path, env: Env<'_>, done: impl Fn() -> bool) -> Ran {
        until_idle(data, env, &Arc::default(), done).await
    }

    /// How long a test waits for what must happen: a guard against a hang, not a claim about speed.
    /// The daemon syncs what it writes, on the thread of the test, and on a loaded machine that
    /// takes many seconds.
    const HANG: Duration = Duration::from_secs(120);

    async fn until_idle(
        data: &Path,
        env: Env<'_>,
        idle: &Arc<Idle>,
        done: impl Fn() -> bool,
    ) -> Ran {
        LINES.take();
        let log = |line: &str| LINES.with_borrow_mut(|lines| lines.push(line.to_owned()));
        let (stop, mut signals) = mpsc::channel(2);
        let serving = serve(data, env, &mut signals, &log, supervised(idle));
        let driver = async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let _ = stop.send(()).await;
            std::future::pending::<()>().await;
        };
        let result = tokio::time::timeout(HANG, async {
            tokio::select! {
                result = serving => result,
                () = driver => unreachable!(),
            }
        })
        .await
        .expect("serve did not end");
        Ran {
            result,
            lines: LINES.take(),
        }
    }

    #[test]
    fn each_reason_of_the_table_has_its_next_step() {
        use Code::{
            Aborted, FailedPrecondition, InvalidArgument, PermissionDenied, ResourceExhausted,
            Unauthenticated, Unavailable,
        };
        for (code, reason, next) in [
            (Unauthenticated, "certificate_required", Next::Retry),
            (Unauthenticated, "certificate_expired", Next::Reenroll),
            (Unauthenticated, "certificate_superseded", Next::Reenroll),
            (PermissionDenied, "node_disabled", Next::Disabled),
            (
                FailedPrecondition,
                "upgrade_required",
                Next::Wait("upgrade_required"),
            ),
            (InvalidArgument, "protocol_violation", Next::Retry),
            (Unavailable, "unavailable", Next::Retry),
            (Aborted, "session_replaced", Next::Wait("connecting")),
            (
                ResourceExhausted,
                "quarantine_flood",
                Next::Wait("connecting"),
            ),
            (ResourceExhausted, "stream_quota", Next::Wait("connecting")),
        ] {
            let end = refused(code, reason);
            assert_eq!(end.next, next, "{reason}");
            assert_ne!(end, lost("the connection was lost"), "{reason}");
            // The same reason under another code is not the same refusal.
            assert_eq!(
                refused(Code::Internal, reason),
                lost("the connection was lost")
            );
        }
        for (code, reason) in [
            (PermissionDenied, "not_dispatched"),
            (PermissionDenied, "token_refused"),
            (Unavailable, "session_unsettled"),
            (PermissionDenied, "zz9 server text"),
            (Code::Unknown, ""),
        ] {
            let end = refused(code, reason);
            assert_eq!(end, lost("the connection was lost"), "{reason}");
        }
    }

    #[test]
    fn every_wait_is_within_its_ceiling() {
        for (failures, cap) in [(0, 1_000), (1, 2_000), (5, 32_000), (6, 60_000)] {
            assert_eq!(backoff(failures, 60_000, 0).as_millis(), 0);
            assert_eq!(backoff(failures, 60_000, cap).as_millis(), u128::from(cap));
            assert_eq!(backoff(failures, 60_000, cap + 1).as_millis(), 0);
        }
        for failures in [0, 3, 20, 21, 64, u32::MAX] {
            for random in [0, 1, 12_345, u32::MAX] {
                assert!(backoff(failures, 1_500, random) <= Duration::from_millis(1_500));
            }
        }
    }

    #[tokio::test]
    async fn a_session_says_hello_beats_and_ends_on_stop() {
        let ca = Arc::new(Ca::new());
        let (port, fake) = listen(
            &ca,
            ca.chain(),
            vec![Step::Stream(vec![welcome(1_000, 2_000)], None)],
        );
        let tmp = TempDir::new();
        let cert = enrolled(tmp.path(), &ca, port, 2999);
        let seen = fake.seen.clone();
        let beat = || {
            seen.lock()
                .unwrap()
                .messages
                .iter()
                .any(|m| matches!(m, daemon_message::Body::Heartbeat(_)))
        };
        let connected = Mutex::new(serde_json::Value::Null);
        let ran = until(tmp.path(), || {
            let done = beat();
            if done {
                *connected.lock().unwrap() = state_file(tmp.path());
            }
            done
        })
        .await;
        assert!(
            matches!(&ran.result, Ok(out) if out.is_empty()),
            "{:?}",
            ran.result
        );
        assert_eq!(ran.lines, ["connected to the control plane"]);

        let connected = connected.into_inner().unwrap();
        assert_eq!(connected["state"], "connected");
        assert_eq!(connected["heartbeatIntervalMs"], 1_000);
        assert_eq!(connected["reconnectBackoffMaxMs"], 2_000);
        assert_eq!(connected["updatedAt"].as_str().unwrap().len(), 20);
        let hash = state::load(tmp.path(), &tmp.path().join("identity"))
            .ok()
            .unwrap()
            .pubkey_sha256;
        assert_eq!(connected["pubkeySha256"], hash.as_str());
        assert_eq!(state_file(tmp.path())["state"], "connecting", "after stop");

        {
            let seen = fake.seen.lock().unwrap();
            assert_eq!(seen.calls, [cert], "the certificate of the identity");
            let daemon_message::Body::Hello(hello) = &seen.messages[0] else {
                panic!("the first message is not Hello");
            };
            assert_eq!(hello.protocol_version, 1);
            assert_eq!(hello.binary_version, env!("CARGO_PKG_VERSION"));
            assert!(Uuid::parse_str(&hello.boot_id).is_ok());
            let capabilities: Vec<(&str, serde_json::Value)> = hello
                .capabilities
                .iter()
                .map(|c| (c.key.as_str(), serde_json::to_value(&c.value).unwrap()))
                .collect();
            assert_eq!(
                capabilities,
                [
                    ("host/os", std::env::consts::OS.into()),
                    ("host/arch", std::env::consts::ARCH.into()),
                    ("daemon/version", env!("CARGO_PKG_VERSION").into()),
                ]
            );
            let capacity = hello.capacity.as_ref().unwrap();
            assert_eq!((capacity.max_workers, capacity.running_workers), (1, 0));
            assert_eq!(capacity.health, "ok");
            assert!(capacity.disk_free_bytes > 0);
        }
        // The server sees the end of the request stream.
        for _ in 0..100 {
            if fake.seen.lock().unwrap().closed == 1 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the stream was not ended");
    }

    /// The binary drops its runtime as soon as `serve` returns, and every connection task with it.
    #[tokio::test]
    async fn a_stop_ends_the_stream_before_the_runtime_goes() {
        let ca = Arc::new(Ca::new());
        let step = Step::Stream(vec![welcome(1_000, 1_000)], None);
        let (port, fake) = listen(&ca, ca.chain(), vec![step]);
        let tmp = TempDir::new();
        enrolled(tmp.path(), &ca, port, 2999);
        let (stop, mut signals) = mpsc::channel::<()>(2);
        let data = tmp.path().to_owned();
        let daemon = tokio::task::spawn_blocking(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let idle = Arc::default();
            runtime
                .block_on(serve(
                    &data,
                    &|_| None,
                    &mut signals,
                    &|_| {},
                    supervised(&idle),
                ))
                .is_ok()
        });
        within("Welcome", || state_file(tmp.path())["state"] == "connected").await;
        stop.try_send(()).unwrap();
        assert!(daemon.await.unwrap());
        for _ in 0..100 {
            if fake.seen.lock().unwrap().closed == 1 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the stream was not ended");
    }

    #[tokio::test]
    async fn timings_of_welcome_outside_their_ranges_become_the_defaults() {
        let ca = Arc::new(Ca::new());
        let (port, _) = listen(
            &ca,
            ca.chain(),
            vec![Step::Stream(vec![welcome(0, 0)], None)],
        );
        let tmp = TempDir::new();
        enrolled(tmp.path(), &ca, port, 2999);
        let seen = Mutex::new(serde_json::Value::Null);
        until(tmp.path(), || {
            let file = state_file(tmp.path());
            let done = file["state"] == "connected";
            if done {
                *seen.lock().unwrap() = file;
            }
            done
        })
        .await;
        let file = seen.into_inner().unwrap();
        assert_eq!(file["heartbeatIntervalMs"], 15_000);
        assert_eq!(file["reconnectBackoffMaxMs"], 60_000);
    }

    #[tokio::test]
    async fn a_refusal_that_ends_the_daemon_sets_its_state() {
        let ca = Arc::new(Ca::new());
        for (step, state) in [
            (
                Step::Call(Code::PermissionDenied, "node_disabled"),
                "disabled",
            ),
            (
                Step::Call(Code::Unauthenticated, "certificate_superseded"),
                "reenroll_required",
            ),
            // The same as the last item of an open stream.
            (
                Step::Stream(
                    vec![welcome(1_000, 1_000)],
                    Some((Code::Unauthenticated, "certificate_expired")),
                ),
                "reenroll_required",
            ),
        ] {
            let (port, fake) = listen(&ca, ca.chain(), vec![step]);
            let tmp = TempDir::new();
            enrolled(tmp.path(), &ca, port, 2999);
            let ran = until(tmp.path(), || false).await;
            match state {
                "disabled" => assert!(matches!(ran.result, Err(Failure::NodeDisabled))),
                _ => assert!(matches!(ran.result, Err(Failure::ReenrollRequired))),
            }
            assert_eq!(state_file(tmp.path())["state"], state);
            assert_eq!(
                fake.seen.lock().unwrap().calls.len(),
                1,
                "no second attempt"
            );
        }
    }

    #[tokio::test]
    async fn an_unknown_status_or_message_is_a_lost_connection_and_is_never_printed() {
        let ca = Arc::new(Ca::new());
        let unknown = control_message::Body::EventAck(pb::EventAck {
            stream_id: "zz9".to_owned(),
            acked_seq: 1,
        });
        let steps = vec![
            Step::Call(Code::Internal, "zz9 server text"),
            Step::Stream(vec![welcome(1_000, 1_000), unknown], None),
            Step::Stream(
                vec![welcome(1_000, 1_000)],
                Some((Code::Unknown, "zz9 stream text")),
            ),
            Step::Stream(vec![welcome(1_000, 1_000)], None),
        ];
        let (port, fake) = listen(&ca, ca.chain(), steps);
        let tmp = TempDir::new();
        enrolled(tmp.path(), &ca, port, 2999);
        let seen = fake.seen.clone();
        // The last of the three welcomed sessions stays.
        let ran = until(tmp.path(), || {
            seen.lock().unwrap().calls.len() == 4 && said(CONNECTED) == 3
        })
        .await;
        assert!(ran.result.is_ok());
        assert!(
            !ran.lines.iter().any(|l| l.contains("zz9")),
            "{:?}",
            ran.lines
        );
        let lost = ran
            .lines
            .iter()
            .filter(|l| l.starts_with("the connection was lost; next attempt in "))
            .count();
        assert_eq!(lost, 3, "{:?}", ran.lines);
        assert!(!state_file(tmp.path()).to_string().contains("zz9"));
        // One boot id for the process.
        let boot_ids: Vec<String> = fake
            .seen
            .lock()
            .unwrap()
            .messages
            .iter()
            .filter_map(|m| match m {
                daemon_message::Body::Hello(h) => Some(h.boot_id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(boot_ids.len(), 3);
        assert!(boot_ids.iter().all(|id| *id == boot_ids[0]));
    }

    #[tokio::test]
    async fn an_upgrade_required_state_stays_while_the_daemon_waits() {
        let ca = Arc::new(Ca::new());
        let step = Step::Call(Code::FailedPrecondition, "upgrade_required");
        let (port, fake) = listen(&ca, ca.chain(), vec![step]);
        let tmp = TempDir::new();
        enrolled(tmp.path(), &ca, port, 2999);
        let seen = Mutex::new(serde_json::Value::Null);
        let ran = until(tmp.path(), || {
            let file = state_file(tmp.path());
            let done = file["state"] == "upgrade_required";
            if done {
                *seen.lock().unwrap() = file;
            }
            done
        })
        .await;
        assert!(ran.result.is_ok(), "stop ends the wait of 60 s");
        assert_eq!(
            ran.lines,
            ["the control plane does not accept this version; next attempt in 60000 ms"]
        );
        assert_eq!(fake.seen.lock().unwrap().calls.len(), 1);
    }

    #[tokio::test]
    async fn the_backoff_restarts_at_the_first_heartbeat_not_at_welcome() {
        let ca = Arc::new(Ca::new());
        let end = Some((Code::Unavailable, "unavailable"));
        for (end, want) in [(end, 5), (None, 0)] {
            let step = Step::Stream(vec![welcome(1_000, 1_000)], end);
            let (port, fake) = listen(&ca, ca.chain(), vec![step]);
            let tmp = TempDir::new();
            enrolled(tmp.path(), &ca, port, 2999);
            let identity = state::load(tmp.path(), &tmp.path().join("identity"))
                .ok()
                .unwrap();
            let (own, node_id) = (Uuid::now_v7(), Uuid::from_u128(1));
            let spool = Spool::open(tmp.path(), node_id, own, u64::MAX);
            let outbox = Outbox::new(spool.ok().unwrap().0, false);
            let node = Node {
                data: tmp.path(),
                ca: ca.der.clone(),
                version: "0.1.0".to_owned(),
                keepalive: failpoint::keepalive(&|_| None),
                boot_id: Uuid::now_v7(),
                renew_discard: None,
                gauge: Arc::clone(&outbox.gauge),
                max_workers: 1,
                workers: Arc::new(Idle::default()),
                adapters: Arc::new(Adapters::new(PathBuf::new(), BTreeMap::new())),
                identity,
            };
            let mut report = Report {
                data: tmp.path(),
                pubkey_sha256: node.identity.pubkey_sha256.clone(),
                now: state::read(tmp.path(), &node.identity.pubkey_sha256),
                written: None,
                warned: false,
                log: &|_| {},
            };
            node.adapters.check();
            let mut pace = Pace {
                outbox,
                failures: 5,
                renewal_at: Instant::now() + Duration::from_secs(3600),
                renewed: None,
                said: None,
            };
            let beaten = std::pin::pin!(async {
                let beat =
                    |m: &daemon_message::Body| matches!(m, daemon_message::Body::Heartbeat(_));
                for _ in 0..500 {
                    if fake.seen.lock().unwrap().messages.iter().any(beat) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            });
            let ended = node.session(&mut report, &mut pace, beaten).await;
            assert_eq!(ended.map(|e| e.next), end.map(|_| Next::Retry));
            assert_eq!(pace.failures, want);
        }
    }

    /// An `enroll --force` beside the daemon. The old certificate is refused while that `enroll`
    /// holds its lock and has not stored the new identity yet.
    #[tokio::test]
    async fn a_replaced_identity_asks_for_a_restart_not_for_an_enrollment() {
        let ca = Arc::new(Ca::new());
        let gate = Arc::new(tokio::sync::Notify::new());
        let refusal = Step::Call(Code::Unauthenticated, "certificate_superseded");
        let step = Step::Held(gate.clone(), Box::new(refusal));
        let (port, fake) = listen(&ca, ca.chain(), vec![step]);
        let tmp = TempDir::new();
        enrolled(tmp.path(), &ca, port, 2999);
        let enrolling = std::cell::RefCell::new(None);
        let stored = std::cell::Cell::new(false);
        let ran = until(tmp.path(), || {
            let mut enrolling = enrolling.borrow_mut();
            if stored.get() {
                return false;
            }
            if let Some((_, refused_at)) = enrolling.as_ref() {
                if std::time::Instant::elapsed(refused_at) > Duration::from_millis(500) {
                    enrolled(tmp.path(), &ca, port, 2999);
                    stored.set(true);
                    *enrolling = None;
                }
            } else if !fake.seen.lock().unwrap().calls.is_empty() {
                let lock = identity::lock_enroll(tmp.path()).ok().unwrap();
                *enrolling = Some((lock, std::time::Instant::now()));
                gate.notify_one();
            }
            false
        })
        .await;
        assert!(
            matches!(ran.result, Err(Failure::IdentityChanged)),
            "{:?}",
            ran.result
        );
    }

    #[tokio::test]
    async fn a_message_above_the_limit_is_a_lost_connection() {
        let ca = Arc::new(Ca::new());
        let huge = control_message::Body::Welcome(pb::Welcome {
            session_id: "x".repeat(MAX_MESSAGE),
            ..Default::default()
        });
        let (port, fake) = listen(&ca, ca.chain(), vec![Step::Stream(vec![huge], None)]);
        let tmp = TempDir::new();
        enrolled(tmp.path(), &ca, port, 2999);
        let ran = until(tmp.path(), || fake.seen.lock().unwrap().calls.len() >= 2).await;
        assert!(ran.result.is_ok());
        assert!(
            ran.lines[0].starts_with("the connection was lost; next"),
            "{:?}",
            ran.lines
        );
    }

    /// Foreign leaf, wrong host and no `serverAuth`: the identity is never presented.
    #[tokio::test]
    async fn a_server_that_is_not_the_pinned_one_gets_no_hello() {
        let ca = Arc::new(Ca::new());
        let server_auth = Some(ExtendedKeyUsagePurpose::ServerAuth);
        for leaf in [
            Ca::new().leaf(1, server_auth.clone()),
            ca.leaf(2, server_auth),
            ca.leaf(1, None),
        ] {
            let chain = (format!("{}{}", leaf.0, ca.pem), leaf.1);
            let step = Step::Stream(vec![welcome(1_000, 1_000)], None);
            let (port, fake) = listen(&ca, chain, vec![step]);
            let tmp = TempDir::new();
            enrolled(tmp.path(), &ca, port, 2999);
            // A second attempt too.
            let ran = until(tmp.path(), || LINES.with_borrow(|lines| lines.len() >= 2)).await;
            assert!(ran.result.is_ok());
            assert!(fake.seen.lock().unwrap().calls.is_empty());
            assert!(
                ran.lines[0].starts_with(
                    "cannot connect to the control plane: the server certificate was not accepted; next"
                ),
                "{:?}",
                ran.lines
            );
        }
    }

    fn watched() -> (TcpListener, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        (listener, port)
    }

    fn assert_no_connection(listener: &TcpListener) {
        let error = listener.accept().map(|_| ()).expect_err("it connected");
        assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
    }

    #[tokio::test]
    async fn an_expired_certificate_makes_no_connection() {
        let ca = Arc::new(Ca::new());
        let (listener, port) = watched();
        let tmp = TempDir::new();
        enrolled(tmp.path(), &ca, port, 2001);
        let ran = until(tmp.path(), || false).await;
        assert!(matches!(ran.result, Err(Failure::ReenrollRequired)));
        assert_eq!(state_file(tmp.path())["state"], "reenroll_required");
        assert_no_connection(&listener);
    }

    #[tokio::test]
    async fn a_busy_lock_and_a_missing_identity_make_no_connection() {
        let message = |ran: Ran| match ran.result {
            Err(Failure::Failed(message)) => message,
            other => panic!("{other:?}"),
        };
        let ca = Arc::new(Ca::new());
        let (listener, port) = watched();
        let tmp = TempDir::new();
        let empty = message(until(tmp.path(), || false).await);
        assert!(
            empty.ends_with("not enrolled: run wb-daemon enroll first"),
            "{empty}"
        );

        enrolled(tmp.path(), &ca, port, 2999);
        for (held, expected) in [
            (
                identity::lock_run(tmp.path()).ok().unwrap(),
                "another wb-daemon runs on this data directory",
            ),
            (
                identity::lock_enroll(tmp.path()).ok().unwrap(),
                "an enroll or a renewal is running on this data directory, try again",
            ),
        ] {
            let text = message(until(tmp.path(), || false).await);
            assert!(text.ends_with(expected), "{text}");
            drop(held);
        }
        assert_no_connection(&listener);
    }

    #[tokio::test]
    async fn a_state_file_that_cannot_be_written_is_one_warning() {
        let ca = Arc::new(Ca::new());
        let step = Step::Call(Code::Unavailable, "unavailable");
        let (port, fake) = listen(&ca, ca.chain(), vec![step]);
        let tmp = TempDir::new();
        enrolled(tmp.path(), &ca, port, 2999);
        std::fs::create_dir(tmp.path().join("state.json")).unwrap();
        let seen = fake.seen.clone();
        let ran = until(tmp.path(), || seen.lock().unwrap().calls.len() >= 2).await;
        assert!(ran.result.is_ok());
        let warnings = ran
            .lines
            .iter()
            .filter(|l| l.starts_with("warning:"))
            .count();
        assert_eq!(warnings, 1, "{:?}", ran.lines);
    }

    /// `identity/`, byte for byte.
    fn identity_bytes(data: &Path) -> Vec<String> {
        ["key.pem", "cert.pem", "ca.pem", "node.toml"]
            .map(|f| std::fs::read_to_string(data.join("identity").join(f)).unwrap())
            .to_vec()
    }

    fn stored_cert(data: &Path) -> Vec<u8> {
        enroll::der_of(&identity_bytes(data)[1]).unwrap()
    }

    fn renewals(fake: &Fake) -> usize {
        fake.seen.lock().unwrap().renewals.len()
    }

    fn connects(fake: &Fake) -> usize {
        fake.seen.lock().unwrap().calls.len()
    }

    fn beats(fake: &Fake) -> usize {
        let seen = fake.seen.lock().unwrap();
        let beat = |m: &&daemon_message::Body| matches!(m, daemon_message::Body::Heartbeat(_));
        seen.messages.iter().filter(beat).count()
    }

    fn boot_ids(fake: &Fake) -> Vec<String> {
        let seen = fake.seen.lock().unwrap();
        let id = |m: &daemon_message::Body| match m {
            daemon_message::Body::Hello(h) => Some(h.boot_id.clone()),
            _ => None,
        };
        seen.messages.iter().filter_map(id).collect()
    }

    /// Holds for `ms` once `start` holds; `check` runs then, one time.
    fn after(start: impl Fn() -> bool, ms: u64, check: impl Fn()) -> impl Fn() -> bool {
        let since = std::cell::Cell::new(None::<std::time::Instant>);
        let checked = std::cell::Cell::new(false);
        move || {
            if since.get().is_none() && start() {
                since.set(Some(std::time::Instant::now()));
            }
            let done = since
                .get()
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(ms));
            if done && !checked.replace(true) {
                check();
            }
            done
        }
    }

    fn welcoming() -> Step {
        Step::Stream(vec![welcome(1_000, 1_000)], None)
    }

    fn server(ca: &Arc<Ca>, steps: Vec<Step>, renewals: Vec<Renew>) -> (u16, Fake) {
        listen_renewing(ca, ca.chain(), steps, renewals)
    }

    #[tokio::test]
    async fn a_renewal_switches_at_once_to_the_new_certificate_with_the_same_boot_id() {
        let ca = Arc::new(Ca::new());
        let gate = Arc::new(tokio::sync::Notify::new());
        // The second connection waits, so that the state between the two can be read.
        let steps = vec![welcoming(), Step::Held(gate.clone(), Box::new(welcoming()))];
        let (port, fake) = server(&ca, steps, vec![Renew::IssueThenCut]);
        let tmp = TempDir::new();
        let old = enrolled_due(tmp.path(), &ca, port);
        let before = identity_bytes(tmp.path());
        let between = std::cell::RefCell::new(None);
        let held = after(
            || connects(&fake) == 2,
            600,
            || {
                let status = state::status(tmp.path()).ok().unwrap();
                *between.borrow_mut() = Some((status, state_file(tmp.path())));
                gate.notify_one();
            },
        );
        let ran = until(tmp.path(), || held() && said(CONNECTED) == 2).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        // The fake ends the old stream after the swap, and nobody reads it: no wait, no other state,
        // no line about an attempt. It does not show which of two ready branches `biased` takes.
        assert_eq!(
            ran.lines,
            [
                "connected to the control plane",
                renew::RENEWED,
                "connected to the control plane"
            ]
        );
        let (status, file) = between.take().unwrap();
        assert!(status.contains("\nstate: connected\n"), "{status}");
        assert_eq!(file["state"], "connected");

        let seen = fake.seen.lock().unwrap();
        let new = seen.issued[0].clone();
        assert_eq!(seen.calls, [old.clone(), new.clone()]);
        assert_eq!(seen.renewals, [old]);
        drop(seen);
        assert_eq!(stored_cert(tmp.path()), new);
        let now = identity_bytes(tmp.path());
        assert_ne!(now[0], before[0], "a new key");
        assert_eq!(now[2..], before[2..], "ca.pem and node.toml");
        let ids = boot_ids(&fake);
        assert_eq!(ids[0], ids[1]);
        let hash = state::load(tmp.path(), &tmp.path().join("identity"))
            .ok()
            .unwrap()
            .pubkey_sha256;
        assert_eq!(file["pubkeySha256"], hash.as_str());
        // The boot id is in `Hello` and nowhere else.
        let public = format!("{:?}{status}{file}", ran.lines);
        assert!(!public.contains(&ids[0]), "{public}");
        assert!(identity::lock_enroll(tmp.path()).is_ok());
    }

    #[tokio::test]
    async fn a_renewal_is_skipped_while_enroll_holds_its_lock() {
        let ca = Arc::new(Ca::new());
        let gate = Arc::new(tokio::sync::Notify::new());
        let steps = vec![Step::Held(gate.clone(), Box::new(welcoming())), welcoming()];
        let (port, fake) = server(&ca, steps, vec![Renew::Issue]);
        let tmp = TempDir::new();
        // A life of 140 s: checked every second.
        enrolled_for(tmp.path(), &ca, port, -100, 40);
        let lock = std::cell::RefCell::new(None);
        let released = std::cell::Cell::new(false);
        let locked = after(
            || {
                if connects(&fake) == 1 && !released.get() && lock.borrow().is_none() {
                    *lock.borrow_mut() = identity::lock_enroll(tmp.path()).ok();
                    gate.notify_one();
                }
                beats(&fake) > 0
            },
            300,
            || {
                if !released.replace(true) {
                    assert_eq!(renewals(&fake), 0);
                    lock.borrow_mut().take();
                }
            },
        );
        let ran = until(tmp.path(), || locked() && connects(&fake) == 2).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!(renewals(&fake), 1);
        let said = ran.lines.iter().filter(|l| *l == renew::LOCKED).count();
        assert_eq!(said, 1, "{:?}", ran.lines);
    }

    #[tokio::test]
    async fn an_identity_replaced_before_a_renewal_ends_the_daemon_and_stays_untouched() {
        let ca = Arc::new(Ca::new());
        let gate = Arc::new(tokio::sync::Notify::new());
        let steps = vec![Step::Held(gate.clone(), Box::new(welcoming()))];
        let (port, fake) = server(&ca, steps, vec![Renew::Issue]);
        let tmp = TempDir::new();
        enrolled_due(tmp.path(), &ca, port);
        let replaced = std::cell::RefCell::new(None);
        let ran = until(tmp.path(), || {
            if connects(&fake) == 1 && replaced.borrow().is_none() {
                enrolled(tmp.path(), &ca, port, 2999);
                *replaced.borrow_mut() = Some(identity_bytes(tmp.path()));
                gate.notify_one();
            }
            false
        })
        .await;
        assert!(
            matches!(&ran.result, Err(Failure::Failed(m)) if m == "identity changed, start again"),
            "{:?}",
            ran.result
        );
        assert_eq!(identity_bytes(tmp.path()), replaced.take().unwrap());
        assert_eq!((renewals(&fake), connects(&fake)), (0, 1));
    }

    #[tokio::test]
    async fn an_unsettled_session_is_kept_and_the_renewal_tried_after_one_heartbeat() {
        let ca = Arc::new(Ca::new());
        let renewals_of = vec![
            Renew::Refuse(Code::Unavailable, "session_unsettled"),
            Renew::Issue,
        ];
        let (port, fake) = server(&ca, vec![welcoming()], renewals_of);
        let tmp = TempDir::new();
        // Checked hourly: only the retry after a heartbeat interval gets a second call in time.
        enrolled_due(tmp.path(), &ca, port);
        let ran = until(tmp.path(), || connects(&fake) == 2).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!(renewals(&fake), 2);
        assert_eq!(
            ran.lines[..3],
            [
                "connected to the control plane",
                renew::NOT_NOW,
                renew::RENEWED
            ]
        );
    }

    #[tokio::test]
    async fn a_refused_renewal_waits_for_the_next_check_also_across_a_reconnect() {
        let ca = Arc::new(Ca::new());
        let refusal = Renew::Refuse(Code::InvalidArgument, "bad_request");
        let (port, fake) = server(&ca, vec![welcoming()], vec![refusal]);
        let tmp = TempDir::new();
        enrolled_due(tmp.path(), &ca, port);
        let cut = std::cell::Cell::new(false);
        let again = two_beats_after(&fake, || said(CONNECTED) == 2);
        let ran = until(tmp.path(), || {
            if said(renew::REFUSED) == 1 && !cut.replace(true) {
                fake.cut.notify_waiters();
            }
            again()
        })
        .await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!(renewals(&fake), 1);
        assert!(beats(&fake) >= 2);
        assert!(
            ran.lines.iter().any(|l| l == renew::REFUSED),
            "{:?}",
            ran.lines
        );
    }

    #[tokio::test]
    async fn a_renewal_refused_with_a_foreign_text_prints_only_the_fixed_line() {
        let ca = Arc::new(Ca::new());
        let refusal = Renew::Refuse(Code::Internal, "zz9 server text");
        let (port, fake) = server(&ca, vec![welcoming()], vec![refusal]);
        let tmp = TempDir::new();
        enrolled_due(tmp.path(), &ca, port);
        let ran = until(tmp.path(), || renewals(&fake) == 3).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        // Three refusals, one line.
        assert_eq!(ran.lines[1..], [renew::NOT_NOW]);
        assert!(
            !format!("{:?}", ran.lines).contains("zz9"),
            "{:?}",
            ran.lines
        );
        assert_eq!(connects(&fake), 1);
    }

    #[tokio::test]
    async fn a_certificate_that_a_renewal_must_not_take_changes_nothing() {
        let ca = Arc::new(Ca::new());
        let end = now() + 1_000;
        for renewal in [Renew::OtherKey, Renew::OtherCa, Renew::EndsAt(end)] {
            let (port, fake) = server(&ca, vec![welcoming()], vec![renewal]);
            let tmp = TempDir::new();
            enrolled_for(tmp.path(), &ca, port, -3_000, end - now());
            let before = identity_bytes(tmp.path());
            // The session goes on after the line, and no new one starts.
            let settled = two_beats_after(&fake, || said(renew::BAD_ANSWER) == 1);
            let ran = until(tmp.path(), settled).await;
            assert!(ran.result.is_ok(), "{:?}", ran.result);
            assert_eq!(identity_bytes(tmp.path()), before);
            assert_eq!(ran.lines[1..], [renew::BAD_ANSWER]);
            assert_eq!((renewals(&fake), connects(&fake)), (1, 1));
        }
    }

    #[tokio::test]
    async fn a_renewal_that_cannot_be_stored_leaves_the_old_certificate_in_use() {
        let ca = Arc::new(Ca::new());
        let gate = Arc::new(tokio::sync::Notify::new());
        let steps = vec![Step::Held(gate.clone(), Box::new(welcoming()))];
        let (port, fake) = server(&ca, steps, vec![Renew::Issue]);
        let tmp = TempDir::new();
        enrolled_due(tmp.path(), &ca, port);
        let before = identity_bytes(tmp.path());
        let blocked = std::cell::Cell::new(false);
        let settled = two_beats_after(&fake, || said(renew::NOT_STORED) == 1);
        let ran = until(tmp.path(), || {
            if connects(&fake) == 1 && !blocked.replace(true) {
                // `store` cannot remove a file as if it were its directory.
                std::fs::write(tmp.path().join("identity.new"), "").unwrap();
                gate.notify_one();
            }
            settled()
        })
        .await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!(identity_bytes(tmp.path()), before);
        assert_eq!(ran.lines[1..], [renew::NOT_STORED]);
        assert_eq!(connects(&fake), 1);
    }

    #[tokio::test]
    async fn a_refusal_of_a_renewal_ends_the_daemon_as_on_the_stream() {
        let ca = Arc::new(Ca::new());
        for (code, reason, state) in [
            (Code::PermissionDenied, "node_disabled", "disabled"),
            (
                Code::Unauthenticated,
                "certificate_superseded",
                "reenroll_required",
            ),
            (
                Code::Unauthenticated,
                "certificate_expired",
                "reenroll_required",
            ),
        ] {
            let refusal = Renew::Refuse(code, reason);
            let (port, fake) = server(&ca, vec![welcoming()], vec![refusal]);
            let tmp = TempDir::new();
            enrolled_due(tmp.path(), &ca, port);
            let ran = until(tmp.path(), || false).await;
            match state {
                "disabled" => assert!(matches!(ran.result, Err(Failure::NodeDisabled))),
                _ => assert!(matches!(ran.result, Err(Failure::ReenrollRequired))),
            }
            assert_eq!(state_file(tmp.path())["state"], state);
            assert_eq!(connects(&fake), 1);
        }
    }

    #[tokio::test]
    async fn a_renewal_that_hangs_stops_no_heartbeat_and_keeps_no_lock_after_the_stop() {
        let ca = Arc::new(Ca::new());
        let (port, fake) = server(&ca, vec![welcoming()], vec![Renew::Hang]);
        let tmp = TempDir::new();
        enrolled_due(tmp.path(), &ca, port);
        let held = std::cell::Cell::new(false);
        let ran = until(tmp.path(), || {
            if renewals(&fake) == 1 {
                held.set(identity::lock_enroll(tmp.path()).is_err());
            }
            held.get() && beats(&fake) >= 2
        })
        .await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert!(held.get(), "enroll.lock is held during the call");
        assert!(identity::lock_enroll(tmp.path()).is_ok());
        assert_eq!(renewals(&fake), 1);
    }

    #[tokio::test]
    async fn a_stream_that_ends_during_a_renewal_call_backs_off_and_renews_again() {
        let ca = Arc::new(Ca::new());
        let (port, fake) = server(&ca, vec![welcoming()], vec![Renew::Hang]);
        let tmp = TempDir::new();
        let old = enrolled_due(tmp.path(), &ca, port);
        let cut = std::cell::Cell::new(false);
        let ran = until(tmp.path(), || {
            if renewals(&fake) == 1 && !cut.replace(true) {
                fake.cut.notify_waiters();
            }
            renewals(&fake) == 2
        })
        .await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!(fake.seen.lock().unwrap().calls, [old.clone(), old]);
        assert!(
            ran.lines[1].starts_with("the control plane is not available; next attempt in "),
            "{:?}",
            ran.lines
        );
    }

    #[tokio::test]
    async fn a_renewal_answer_above_the_message_limit_is_not_taken() {
        let ca = Arc::new(Ca::new());
        let (port, fake) = server(&ca, vec![welcoming()], vec![Renew::IssueHuge]);
        let tmp = TempDir::new();
        enrolled_due(tmp.path(), &ca, port);
        let before = identity_bytes(tmp.path());
        let settled = two_beats_after(&fake, || said(renew::NOT_NOW) == 1);
        let ran = until(tmp.path(), settled).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!(identity_bytes(tmp.path()), before);
        assert_eq!(ran.lines[1..], [renew::NOT_NOW]);
    }

    /// The exit 4 text depends on the identity in use, which is the renewed one.
    #[tokio::test]
    async fn a_refusal_after_a_renewal_asks_for_an_enrollment() {
        let ca = Arc::new(Ca::new());
        let refusal = Step::Call(Code::Unauthenticated, "certificate_superseded");
        let (port, _) = server(&ca, vec![welcoming(), refusal], vec![Renew::Issue]);
        let tmp = TempDir::new();
        enrolled_due(tmp.path(), &ca, port);
        let ran = until(tmp.path(), || false).await;
        assert!(
            matches!(ran.result, Err(Failure::ReenrollRequired)),
            "{:?}",
            ran.result
        );
    }

    #[tokio::test]
    async fn a_second_renewal_goes_by_the_dates_and_the_certificate_of_the_first() {
        let ca = Arc::new(Ca::new());
        let steps = vec![welcoming()];
        let (port, fake) = server(&ca, steps, vec![Renew::IssueDue, Renew::Issue]);
        let tmp = TempDir::new();
        // S is checked hourly: only the dates of N give a second renewal in time.
        enrolled_due(tmp.path(), &ca, port);
        // N2 is checked hourly again: with the dates of N it would be renewed once more.
        let settled = two_beats_after(&fake, || said(CONNECTED) == 3);
        let ran = until(tmp.path(), settled).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!((renewals(&fake), connects(&fake)), (2, 3));
        let seen = fake.seen.lock().unwrap();
        assert_eq!(seen.calls[1..], seen.issued[..]);
        assert_eq!(seen.renewals[1], seen.issued[0]);
    }

    #[tokio::test]
    async fn the_same_renewal_line_is_printed_again_only_after_a_success() {
        let ca = Arc::new(Ca::new());
        let unsettled = Renew::Refuse(Code::Unavailable, "session_unsettled");
        let script = vec![unsettled, Renew::IssueDue, unsettled];
        let (port, fake) = server(&ca, vec![welcoming()], script);
        let tmp = TempDir::new();
        enrolled_due(tmp.path(), &ca, port);
        let ran = until(tmp.path(), || renewals(&fake) == 4).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        let renewal: Vec<&str> = ran
            .lines
            .iter()
            .map(String::as_str)
            .filter(|l| *l != "connected to the control plane")
            .collect();
        assert_eq!(renewal, [renew::NOT_NOW, renew::RENEWED, renew::NOT_NOW]);
    }

    #[tokio::test]
    async fn a_renewal_call_ends_after_thirty_seconds_and_frees_the_lock() {
        let ca = Arc::new(Ca::new());
        let (port, fake) = server(&ca, vec![welcoming()], vec![Renew::Hang]);
        let tmp = TempDir::new();
        enrolled_due(tmp.path(), &ca, port);
        let used = state::load(tmp.path(), &tmp.path().join("identity"))
            .ok()
            .unwrap();
        let identity = Identity::from_pem(&used.cert_pem, &used.key_pem);
        let channel = enroll::connect(&used.url, &ca.der, Some(identity), CONNECT_LIMIT, |e| e)
            .await
            .unwrap();
        let mut call = std::pin::pin!(renew::renew(tmp.path(), &used, &ca.der, channel, None));
        let before = Instant::now();
        for _ in 0..500 {
            tokio::select! {
                _ = &mut call => panic!("the call ended"),
                () = tokio::time::sleep(Duration::from_millis(10)) => {}
            }
            if renewals(&fake) == 1 {
                break;
            }
        }
        assert_eq!(renewals(&fake), 1);
        assert!(identity::lock_enroll(tmp.path()).is_err());
        // A paused clock moves only as told, as long as nothing here waits.
        let recorded = Instant::now();
        tokio::time::pause();
        tokio::time::advance((before + Duration::from_secs(29)) - Instant::now()).await;
        let early = tokio::time::timeout(Duration::ZERO, &mut call).await;
        assert!(early.is_err(), "ended before 30 s");
        tokio::time::advance((recorded + Duration::from_millis(30_010)) - Instant::now()).await;
        let ended = tokio::time::timeout(Duration::ZERO, &mut call).await;
        assert!(matches!(ended, Ok(Answer::Soon(renew::NOT_NOW))));
        assert!(identity::lock_enroll(tmp.path()).is_ok());
    }

    /// Busy, or a lock file that cannot be opened.
    #[tokio::test]
    async fn a_renewal_that_is_skipped_for_the_lock_says_so() {
        let ca = Arc::new(Ca::new());
        let tmp = TempDir::new();
        enrolled_due(tmp.path(), &ca, 1);
        let used = state::load(tmp.path(), &tmp.path().join("identity"))
            .ok()
            .unwrap();
        // Never connected: the lock comes first.
        let channel = Channel::from_static("https://127.0.0.1:1").connect_lazy();
        let renewal = || renew::renew(tmp.path(), &used, &ca.der, channel.clone(), None);
        let lock = identity::lock_enroll(tmp.path()).ok().unwrap();
        assert!(matches!(renewal().await, Answer::Later(renew::LOCKED)));
        drop(lock);
        // A link to itself cannot be opened, also not by root.
        std::fs::remove_file(tmp.path().join("enroll.lock")).unwrap();
        std::os::unix::fs::symlink("enroll.lock", tmp.path().join("enroll.lock")).unwrap();
        assert!(matches!(renewal().await, Answer::Later(renew::LOCKED)));
    }

    /// The three points at which `store` can be cut (2.11); S is the old set, N the new one.
    #[tokio::test]
    async fn a_swap_cut_at_any_point_starts_a_renewal_daemon_with_a_usable_identity() {
        let ca = Arc::new(Ca::new());
        for cut in [
            "before identity/ moved",
            "between the renames",
            "after both",
        ] {
            let (port, fake) = server(&ca, vec![welcoming()], vec![Renew::Hang]);
            let tmp = TempDir::new();
            let other = TempDir::new();
            let new = enrolled(other.path(), &ca, port, 2999);
            let data = tmp.path();
            let old = enrolled_due(data, &ca, port);
            let path = |name: &str| data.join(name);
            let other = other.path().join("identity");
            let rename = |from: &Path, to: &Path| std::fs::rename(from, to).unwrap();
            match cut {
                "before identity/ moved" => rename(&other, &path("identity.new")),
                "between the renames" => {
                    rename(&path("identity"), &path("identity.old"));
                    rename(&other, &path("identity.new"));
                }
                _ => {
                    rename(&path("identity"), &path("identity.old"));
                    rename(&other, &path("identity"));
                }
            }
            let used = if cut == "before identity/ moved" {
                &old
            } else {
                &new
            };
            let expected = usize::from(used == &old);
            let ran = until(data, || {
                connects(&fake) == 1 && beats(&fake) >= 1 && renewals(&fake) == expected
            })
            .await;
            assert!(ran.result.is_ok(), "{cut}: {:?}", ran.result);
            assert_eq!(&fake.seen.lock().unwrap().calls[0], used, "{cut}");
            assert_eq!(&stored_cert(data), used, "{cut}");
            assert!(!path("identity.old").exists(), "{cut}");
            // S is due and renews again; N is not due.
            assert_eq!(renewals(&fake), expected, "{cut}");
        }
    }

    #[cfg(feature = "failpoints")]
    #[tokio::test]
    async fn the_renewal_failpoint_drops_every_certificate_before_it_is_written() {
        let ca = Arc::new(Ca::new());
        let (port, fake) = server(&ca, vec![welcoming()], vec![Renew::Issue]);
        let tmp = TempDir::new();
        enrolled_due(tmp.path(), &ca, port);
        let before = identity_bytes(tmp.path());
        let names = |name: &str| {
            name.ends_with("FAILPOINTS")
                .then(|| "daemon.renew_discard".into())
        };
        let ran = until_with(tmp.path(), &names, || renewals(&fake) == 2).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!(identity_bytes(tmp.path()), before);
        assert_eq!(
            ran.lines[1],
            "the new certificate was discarded (failpoint)"
        );
        assert_eq!(connects(&fake), 1);
    }

    /// Streams of old processes, in the order of their age.
    const A: Uuid = Uuid::from_u128(0xa);
    const B: Uuid = Uuid::from_u128(0xb);

    impl Fake {
        fn answer(
            &self,
            answer: impl FnMut(&[pb::PlatformEvent]) -> Option<control_message::Body> + Send + 'static,
        ) {
            *self.answer.lock().unwrap() = Box::new(answer);
        }
    }

    fn ack(stream: impl ToString, acked_seq: u64) -> control_message::Body {
        control_message::Body::EventAck(pb::EventAck {
            stream_id: stream.to_string(),
            acked_seq,
        })
    }

    fn ack_all(events: &[pb::PlatformEvent]) -> control_message::Body {
        let last = events.last().unwrap();
        ack(&last.stream_id, last.sequence)
    }

    fn rewind(stream: Uuid, from_seq: u64) -> control_message::Body {
        control_message::Body::StreamRewind(pb::StreamRewind {
            stream_id: stream.to_string(),
            from_seq,
        })
    }

    fn rejected(stream: Uuid, reason: &str, retry_after_ms: Option<u64>) -> control_message::Body {
        control_message::Body::Rejected(pb::Rejected {
            stream_id: stream.to_string(),
            seq: 1,
            reason: reason.to_owned(),
            retry_after_ms,
        })
    }

    /// What an earlier process of the node `node` left: `count` events in `stream`.
    fn left_by(data: &Path, node: u128, stream: Uuid, count: usize) {
        let spool = Spool::open(data, Uuid::from_u128(node), stream, u64::MAX);
        let events = vec![pb::PlatformEvent::default(); count];
        spool.ok().unwrap().0.append(events).unwrap();
    }

    fn stream_dir(data: &Path, stream: Uuid) -> std::path::PathBuf {
        data.join("spool").join(stream.to_string())
    }

    fn first_segment(data: &Path, stream: Uuid) -> Vec<u8> {
        std::fs::read(stream_dir(data, stream).join("00000000000000000001.seg")).unwrap()
    }

    /// The stream, first and last number of every batch that the fake has read.
    fn batches(fake: &Fake) -> Vec<(Uuid, u64, u64)> {
        let seen = fake.seen.lock().unwrap();
        let batch = |m: &daemon_message::Body| match m {
            daemon_message::Body::EventBatch(b) => {
                let (first, last) = (b.events.first()?, b.events.last()?);
                let stream = Uuid::parse_str(&first.stream_id).ok()?;
                Some((stream, first.sequence, last.sequence))
            }
            _ => None,
        };
        seen.messages.iter().filter_map(batch).collect()
    }

    /// The streams that each `Hello` named.
    fn hellos(fake: &Fake) -> Vec<Vec<(String, i32, u64)>> {
        let seen = fake.seen.lock().unwrap();
        let named = |m: &daemon_message::Body| match m {
            daemon_message::Body::Hello(h) => Some(
                h.spool_streams
                    .iter()
                    .map(|s| (s.stream_id.clone(), s.kind, s.last_seq))
                    .collect(),
            ),
            _ => None,
        };
        seen.messages.iter().filter_map(named).collect()
    }

    /// The capacity of each `Hello` and `Heartbeat`.
    fn capacities(fake: &Fake) -> Vec<Capacity> {
        let seen = fake.seen.lock().unwrap();
        let capacity = |m: &daemon_message::Body| match m {
            daemon_message::Body::Hello(h) => h.capacity.clone(),
            daemon_message::Body::Heartbeat(h) => h.capacity.clone(),
            _ => None,
        };
        seen.messages.iter().filter_map(capacity).collect()
    }

    /// An enrolled directory and a fake that welcomes every session.
    fn spooling() -> (Arc<Ca>, TempDir, Fake) {
        let ca = Arc::new(Ca::new());
        let (port, fake) = listen(&ca, ca.chain(), vec![welcoming()]);
        let tmp = TempDir::new();
        enrolled(tmp.path(), &ca, port, 2999);
        (ca, tmp, fake)
    }

    fn printed(part: &str) -> bool {
        LINES.with_borrow(|lines| lines.iter().any(|l| l.contains(part)))
    }

    #[tokio::test]
    async fn old_streams_are_sent_by_age_and_removed_when_acknowledged() {
        let (_ca, tmp, fake) = spooling();
        left_by(tmp.path(), 1, B, 600);
        left_by(tmp.path(), 1, A, 3);
        let ran = until(tmp.path(), || said(ALL_STORED) == 1 && beats(&fake) >= 1).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!(ran.lines, [CONNECTED, ALL_STORED]);
        assert_eq!(batches(&fake), [(A, 1, 3), (B, 1, 500), (B, 501, 600)]);
        let daemon = i32::from(pb::StreamKind::Daemon);
        let named = [(A.to_string(), daemon, 3), (B.to_string(), daemon, 600)];
        assert_eq!(hellos(&fake), [named]);
        assert!(!stream_dir(tmp.path(), A).exists());
        assert!(!stream_dir(tmp.path(), B).exists());
    }

    #[tokio::test]
    async fn nothing_is_deleted_without_an_ack_and_an_unanswered_batch_is_sent_again() {
        let ca = Arc::new(Ca::new());
        let step = Step::Stream(
            vec![control_message::Body::Welcome(pb::Welcome {
                heartbeat_interval_ms: 1_000,
                reconnect_backoff_max_ms: 1_000,
                event_ack_timeout_ms: 1_000,
                ..Default::default()
            })],
            None,
        );
        let (port, fake) = listen(&ca, ca.chain(), vec![step]);
        let tmp = TempDir::new();
        enrolled(tmp.path(), &ca, port, 2999);
        left_by(tmp.path(), 1, A, 3);
        let before = first_segment(tmp.path(), A);
        fake.answer(|_| None);
        let late = "the control plane did not answer a batch in time; next attempt in ";
        let ran = until(tmp.path(), || printed(late) && said(CONNECTED) == 2).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!(first_segment(tmp.path(), A), before);
        assert!(batches(&fake).iter().all(|b| *b == (A, 1, 3)));
        assert!(!ran.lines.iter().any(|l| l == ALL_STORED));

        fake.answer(|events| Some(ack_all(events)));
        let ran = until(tmp.path(), || said(ALL_STORED) == 1).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert!(!stream_dir(tmp.path(), A).exists());
    }

    /// Each way to hold the stream `A`: it stays on disk, and `B` behind it is sent.
    #[tokio::test]
    async fn a_held_stream_does_not_stop_the_next_one() {
        type Script = fn(usize, &[pb::PlatformEvent]) -> control_message::Body;
        let cases: [(&str, &str, usize, Script); 6] = [
            ("quota", HELD_QUOTA, 1, |_, _| {
                rejected(A, "stream_quota", Some(u64::MAX))
            }),
            ("owner", HELD_OWNER, 1, |_, _| {
                rejected(A, "stream_owner", None)
            }),
            ("unknown reason", HELD_REFUSED, 1, |_, _| {
                rejected(A, "zz9", Some(1))
            }),
            ("rewind below", HELD_BEHIND, 2, |n, _| match n {
                0 => ack(A, 2),
                _ => rewind(A, 1),
            }),
            ("no progress", HELD_STUCK, 1, |_, _| ack(A, 0)),
            ("damage", DAMAGED, 1, |_, events| ack_all(events)),
        ];
        for (case, line, sent, script) in cases {
            let (_ca, tmp, fake) = spooling();
            left_by(tmp.path(), 1, A, 3);
            left_by(tmp.path(), 1, B, 3);
            if case == "damage" {
                // The last byte of the last record.
                let path = stream_dir(tmp.path(), A).join("00000000000000000001.seg");
                let mut bytes = first_segment(tmp.path(), A);
                *bytes.last_mut().unwrap() ^= 1;
                std::fs::write(path, bytes).unwrap();
            }
            let before = first_segment(tmp.path(), A);
            let mut of_a = 0;
            fake.answer(move |events| {
                Some(if events[0].stream_id == A.to_string() {
                    of_a += 1;
                    script(of_a - 1, events)
                } else {
                    ack_all(events)
                })
            });
            let gone = two_beats_after(&fake, || !stream_dir(tmp.path(), B).exists());
            let ran = until(tmp.path(), gone).await;
            assert!(ran.result.is_ok(), "{case}: {:?}", ran.result);
            assert_eq!(first_segment(tmp.path(), A), before, "{case}");
            let health = capacities(&fake).pop().unwrap();
            let want = if case == "damage" { "degraded" } else { "ok" };
            assert_eq!(health.health, want, "{case}");
            assert!(health.health_reasons.is_empty(), "{case}");
            let of_a = batches(&fake).iter().filter(|b| b.0 == A).count();
            assert_eq!(of_a, sent, "{case}");
            let held = ran.lines.iter().filter(|l| *l == line).count();
            assert_eq!(held, 1, "{case}: {:?}", ran.lines);
            assert_eq!(ran.lines.len(), 2, "{case}: {:?}", ran.lines);
            let text = ran.lines.join("\n");
            for secret in [A.to_string(), B.to_string(), "zz9".to_owned()] {
                assert!(!text.contains(&secret), "{case}: {text}");
            }
        }
    }

    #[tokio::test]
    async fn a_held_stream_is_sent_again_after_the_wait_that_the_server_names() {
        let (_ca, tmp, fake) = spooling();
        left_by(tmp.path(), 1, A, 3);
        let times = Arc::new(Mutex::new(Vec::new()));
        let at = times.clone();
        fake.answer(move |events| {
            let mut at = at.lock().unwrap();
            at.push(std::time::Instant::now());
            Some(match at.len() {
                // Below the smallest wait of 1 s.
                1 => rejected(A, "stream_quota", Some(0)),
                _ => ack_all(events),
            })
        });
        let ran = until(tmp.path(), || said(ALL_STORED) == 1).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!(ran.lines, [CONNECTED, HELD_QUOTA, ALL_STORED]);
        let times = times.lock().unwrap();
        assert!(times[1] - times[0] >= Duration::from_millis(1_000));
    }

    /// Also a number that would acknowledge a part or all of the batch: nothing is deleted.
    #[tokio::test]
    async fn a_rewind_holds_the_stream_and_deletes_nothing() {
        for from in [0, 1, 3, 6, 7, u64::MAX] {
            let (_ca, tmp, fake) = spooling();
            left_by(tmp.path(), 1, A, 5);
            left_by(tmp.path(), 1, B, 3);
            let before = first_segment(tmp.path(), A);
            fake.answer(move |events| {
                Some(if events[0].stream_id == A.to_string() {
                    rewind(A, from)
                } else {
                    ack_all(events)
                })
            });
            let gone = two_beats_after(&fake, || !stream_dir(tmp.path(), B).exists());
            let ran = until(tmp.path(), gone).await;
            assert_eq!(ran.lines, [CONNECTED, HELD_BEHIND], "{from}");
            assert_eq!(batches(&fake), [(A, 1, 5), (B, 1, 3)], "{from}");
            assert_eq!(first_segment(tmp.path(), A), before, "{from}");
        }
    }

    #[tokio::test]
    async fn an_answer_that_is_not_one_to_the_batch_ends_the_session_and_deletes_nothing() {
        for answer in [
            ack(B, 3),
            rewind(B, 1),
            rejected(B, "stream_owner", None),
            welcome(1_000, 1_000),
        ] {
            let (_ca, tmp, fake) = spooling();
            left_by(tmp.path(), 1, A, 3);
            let before = first_segment(tmp.path(), A);
            let case = format!("{answer:?}");
            fake.answer(move |_| Some(answer.clone()));
            let lost = "the connection was lost; next attempt in ";
            let ran = until(tmp.path(), || printed(lost)).await;
            assert!(ran.result.is_ok(), "{case}: {:?}", ran.result);
            assert_eq!(first_segment(tmp.path(), A), before, "{case}");
            // The next attempt can come before the stop: more lines, but of these two only.
            assert_eq!(ran.lines[0], CONNECTED, "{case}");
            assert!(ran.lines[1].starts_with(lost), "{case}: {:?}", ran.lines);
            let other = |l: &String| l != CONNECTED && !l.starts_with(lost);
            assert!(!ran.lines.iter().any(other), "{case}: {:?}", ran.lines);
        }
    }

    /// The server holds number 3 of `A` and it cannot be read here: damaged, or cleanly gone.
    #[tokio::test]
    async fn an_ack_above_the_last_number_of_an_old_stream_is_damage() {
        for case in ["damaged", "missing tail"] {
            let (_ca, tmp, fake) = spooling();
            left_by(tmp.path(), 1, A, 3);
            left_by(tmp.path(), 1, B, 3);
            let path = stream_dir(tmp.path(), A).join("00000000000000000001.seg");
            let mut bytes = first_segment(tmp.path(), A);
            if case == "damaged" {
                *bytes.last_mut().unwrap() ^= 1;
            } else {
                // Three records of one length: the file ends after the second.
                bytes.truncate(bytes.len() / 3 * 2);
            }
            std::fs::write(path, &bytes).unwrap();
            fake.answer(|events| {
                Some(if events[0].stream_id == A.to_string() {
                    ack(A, 3)
                } else {
                    ack_all(events)
                })
            });
            let gone = two_beats_after(&fake, || !stream_dir(tmp.path(), B).exists());
            let ran = until(tmp.path(), gone).await;
            // Damage in a record is known at the start, a missing tail only with the ack.
            let want = if case == "damaged" {
                [DAMAGED, CONNECTED]
            } else {
                [CONNECTED, DAMAGED]
            };
            assert_eq!(ran.lines, want, "{case}");
            assert_eq!(batches(&fake), [(A, 1, 2), (B, 1, 3)], "{case}");
            assert_eq!(first_segment(tmp.path(), A), bytes, "{case}");
            let health = capacities(&fake).pop().unwrap().health;
            assert_eq!(health, "degraded", "{case}");
        }
    }

    /// The own stream too: the session goes on, the stream takes no more events, and the old
    /// streams are still sent. Also when its damage was known before the answer.
    #[test]
    fn an_ack_above_the_last_number_of_the_own_stream_is_damage_too() {
        for already in [false, true] {
            let tmp = TempDir::new();
            left_by(tmp.path(), 1, A, 1);
            let (own, node) = (Uuid::from_u128(0xc), Uuid::from_u128(1));
            let mut spool = Spool::open(tmp.path(), node, own, u64::MAX).ok().unwrap().0;
            spool.append(vec![pb::PlatformEvent::default(); 2]).unwrap();
            let path = stream_dir(tmp.path(), own).join("00000000000000000001.seg");
            let mut bytes = first_segment(tmp.path(), own);
            if already {
                *bytes.last_mut().unwrap() ^= 1;
                std::fs::write(&path, &bytes).unwrap();
                assert_eq!(spool.batch(own).len(), 1);
                assert!(spool.gauge().damaged());
            }
            let declared = spool.declared();
            let mut outbox = Outbox::new(spool, false);
            let flight = Flight {
                stream: own,
                first: 1,
                deadline: Instant::now(),
            };
            assert!(outbox.answered(&|_| {}, &flight, &ack(own, 3)), "{already}");
            assert!(outbox.gauge.damaged(), "{already}");
            let readable = if already { 1 } else { 2 };
            {
                let mut spool = outbox.spool.lock().unwrap();
                assert_eq!(spool.position(own), (readable, readable));
                assert_eq!(first_segment(tmp.path(), own), bytes, "{already}");
                let more = spool.append(vec![pb::PlatformEvent::default()]);
                assert!(more.is_err(), "{already}");
            }
            let Turn::Batch(next, _) = outbox.next(&declared) else {
                panic!("no batch");
            };
            assert_eq!(next, A);
        }
    }

    #[tokio::test]
    async fn a_renewal_during_a_batch_sends_it_again() {
        let ca = Arc::new(Ca::new());
        let (port, fake) = server(&ca, vec![welcoming()], vec![Renew::Issue]);
        let tmp = TempDir::new();
        enrolled_due(tmp.path(), &ca, port);
        left_by(tmp.path(), 1, A, 3);
        // The first session never gets an answer: only the renewal ends it.
        let seen = fake.seen.clone();
        fake.answer(move |events| (seen.lock().unwrap().calls.len() > 1).then(|| ack_all(events)));
        let ran = until(tmp.path(), || said(ALL_STORED) == 1).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!(
            ran.lines,
            [CONNECTED, renew::RENEWED, CONNECTED, ALL_STORED]
        );
        let named = [(A.to_string(), i32::from(pb::StreamKind::Daemon), 3)];
        assert_eq!(hellos(&fake), [named.clone(), named]);
        assert_eq!(batches(&fake).last(), Some(&(A, 1, 3)));
        let ids = boot_ids(&fake);
        assert_eq!(ids[0], ids[1]);
    }

    #[tokio::test]
    async fn the_spool_of_another_node_is_moved_aside_at_the_start_and_not_sent() {
        let (_ca, tmp, fake) = spooling();
        left_by(tmp.path(), 9, A, 3);
        let ran = until(tmp.path(), || beats(&fake) >= 1).await;
        let moved = "the spool of another node was moved aside";
        assert_eq!(ran.lines, [moved, CONNECTED]);
        assert!(batches(&fake).is_empty());
        assert_eq!(hellos(&fake), [Vec::new()]);
        let aside = tmp.path().join(format!("spool-{}", Uuid::from_u128(9)));
        assert!(aside.join(A.to_string()).exists());
    }

    /// The test variables of `failpoint.rs`; their names are built here, as its scan asks.
    #[cfg(feature = "failpoints")]
    fn hook(
        events: &'static str,
        cap: &'static str,
    ) -> impl Fn(&str) -> Option<std::ffi::OsString> {
        move |name: &str| {
            let is = |end: &str| name.ends_with(end);
            if is("EMIT_EVENTS") {
                Some(events.into())
            } else if is("SPOOL_CAP_BYTES") {
                Some(cap.into())
            } else {
                None
            }
        }
    }

    #[cfg(feature = "failpoints")]
    #[tokio::test]
    async fn the_test_hook_appends_daemon_events_before_the_first_connection() {
        let (_ca, tmp, fake) = spooling();
        let got = Arc::new(Mutex::new(Vec::new()));
        let keep = got.clone();
        fake.answer(move |events| {
            keep.lock().unwrap().extend_from_slice(events);
            Some(ack_all(events))
        });
        let env = hook("3:10", "1000000");
        let ran = until_with(tmp.path(), &env, || said(ALL_STORED) == 1).await;
        let appended = "3 test events are in the spool";
        assert_eq!(ran.lines, [appended, CONNECTED, ALL_STORED]);
        assert!(hellos(&fake)[0].is_empty(), "the own stream is not named");
        let events = got.lock().unwrap().clone();
        assert_eq!(events.len(), 3);
        for event in events {
            assert_eq!(event.stream_id, boot_ids(&fake)[0]);
            assert_eq!(Some(&event.correlation_id), event.workflow_run_id.as_ref());
            assert_eq!(event.node_id, Some(Uuid::from_u128(1).to_string()));
            assert_eq!(event.fence, Some(1));
            let event =
                wb_proto::convert::event_from_proto(event, wb_domain::event::StreamKind::Daemon)
                    .unwrap();
            let wb_domain::event::EventPayload::ExecutionFailed(failed) = event.payload() else {
                panic!("{event:?}");
            };
            assert_eq!(failed.error.message.len(), 10);
        }
    }

    #[cfg(feature = "failpoints")]
    #[tokio::test]
    async fn test_events_that_do_not_fit_end_run() {
        let (_ca, tmp, fake) = spooling();
        let env = hook("3:10", "100");
        let ran = until_with(tmp.path(), &env, || false).await;
        assert!(
            matches!(&ran.result, Err(Failure::Failed(m)) if m.ends_with("do not fit in the spool")),
            "{:?}",
            ran.result
        );
        assert_eq!(connects(&fake), 0);
        assert!(!tmp.path().join("spool").exists());
    }

    #[cfg(feature = "failpoints")]
    #[tokio::test]
    async fn a_spool_above_80_percent_says_so_and_takes_no_workers() {
        for (cap, high) in [("200000", true), ("1000000", false)] {
            let (_ca, tmp, fake) = spooling();
            fake.answer(|_| None);
            let env = hook("120:1000", cap);
            let ran = until_with(tmp.path(), &env, || beats(&fake) >= 1).await;
            assert!(ran.result.is_ok(), "{:?}", ran.result);
            let capacities = capacities(&fake);
            assert!(capacities.len() >= 2, "Hello and Heartbeat");
            for capacity in capacities {
                let want: (&str, &[&str], u32) = if high {
                    ("degraded", &["spool_high"], 0)
                } else {
                    ("ok", &[], 1)
                };
                let got: Vec<&str> = capacity.health_reasons.iter().map(String::as_str).collect();
                assert_eq!((&capacity.health[..], &got[..], capacity.max_workers), want);
                let percent = capacity.spool_used_percent;
                assert_eq!(percent > 80, high, "{percent}");
                assert!(percent > 10, "{percent}");
            }
        }
    }

    #[cfg(feature = "failpoints")]
    #[tokio::test]
    async fn the_own_stream_waits_for_the_quota_and_heartbeats_go_on() {
        let (_ca, tmp, fake) = spooling();
        fake.answer(|events| {
            let own = Uuid::parse_str(&events[0].stream_id).unwrap();
            Some(rejected(own, "stream_quota", Some(3_600_000)))
        });
        let env = hook("2", "1000000");
        let held = two_beats_after(&fake, || said(HELD_QUOTA) == 1);
        let ran = until_with(tmp.path(), &env, held).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!(batches(&fake).len(), 1);
        assert_eq!(connects(&fake), 1);
        let own = Uuid::parse_str(&boot_ids(&fake)[0]).unwrap();
        assert!(!first_segment(tmp.path(), own).is_empty());
    }

    fn command() -> control_message::Body {
        control_message::Body::Command(pb::Command {
            command_id: Uuid::from_u128(5).to_string(),
            command_type: pb::CommandType::DispatchTask.into(),
            payload: Some(pb::command::Payload::DispatchTask(Default::default())),
            ..Default::default()
        })
    }

    const LOST: &str = "the connection was lost; next attempt in ";

    /// 10.1: only the test feed starts a worker. A command of the server ends the session, with a
    /// batch in flight too.
    #[tokio::test]
    async fn a_dispatch_from_the_server_ends_the_session_and_nothing_starts() {
        for in_flight in [false, true] {
            let ca = Arc::new(Ca::new());
            let mut send = vec![welcome(60_000, 1_000)];
            if !in_flight {
                send.push(command());
            }
            let (port, fake) = listen(&ca, ca.chain(), vec![Step::Stream(send, None)]);
            let tmp = TempDir::new();
            enrolled(tmp.path(), &ca, port, 2999);
            if in_flight {
                left_by(tmp.path(), 1, A, 1);
                fake.answer(|_| Some(command()));
            }
            let idle = Arc::default();
            let ran = until_idle(tmp.path(), &|_| None, &idle, || printed(LOST)).await;
            assert!(ran.result.is_ok(), "{:?}", ran.result);
            assert!(idle.setup.lock().unwrap().as_ref().unwrap().feed.is_none());
            for folder in ["work", "workers"] {
                assert!(!tmp.path().join(folder).exists(), "{folder}");
            }
            assert_eq!(stream_dir(tmp.path(), A).exists(), in_flight);
        }
    }

    #[test]
    fn only_an_answer_to_the_batch_in_flight_is_taken() {
        let flight = Flight {
            stream: A,
            first: 1,
            deadline: Instant::now(),
        };
        for own in [ack(A, 1), rewind(A, 1), rejected(A, "x", None)] {
            assert!(answers(&flight, &own));
        }
        for other in [
            ack(B, 1),
            rewind(B, 1),
            rejected(B, "x", None),
            command(),
            welcome(1, 1),
        ] {
            assert!(!answers(&flight, &other));
        }
    }

    /// Holds the lock of the spool on its own thread until told, at most 10 s: a daemon that waited
    /// for it would stand still, and the test would not hang for ever.
    fn hold(spool: Arc<Mutex<Spool>>) -> std::sync::mpsc::Sender<()> {
        let (release, released) = std::sync::mpsc::channel();
        let (locked, ready) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _spool = spool.lock().unwrap();
            let _ = locked.send(());
            let _ = released.recv_timeout(Duration::from_secs(10));
        });
        ready.recv().unwrap();
        release
    }

    /// `Hello` waits for the streams it names; the wait stops no stop signal.
    #[tokio::test]
    async fn a_stop_is_heard_while_hello_waits_for_the_spool() {
        let (_ca, tmp, fake) = spooling();
        let idle: Arc<Idle> = Arc::default();
        let held = Arc::new(Mutex::new(None));
        let holder = Arc::clone(&held);
        LINES.take();
        let (stop, mut signals) = mpsc::channel(2);
        let start = supervised(&idle);
        let supervise = move |setup: Setup| {
            *holder.lock().unwrap() = Some(hold(Arc::clone(&setup.spool)));
            start(setup)
        };
        let started = std::time::Instant::now();
        let serving = serve(tmp.path(), &|_| None, &mut signals, &|_| {}, supervise);
        let driver = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let _ = stop.send(()).await;
            std::future::pending::<()>().await;
        };
        let result = tokio::select! {
            result = serving => result,
            () = driver => unreachable!(),
        };
        assert!(result.is_ok(), "{result:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(connects(&fake), 0, "no Hello without the streams");
        assert_eq!(idle.stops(), ["stopped"]);
    }

    #[tokio::test]
    async fn heartbeats_go_on_while_an_answer_waits_for_the_spool() {
        let ca = Arc::new(Ca::new());
        let step = Step::Stream(vec![welcome(1_000, 1_000)], None);
        let (port, fake) = listen(&ca, ca.chain(), vec![step]);
        let tmp = TempDir::new();
        enrolled(tmp.path(), &ca, port, 2999);
        // Two batches.
        left_by(tmp.path(), 1, A, 600);
        let idle: Arc<Idle> = Arc::default();
        let holder = Arc::new(Mutex::new(None));
        let (server_idle, server_holder) = (Arc::clone(&idle), Arc::clone(&holder));
        fake.answer(move |events| {
            // Before the first answer leaves.
            if events[0].sequence == 1 {
                *server_holder.lock().unwrap() = Some(hold(server_idle.spool().unwrap()));
            }
            Some(ack_all(events))
        });
        let seen = std::cell::Cell::new(None);
        let done = || {
            let held = holder.lock().unwrap().is_some();
            if held && seen.get().is_none() {
                seen.set(Some(beats(&fake)));
            }
            if held && seen.get().is_some_and(|n| beats(&fake) >= n + 2) {
                // Still held: nothing more was sent, and nothing was deleted.
                if let Some(release) = holder.lock().unwrap().take() {
                    assert_eq!(batches(&fake), [(A, 1, 500)]);
                    assert!(stream_dir(tmp.path(), A).exists());
                    release.send(()).unwrap();
                }
            }
            said(ALL_STORED) == 1
        };
        let started = std::time::Instant::now();
        let ran = until_idle(tmp.path(), &|_| None, &idle, done).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert!(
            started.elapsed() < Duration::from_secs(9),
            "the release, not the limit"
        );
        assert_eq!(batches(&fake), [(A, 1, 500), (A, 501, 600)]);
        assert_eq!(ran.lines, [CONNECTED, ALL_STORED]);
    }

    #[tokio::test]
    async fn a_worker_stream_is_not_declared_and_not_sent() {
        let (_ca, tmp, fake) = spooling();
        left_by(tmp.path(), 1, A, 1);
        let worker = Uuid::from_u128(0x71);
        let spool = Spool::open(tmp.path(), Uuid::from_u128(1), B, u64::MAX);
        let spool = Mutex::new(spool.ok().unwrap().0);
        let mut stream = WorkerStream::create(&spool, worker, Uuid::from_u128(7)).unwrap();
        let event = pb::PlatformEvent {
            stream_id: worker.to_string(),
            sequence: 1,
            ..Default::default()
        };
        stream.append(&[event]).unwrap();
        let ran = until(tmp.path(), two_beats_after(&fake, || said(ALL_STORED) == 1)).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        let daemon = i32::from(pb::StreamKind::Daemon);
        assert_eq!(hellos(&fake), [[(A.to_string(), daemon, 1)]]);
        assert_eq!(batches(&fake), [(A, 1, 1)]);
        assert!(stream_dir(tmp.path(), worker).exists());
    }

    #[tokio::test]
    async fn every_end_of_the_sessions_stops_the_workers_once() {
        let refused = |code, reason| Step::Call(code, reason);
        // Disabled, enroll again, and a signal: only the first two end by themselves.
        for (step, calls) in [
            (
                refused(Code::PermissionDenied, "node_disabled"),
                &["disabled", LAST][..],
            ),
            (
                refused(Code::Unauthenticated, "certificate_superseded"),
                &["stopped", LAST][..],
            ),
            (welcoming(), &["stopped"][..]),
        ] {
            let ca = Arc::new(Ca::new());
            // A lost session first: it is no end.
            let first = refused(Code::Unavailable, "unavailable");
            let (port, fake) = listen(&ca, ca.chain(), vec![first, step]);
            let tmp = TempDir::new();
            enrolled(tmp.path(), &ca, port, 2999);
            let idle = Arc::default();
            let done = || said(CONNECTED) == 1 && beats(&fake) >= 1;
            let ran = until_idle(tmp.path(), &|_| None, &idle, done).await;
            assert_eq!(connects(&fake), 2, "{:?}", ran.result);
            assert_eq!(idle.stops(), calls);
        }
    }

    /// The real supervisor, not the stub: the last pass reaches it.
    #[tokio::test]
    async fn after_enroll_again_the_leftovers_are_gone() {
        let ca = Arc::new(Ca::new());
        let step = Step::Call(Code::Unauthenticated, "certificate_superseded");
        let (port, _fake) = listen(&ca, ca.chain(), vec![step]);
        let tmp = TempDir::new();
        enrolled(tmp.path(), &ca, port, 2999);
        let left = tmp.path().join("work/left-over");
        let late = left.clone();
        let supervise = move |setup| {
            let supervisor = Supervisor::start(setup)?;
            // Noted after the first pass of the sweep: only the last pass can take it now.
            std::thread::sleep(Duration::from_millis(500));
            std::fs::create_dir_all(&late).unwrap();
            supervisor.leave("left-over");
            Ok(Arc::new(supervisor) as Arc<dyn Workers>)
        };
        let (_stop, mut signals) = mpsc::channel(2);
        let serving = serve(tmp.path(), &|_| None, &mut signals, &|_| {}, supervise);
        let result = tokio::time::timeout(HANG, serving)
            .await
            .expect("serve did not end");
        assert!(
            matches!(result, Err(Failure::ReenrollRequired)),
            "{result:?}"
        );
        assert!(!left.exists(), "the last pass did not run");
    }

    #[tokio::test]
    async fn a_signal_ends_the_wait_for_the_workers() {
        // Once after the sessions ended by themselves, once after a first signal.
        for by_signal in [false, true] {
            let ca = Arc::new(Ca::new());
            let step = if by_signal {
                welcoming()
            } else {
                Step::Call(Code::PermissionDenied, "node_disabled")
            };
            let (port, fake) = listen(&ca, ca.chain(), vec![step]);
            let tmp = TempDir::new();
            enrolled(tmp.path(), &ca, port, 2999);
            let idle: Arc<Idle> = Arc::default();
            idle.hang.store(true, Ordering::Relaxed);
            let (stop, mut signals) = mpsc::channel(2);
            let serving = serve(
                tmp.path(),
                &|_| None,
                &mut signals,
                &|_| {},
                supervised(&idle),
            );
            let driver = async {
                if by_signal {
                    while beats(&fake) == 0 {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    let _ = stop.send(()).await;
                }
                while idle.stops().is_empty() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                // The wait is on: nothing ends it but the next signal.
                tokio::time::sleep(Duration::from_millis(300)).await;
                let _ = stop.send(()).await;
                std::future::pending::<()>().await;
            };
            let started = std::time::Instant::now();
            let result = tokio::time::timeout(HANG, async {
                tokio::select! {
                    result = serving => result,
                    () = driver => unreachable!(),
                }
            })
            .await
            .expect("the signal did not end the wait");
            assert!(started.elapsed() >= Duration::from_millis(300));
            assert_eq!(result.is_ok(), by_signal, "the code stays: {result:?}");
        }
    }

    #[tokio::test]
    async fn a_signal_ends_the_last_deletion_pass() {
        let ca = Arc::new(Ca::new());
        let step = Step::Call(Code::PermissionDenied, "node_disabled");
        let (port, _fake) = listen(&ca, ca.chain(), vec![step]);
        let tmp = TempDir::new();
        enrolled(tmp.path(), &ca, port, 2999);
        let idle: Arc<Idle> = Arc::default();
        idle.hang_last.store(true, Ordering::Relaxed);
        let (stop, mut signals) = mpsc::channel(2);
        let serving = serve(
            tmp.path(),
            &|_| None,
            &mut signals,
            &|_| {},
            supervised(&idle),
        );
        let started = std::time::Instant::now();
        let driver = async {
            while !idle.stops().contains(&LAST) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            // The daemon waits for the pass: nothing ends it but the signal.
            tokio::time::sleep(Duration::from_millis(300)).await;
            let _ = stop.send(()).await;
            std::future::pending::<()>().await;
        };
        let result = tokio::time::timeout(HANG, async {
            tokio::select! {
                result = serving => result,
                () = driver => unreachable!(),
            }
        })
        .await
        .expect("the signal did not end the pass");
        assert!(matches!(result, Err(Failure::NodeDisabled)), "{result:?}");
        // Also against a pass on the runtime thread, which the timeout above cannot cut.
        assert!(started.elapsed() >= Duration::from_millis(300));
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    /// The start-up work kills what a crash left and deletes folders: it can take long.
    #[tokio::test]
    async fn a_signal_during_the_start_up_work_ends_the_daemon() {
        let (_ca, tmp, fake) = spooling();
        let (stop, mut signals) = mpsc::channel(2);
        let (entered, started_up) = oneshot::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let supervise = move |_| {
            let _ = entered.send(());
            let _ = released.recv_timeout(Duration::from_secs(10));
            Ok(Arc::new(Idle::default()) as Arc<dyn Workers>)
        };
        let started = std::time::Instant::now();
        let serving = serve(tmp.path(), &|_| None, &mut signals, &|_| {}, supervise);
        let driver = async {
            let _ = started_up.await;
            let _ = stop.send(()).await;
            std::future::pending::<()>().await;
        };
        let result = tokio::select! {
            result = serving => result,
            () = driver => unreachable!(),
        };
        assert!(result.is_ok(), "{result:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(connects(&fake), 0);
        drop(release);
    }

    #[tokio::test]
    async fn a_signal_that_ends_the_wait_does_not_wait_for_enroll() {
        let ca = Arc::new(Ca::new());
        let step = Step::Call(Code::Unauthenticated, "certificate_superseded");
        let (port, _fake) = listen(&ca, ca.chain(), vec![step]);
        let tmp = TempDir::new();
        enrolled(tmp.path(), &ca, port, 2999);
        let idle: Arc<Idle> = Arc::default();
        idle.hang.store(true, Ordering::Relaxed);
        let (stop, mut signals) = mpsc::channel(2);
        let serving = serve(
            tmp.path(),
            &|_| None,
            &mut signals,
            &|_| {},
            supervised(&idle),
        );
        let signalled = std::cell::Cell::new(None);
        let driver = async {
            while idle.stops().is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            // As an `enroll` that runs now would.
            let _enroll = identity::lock_enroll(tmp.path()).ok().unwrap();
            signalled.set(Some(std::time::Instant::now()));
            let _ = stop.send(()).await;
            std::future::pending::<()>().await;
        };
        let result = tokio::select! {
            result = serving => result,
            () = driver => unreachable!(),
        };
        assert!(
            matches!(result, Err(Failure::ReenrollRequired)),
            "{result:?}"
        );
        assert!(signalled.get().unwrap().elapsed() < Duration::from_secs(2));
    }

    /// A process of its own: the lock stays with it, and so do its signal handlers.
    #[test]
    fn run_keeps_the_lock_until_the_process_ends() {
        const CHILD: &str = "DAEMON_RUN_CHILD";
        if let Some(data) = std::env::var_os(CHILD) {
            let data = PathBuf::from(data);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let ran = runtime.block_on(run(&data, &|_| None));
            assert!(ran.is_err(), "not enrolled");
            assert_eq!(identity::daemon_process(&data), "running");
            return;
        }
        let tmp = TempDir::new();
        let name = std::thread::current().name().unwrap().to_owned();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name])
            .env(CHILD, tmp.path())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && said.contains("1 passed"),
            "{said}"
        );
    }

    #[test]
    fn the_worker_is_looked_for_next_to_the_file_and_not_next_to_a_link() {
        let tmp = TempDir::new();
        let real = tmp.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("wb-daemon"), "").unwrap();
        let link = tmp.path().join("wb-daemon");
        std::os::unix::fs::symlink(real.join("wb-daemon"), &link).unwrap();
        let beside = std::fs::canonicalize(&real).unwrap().join("wb-worker");
        assert_eq!(worker_beside(&link).unwrap(), beside);
    }

    /// The worker and each agent binary: a program that others can change ends the start.
    #[tokio::test]
    async fn a_program_that_others_can_change_ends_the_start() {
        let (_ca, tmp, fake) = spooling();
        let open = tmp.path().join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
        std::fs::write(open.join("agent"), "").unwrap();
        let toml = tmp.path().join("daemon.toml");
        let configure = |binary: &Path| {
            let text = format!("[adapters.fake-one]\nbinary = \"{}\"\n", binary.display());
            std::fs::write(&toml, text).unwrap();
            std::fs::set_permissions(&toml, std::fs::Permissions::from_mode(0o600)).unwrap();
        };
        let refused = |ran: &Ran| matches!(&ran.result, Err(Failure::Config(why)) if why.contains("others can change it"));
        configure(&open.join("agent"));
        let ran = until(tmp.path(), || false).await;
        assert!(refused(&ran), "{:?}", ran.result);
        // Only a test build can be given another worker.
        #[cfg(feature = "failpoints")]
        {
            configure(Path::new("/bin/sh"));
            let feed = tmp.path().join("feed");
            std::fs::write(&feed, "").unwrap();
            std::fs::set_permissions(&feed, std::fs::Permissions::from_mode(0o600)).unwrap();
            // A worker that is not there yet, in a folder where anybody can put one.
            let worker = open.join("wb-worker");
            let env = |name: &str| {
                if name.ends_with("TEST_FEED") {
                    Some(feed.clone().into())
                } else {
                    name.ends_with("TEST_WORKER_BIN")
                        .then(|| worker.clone().into())
                }
            };
            let ran = until_with(tmp.path(), &env, || false).await;
            assert!(refused(&ran), "{:?}", ran.result);
        }
        assert_eq!(connects(&fake), 0);
    }

    #[test]
    fn the_soft_limit_is_raised_as_far_as_is_needed_and_no_further() {
        // `(current, maximum)` before, what `set` does, and the limit that is asked for.
        let run = |current, maximum, sets: bool| {
            let now = std::cell::Cell::new(Rlimit { current, maximum });
            let asked = std::cell::Cell::new(None);
            let result = enough_descriptors(
                2,
                || now.get(),
                |limit| {
                    asked.set(limit.current);
                    if !sets {
                        return Err(rustix::io::Errno::INVAL);
                    }
                    now.set(limit);
                    Ok(())
                },
            );
            let why = match result {
                Err(Failure::Config(why)) => why,
                Err(_) => panic!("another failure"),
                Ok(()) => String::new(),
            };
            (asked.get(), why)
        };
        // 256 + 160 x 2 = 576.
        assert_eq!(run(Some(576), Some(576), true), (None, String::new()));
        assert_eq!(run(None, None, true), (None, String::new()));
        assert_eq!(run(Some(575), Some(4096), true), (Some(576), String::new()));
        assert_eq!(run(Some(10), None, true), (Some(576), String::new()));
        for (current, maximum, sets, asked, has) in [
            (10, Some(575), true, 575, 575),
            (10, Some(4096), false, 576, 10),
        ] {
            let (got, why) = run(Some(current), maximum, sets);
            assert_eq!(got, Some(asked));
            let want = format!("is {has}, and max_workers = 2 needs 576");
            assert!(why.contains(&want) && why.contains("daemon.toml"), "{why}");
        }
    }

    /// The limit is one of the process, so this test runs itself in a process with a low one.
    #[tokio::test]
    async fn a_daemon_raises_its_limit_or_does_not_start() {
        const CHILD: &str = "WB_UNIT_DESCRIPTORS";
        let Ok(case) = std::env::var(CHILD) else {
            // Soft and hard limit below the 416 of one worker; then only the soft one.
            for (case, limit) in [("hard", "ulimit -n 300"), ("soft", "ulimit -S -n 300")] {
                let name = "session::tests::a_daemon_raises_its_limit_or_does_not_start";
                let out = std::process::Command::new("/bin/sh")
                    .args(["-c", &format!("{limit} && exec \"$0\" \"$@\"")])
                    .arg(std::env::current_exe().unwrap())
                    .args(["--exact", name, "--nocapture"])
                    .env(CHILD, case)
                    .output()
                    .unwrap();
                let printed = String::from_utf8_lossy(&out.stdout);
                assert!(
                    out.status.success() && printed.contains("1 passed"),
                    "{case}: {printed}{}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            return;
        };
        let (_ca, tmp, fake) = spooling();
        let done = || beats(&fake) >= 1;
        let ran = until_with(tmp.path(), &|_| None, done).await;
        if case == "hard" {
            assert!(
                matches!(&ran.result, Err(Failure::Config(why)) if why.contains("is 300, ")),
                "{:?}",
                ran.result
            );
            assert_eq!(connects(&fake), 0);
        } else {
            assert!(ran.result.is_ok(), "{:?}", ran.result);
            assert_eq!(getrlimit(Resource::Nofile).current, Some(416));
        }
    }

    #[tokio::test]
    async fn daemon_toml_and_the_supervisor_give_the_capacity() {
        let (_ca, tmp, fake) = spooling();
        let toml = tmp.path().join("daemon.toml");
        std::fs::write(&toml, "max_workers = 3\n").unwrap();
        std::fs::set_permissions(&toml, std::fs::Permissions::from_mode(0o600)).unwrap();
        let idle: Arc<Idle> = Arc::default();
        idle.running.store(2, Ordering::Relaxed);
        let done = || beats(&fake) >= 1;
        let ran = until_idle(tmp.path(), &|_| None, &idle, done).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        for capacity in &capacities(&fake)[..2] {
            assert_eq!((capacity.max_workers, capacity.running_workers), (3, 2));
        }
        {
            let setup = idle.setup.lock().unwrap();
            let setup = setup.as_ref().unwrap();
            assert_eq!(setup.max_workers, 3);
            assert_eq!(setup.worker.file_name().unwrap(), "wb-worker");
            assert!(setup.worker.is_absolute() && setup.data == tmp.path());
        }

        // A refused file ends the start before any connection.
        std::fs::write(&toml, "max_workers = 3\nx = 1\n").unwrap();
        let before = connects(&fake);
        let ran = until(tmp.path(), || false).await;
        assert!(
            matches!(&ran.result, Err(Failure::Config(why)) if why.contains("line 2")),
            "{:?}",
            ran.result
        );
        assert_eq!(connects(&fake), before);
    }

    #[test]
    fn the_granted_projects_are_one_capability() {
        assert!(consented(&[]).is_none());
        let ids = [Uuid::from_u128(1), Uuid::from_u128(2)];
        let capability = consented(&ids).unwrap();
        assert_eq!(capability.key, "consent/projects");
        let told = serde_json::to_value(capability.value.unwrap()).unwrap();
        assert_eq!(told, serde_json::json!(ids.map(|id| id.to_string())));
    }

    /// WB-010 part C, section 4: a grant is written while a session runs, and no signal follows.
    #[tokio::test]
    async fn a_grant_is_reported_at_the_next_beat() {
        let (_ca, tmp, fake) = spooling();
        let granted = || {
            reports(&fake)
                .iter()
                .any(|r| r.iter().any(|k| k == "consent/projects"))
        };
        let done = || {
            let file = tmp.path().join("grants.toml");
            if beats(&fake) >= 1 && !file.exists() {
                grant(tmp.path());
            }
            granted() && beats(&fake) >= 4
        };
        let ran = until(tmp.path(), done).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert!(!hello_keys(&fake).iter().any(|k| k == "consent/projects"));
        // Once: an unchanged set is not sent again.
        assert_eq!(reports(&fake).len(), 1, "{:?}", reports(&fake));
    }

    /// Grants one project, as `wb-daemon grant` does: a new file under the name.
    fn grant(data: &Path) {
        let grant = "[project.00000000-0000-0000-0000-000000000004]\npath = \"/srv/r\"\n\
                     granted_at = \"2026-12-25T00:00:00.000000Z\"\nuser = 0\n\
                     scope = \"policy\"\n";
        let new = data.join("grants.new");
        std::fs::write(&new, grant).unwrap();
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::rename(new, data.join("grants.toml")).unwrap();
    }

    async fn within(what: &str, holds: impl Fn() -> bool) {
        let started = Instant::now();
        while started.elapsed() < HANG {
            if holds() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("not within {HANG:?}: {what}");
    }

    /// WB-010 part C, section 1.5: the entry of a passed probe, its withdrawal, and SIGHUP, through
    /// `run` itself. The profile and the signals are of the process, so this has one of its own.
    #[tokio::test]
    async fn run_reports_the_profile_and_its_withdrawal_and_probes_again_on_sighup() {
        const CHILD: &str = "WB_UNIT_PROFILE";
        if std::env::var_os(CHILD).is_none() {
            let name = "session::tests::\
                        run_reports_the_profile_and_its_withdrawal_and_probes_again_on_sighup";
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", name, "--nocapture"])
                .env(CHILD, "1")
                .env_remove("HOME")
                .output()
                .unwrap();
            let printed = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success() && printed.contains("1 passed"),
                "{}: {printed}{}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }
        let ca = Arc::new(Ca::new());
        // No beat in the time of the test: no report of it waited for one.
        let step = Step::Stream(vec![welcome(60_000, 1_000)], None);
        let (port, fake) = listen(&ca, ca.chain(), vec![step]);
        let tmp = TempDir::new();
        enrolled(tmp.path(), &ca, port, 2999);
        let has = |key: &str| {
            let last = reports(&fake).pop().unwrap_or_default();
            last.iter().any(|k| k == key)
        };
        let own = rustix::process::getpid();
        let send = |signal| rustix::process::kill_process(own, signal).unwrap();
        let word = tmp.path().join("adapters");
        let driver = async {
            within("Welcome", || state_file(tmp.path())["state"] == "connected").await;
            // On Linux the first round of the probe ends without the profile.
            if cfg!(target_os = "linux") {
                within("the first round", || tmp.path().join("profile").exists()).await;
            }
            profile::pass(4);
            within("the entry", || has("isolation/process")).await;
            profile::withdraw("self_check_failed");
            within("the report without it", || reports(&fake).len() == 2).await;
            assert!(!has("isolation/process"));
            within("the round of the withdrawal", profile::reason_taken).await;
            // A grant, and a word of an earlier adapter check: SIGHUP reports the one, and the
            // round of the probe that it starts removes the other.
            grant(tmp.path());
            std::fs::write(&word, "worker_version").unwrap();
            send(rustix::process::Signal::HUP);
            within("the report of the grant", || has("consent/projects")).await;
            within("the round of SIGHUP", || !word.exists()).await;
            send(rustix::process::Signal::TERM);
            std::future::pending::<()>().await;
        };
        let result = tokio::time::timeout(HANG, async {
            tokio::select! {
                result = run(tmp.path(), &|_| None) => result,
                () = driver => unreachable!(),
            }
        })
        .await
        .expect("run did not end");
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(reports(&fake).len(), 3, "{:?}", reports(&fake));
    }

    /// The names of the capabilities of each report after `Hello`.
    fn reports(fake: &Fake) -> Vec<Vec<String>> {
        let seen = fake.seen.lock().unwrap();
        let report = |m: &daemon_message::Body| match m {
            daemon_message::Body::CapabilityReport(r) => Some(keys(&r.capabilities)),
            _ => None,
        };
        seen.messages.iter().filter_map(report).collect()
    }

    fn keys(capabilities: &[Capability]) -> Vec<String> {
        capabilities.iter().map(|c| c.key.clone()).collect()
    }

    fn hello_keys(fake: &Fake) -> Vec<String> {
        let seen = fake.seen.lock().unwrap();
        let hello = |m: &daemon_message::Body| match m {
            daemon_message::Body::Hello(h) => Some(keys(&h.capabilities)),
            _ => None,
        };
        seen.messages.iter().find_map(hello).unwrap()
    }

    const HOST: [&str; 3] = ["host/os", "host/arch", "daemon/version"];

    /// `Hello` does not wait for the adapter check; one report follows when it ends.
    #[tokio::test]
    async fn an_adapter_is_reported_in_hello_or_in_one_report_after_it() {
        let report = r#"{"adapters": [{"frameworkId": "fake-one", "implementation": "acp",
            "status": "healthy", "protocol": "p", "credentialModes": [], "capabilities": [],
            "checkedAt": "2026-12-24T10:00:00.000000Z", "repoConfigPaths": []}]}"#;
        let all = [&HOST[..], &["adapter/fake-one"]].concat();
        for early in [true, false] {
            let (_ca, tmp, fake) = spooling();
            let go = tmp.path().join("go");
            let body = format!(
                "while [ ! -e '{}' ]; do sleep 0.05; done\necho '{}'",
                go.display(),
                report.replace('\n', " ")
            );
            let worker = crate::adapters::testing::script(tmp.path(), &body);
            let id = wb_domain::values::AgentFrameworkId::parse("fake-one").unwrap();
            let binaries = BTreeMap::from([(id, PathBuf::from("/bin/agent"))]);
            let adapters = Arc::new(Adapters::new(worker, binaries));
            let checked = Arc::clone(&adapters);
            let check = std::thread::spawn(move || checked.check());
            if early {
                std::fs::write(&go, "").unwrap();
                while !adapters.checked() {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            let spool = Spool::open(tmp.path(), Uuid::from_u128(1), Uuid::now_v7(), u64::MAX);
            let outbox = Outbox::new(spool.ok().unwrap().0, false);
            let identity = state::load(tmp.path(), &tmp.path().join("identity"))
                .ok()
                .unwrap();
            let mut node = Node {
                data: tmp.path(),
                ca: _ca.der.clone(),
                version: "0.1.0".to_owned(),
                keepalive: failpoint::keepalive(&|_| None),
                boot_id: Uuid::now_v7(),
                renew_discard: None,
                gauge: Arc::clone(&outbox.gauge),
                max_workers: 1,
                workers: Arc::new(Idle::default()),
                adapters,
                identity,
            };
            let mut report = Report {
                data: tmp.path(),
                pubkey_sha256: node.identity.pubkey_sha256.clone(),
                now: state::read(tmp.path(), &node.identity.pubkey_sha256),
                written: None,
                warned: false,
                log: &|_| {},
            };
            let done = std::pin::pin!(async {
                while beats(&fake) < 1 {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                std::fs::write(&go, "").unwrap();
                let at = beats(&fake);
                while beats(&fake) < at + 2 {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            });
            let ended = node.attempts(&mut report, outbox, done);
            let ended = tokio::time::timeout(HANG, ended).await;
            assert!(ended.unwrap().is_none());
            check.join().unwrap();
            if early {
                assert_eq!(hello_keys(&fake), all);
                assert!(reports(&fake).is_empty());
            } else {
                assert_eq!(hello_keys(&fake), HOST);
                assert_eq!(reports(&fake), std::slice::from_ref(&all));
            }
        }
    }

    /// Today's installations: no `daemon.toml`, so no worker is asked and no report is sent.
    #[tokio::test]
    async fn without_an_adapter_entry_no_report_follows_hello() {
        let (_ca, tmp, fake) = spooling();
        let ran = until(tmp.path(), || beats(&fake) >= 2).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!(hello_keys(&fake), HOST);
        assert!(reports(&fake).is_empty());
    }

    /// 10.1: while the feed is on no event leaves; the session goes on.
    #[cfg(feature = "failpoints")]
    #[tokio::test]
    async fn the_feed_stops_the_events_and_not_the_heartbeats() {
        let (_ca, tmp, fake) = spooling();
        left_by(tmp.path(), 1, A, 3);
        let feed = tmp.path().join("feed");
        std::fs::write(&feed, "").unwrap();
        std::fs::set_permissions(&feed, std::fs::Permissions::from_mode(0o600)).unwrap();
        let env = |name: &str| name.ends_with("TEST_FEED").then(|| feed.clone().into());
        let idle = Arc::default();
        let done = || beats(&fake) >= 2;
        let ran = until_idle(tmp.path(), &env, &idle, done).await;
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert!(idle.setup.lock().unwrap().as_ref().unwrap().feed.is_some());
        assert!(batches(&fake).is_empty());
        assert!(stream_dir(tmp.path(), A).exists());
    }
}
