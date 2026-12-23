//! `wb-daemon run`: one `Connect` stream at a time, and what follows when it ends
//! (docs/specs/WB-008-tasks.md 2.7, 2.11 and 2.12). Nothing that the peer says is printed or
//! stored: a refusal is matched against the reasons of 2.7 and answered with a text of this file.

use std::future::Future;
use std::io::Write as _;
use std::path::Path;
use std::pin::Pin;
use std::time::Duration;

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior};
use tonic::codegen::tokio_stream::wrappers::ReceiverStream;
use tonic::transport::Identity;
use tonic::{Code, Streaming};
use uuid::Uuid;
use wb_proto::pb::node_gateway_client::NodeGatewayClient;
use wb_proto::pb::{
    Capability, Capacity, ControlMessage, DaemonMessage, Heartbeat, Hello, Welcome,
    control_message, daemon_message,
};

use crate::enroll::{self, CONNECT_LIMIT, MAX_MESSAGE};
use crate::failpoint::{self, Env};
use crate::state::{self, BACKOFF_MAX_MS, HEARTBEAT_MS, Loaded, Saved, within};
use crate::{Failure, identity};

/// The call and the `Welcome`.
const WELCOME_LIMIT: Duration = Duration::from_secs(30);
/// How long a stop waits for the server to end the stream.
const CLOSE_LIMIT: Duration = Duration::from_secs(2);
/// Until M3 reads `daemon.toml`.
const MAX_WORKERS: u32 = 1;
const PROTOCOL_VERSION: u32 = 1;

/// An open stream: what goes out, what comes in, and the `Welcome`.
type Open = (
    mpsc::Sender<DaemonMessage>,
    Streaming<ControlMessage>,
    Welcome,
);

/// What follows a session.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Next {
    /// A random wait that grows with each failure.
    Retry,
    /// The whole ceiling, and this state meanwhile.
    Wait(&'static str),
    Disabled,
    Reenroll,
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
    pubkey_sha256: &'a str,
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
        match state::write(self.data, self.now, self.pubkey_sha256) {
            Ok(()) => self.written = Some(self.now),
            Err(e) if !self.warned => {
                self.warned = true;
                (self.log)(&format!("warning: cannot write state.json: {}", e.kind()));
            }
            Err(_) => {}
        }
    }
}

/// What does not change between two attempts.
struct Node<'a> {
    data: &'a Path,
    identity: Loaded,
    ca: Vec<u8>,
    version: String,
    keepalive: (Duration, Duration),
    /// One for each process.
    boot_id: Uuid,
}

impl Node<'_> {
    fn capacity(&self) -> Capacity {
        Capacity {
            max_workers: MAX_WORKERS,
            disk_free_bytes: rustix::fs::statvfs(self.data)
                .map_or(0, |s| s.f_bavail.saturating_mul(s.f_frsize)),
            health: "ok".to_owned(),
            ..Default::default()
        }
    }

    fn hello(&self) -> DaemonMessage {
        let capability = |key: &str, value: &str| Capability {
            key: key.to_owned(),
            value: serde_json::from_value(value.into()).ok(),
        };
        DaemonMessage {
            body: Some(daemon_message::Body::Hello(Hello {
                protocol_version: PROTOCOL_VERSION,
                binary_version: self.version.clone(),
                boot_id: self.boot_id.to_string(),
                capabilities: vec![
                    capability("host/os", std::env::consts::OS),
                    capability("host/arch", std::env::consts::ARCH),
                    capability("daemon/version", &self.version),
                ],
                capacity: Some(self.capacity()),
                ..Default::default()
            })),
        }
    }

    /// A new connection, `Hello`, and the `Welcome` of the server.
    async fn open(&self) -> Result<Open, End> {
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
        if outbound.try_send(self.hello()).is_err() {
            return Err(lost("the connection was lost"));
        }
        let opened = tokio::time::timeout(WELCOME_LIMIT, async {
            let mut inbound = NodeGatewayClient::new(channel)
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
        Ok((outbound, inbound, welcome))
    }

    /// One session, to its end. `failures` restarts at the first heartbeat tick, not at `Welcome`: a
    /// server that welcomes and ends the stream at once gets growing waits. `None`: stopped.
    async fn session(
        &self,
        report: &mut Report<'_>,
        failures: &mut u32,
        mut stop: Pin<&mut impl Future<Output = ()>>,
    ) -> Option<End> {
        let (outbound, mut inbound, welcome) = tokio::select! {
            () = stop.as_mut() => return None,
            opened = self.open() => match opened {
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
        loop {
            tokio::select! {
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
                _ = ticks.tick() => {
                    *failures = 0;
                    let body = daemon_message::Body::Heartbeat(Heartbeat {
                        capacity: Some(self.capacity()),
                        running: Vec::new(),
                    });
                    // Full: the transport is stalled, and the keepalive decides. Closed: the
                    // answer of the server says why.
                    let _ = outbound.try_send(DaemonMessage { body: Some(body) });
                }
                message = inbound.message() => return Some(match message {
                    Err(status) => refused(status.code(), status.message()),
                    // The end of the stream, or a message that part B does not know.
                    Ok(_) => lost("the connection was lost"),
                }),
            }
        }
    }

    /// One attempt after another. `None`: stopped.
    async fn attempts(
        &self,
        report: &mut Report<'_>,
        mut stop: Pin<&mut impl Future<Output = ()>>,
    ) -> Option<Failure> {
        let mut failures = 0;
        loop {
            if self.identity.expired() {
                report.set("reenroll_required");
                return Some(Failure::ReenrollRequired);
            }
            let end = self.session(report, &mut failures, stop.as_mut()).await?;
            let ceiling = report.now.backoff_max_ms;
            let (state, wait) = match end.next {
                Next::Retry => {
                    // The low 32 bits of a new UUIDv7 are random.
                    let random = Uuid::now_v7().as_u128() as u32;
                    ("connecting", backoff(failures, ceiling, random))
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
            };
            report.set(state);
            (report.log)(&format!(
                "{}; next attempt in {} ms",
                end.why,
                wait.as_millis()
            ));
            failures = failures.saturating_add(1);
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

/// From the lock to the end, or until `stop`. The start checks are done.
async fn serve(
    data: &Path,
    env: Env<'_>,
    stop: impl Future<Output = ()>,
    log: &dyn Fn(&str),
) -> Result<String, Failure> {
    let _lock = identity::lock_run(data)?;
    let failed = |why: String| Failure::Failed(format!("{}: {why}", data.display()));
    // Under `enroll.lock`, so that key and certificate come from one set.
    let (identity, ca) = {
        let _enroll = identity::lock_enroll(data)?;
        identity::recover(data).map_err(|e| failed(e.to_string()))?;
        let dir = identity::current(data)
            .map_err(|e| failed(e.to_string()))?
            .ok_or_else(|| failed("not enrolled: run wb-daemon enroll first".to_owned()))?;
        let ca = identity::read_small(&dir.join("ca.pem"), 16 * 1024)
            .ok()
            .and_then(|pem| enroll::der_of(&pem))
            .ok_or_else(|| failed("ca.pem is not a valid certificate".to_owned()))?;
        (state::load(data, &dir)?, ca)
    };
    let node = Node {
        data,
        identity,
        ca,
        version: failpoint::daemon_version(env),
        keepalive: failpoint::keepalive(env),
        boot_id: Uuid::now_v7(),
    };
    let mut report = Report {
        data,
        pubkey_sha256: &node.identity.pubkey_sha256,
        now: state::read(data, &node.identity.pubkey_sha256),
        written: None,
        warned: false,
        log,
    };
    // A new `run` always connects (T-22); the server decides.
    report.set("connecting");

    match node.attempts(&mut report, std::pin::pin!(stop)).await {
        Some(Failure::ReenrollRequired) if replaced(data, &node.identity.pubkey_sha256).await => {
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
    let stop = async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    };
    // Not `eprintln!`: it panics when the reader of stderr is gone.
    let log = |line: &str| {
        let _ = writeln!(std::io::stderr(), "wb-daemon: {line}");
    };
    serve(data, env, stop, &log).await
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use rcgen::{CertificateParams, ExtendedKeyUsagePurpose};
    use tokio::sync::oneshot;
    use tonic::transport::server::TcpIncoming;
    use tonic::transport::{Certificate, Server, ServerTlsConfig};
    use tonic::{Request, Response, Status, Streaming};
    use wb_proto::pb;
    use wb_proto::pb::node_gateway_server::{NodeGateway, NodeGatewayServer};

    use super::*;
    use crate::enroll::testing::{Ca, p256};
    use crate::identity::testing::TempDir;

    /// What the fake does with one `Connect`. The last step repeats.
    #[derive(Clone)]
    enum Step {
        /// Refuses the call.
        Call(Code, &'static str),
        /// Refuses the call once the test says so.
        Held(Arc<tokio::sync::Notify>, Code, &'static str),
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
    }

    #[derive(Clone)]
    struct Fake {
        steps: Arc<Mutex<VecDeque<Step>>>,
        seen: Arc<Mutex<Seen>>,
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
            let step = {
                let mut steps = self.steps.lock().unwrap();
                if steps.len() > 1 {
                    steps.pop_front().unwrap()
                } else {
                    steps[0].clone()
                }
            };
            let (send, end) = match step {
                Step::Call(code, reason) => return Err(Status::new(code, reason)),
                Step::Held(gate, code, reason) => {
                    gate.notified().await;
                    return Err(Status::new(code, reason));
                }
                Step::Stream(send, end) => (send, end),
            };
            let (tx, rx) = mpsc::channel(8);
            let seen = self.seen.clone();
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
                    match inbound.message().await {
                        Ok(Some(message)) => seen.lock().unwrap().messages.extend(message.body),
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
            _: Request<pb::RenewCertificateRequest>,
        ) -> Result<Response<pb::RenewCertificateResponse>, Status> {
            Err(Status::unimplemented(""))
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
    fn listen(ca: &Ca, (chain, key): (String, String), steps: Vec<Step>) -> (u16, Fake) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let fake = Fake {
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
        let key = p256();
        let mut params = CertificateParams::new(Vec::new()).unwrap();
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        params.not_after = rcgen::date_time_ymd(not_after_year, 1, 1);
        let cert = params.signed_by(&key, &ca.issuer).unwrap();
        let url = identity::parse_url(&format!("https://127.0.0.1:{port}")).unwrap();
        let toml = identity::node_toml(Uuid::from_u128(1), &url);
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

    /// Runs `serve` until it ends by itself, or stops it once `done` holds.
    async fn until(data: &Path, done: impl Fn() -> bool) -> Ran {
        let lines = Mutex::new(Vec::new());
        let log = |line: &str| lines.lock().unwrap().push(line.to_owned());
        let (stop, stopped) = oneshot::channel::<()>();
        let serving = serve(
            data,
            &|_| None,
            async {
                let _ = stopped.await;
            },
            &log,
        );
        let driver = async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let _ = stop.send(());
            std::future::pending::<()>().await;
        };
        let result = tokio::time::timeout(Duration::from_secs(20), async {
            tokio::select! {
                result = serving => result,
                () = driver => unreachable!(),
            }
        })
        .await
        .expect("serve did not end");
        Ran {
            result,
            lines: lines.into_inner().unwrap(),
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
        let ca = Ca::new();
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
        let ca = Ca::new();
        let step = Step::Stream(vec![welcome(1_000, 1_000)], None);
        let (port, fake) = listen(&ca, ca.chain(), vec![step]);
        let tmp = TempDir::new();
        enrolled(tmp.path(), &ca, port, 2999);
        let (stop, stopped) = oneshot::channel::<()>();
        let data = tmp.path().to_owned();
        let daemon = tokio::task::spawn_blocking(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let stop = async {
                let _ = stopped.await;
            };
            runtime
                .block_on(serve(&data, &|_| None, stop, &|_| {}))
                .is_ok()
        });
        for _ in 0..500 {
            if state_file(tmp.path())["state"] == "connected" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(state_file(tmp.path())["state"], "connected");
        stop.send(()).unwrap();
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
        let ca = Ca::new();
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
        let ca = Ca::new();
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
        let ca = Ca::new();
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
        let ran = until(tmp.path(), || {
            let seen = seen.lock().unwrap();
            seen.calls.len() == 4 && seen.messages.len() >= 3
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
        let ca = Ca::new();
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
        let ca = Ca::new();
        let end = Some((Code::Unavailable, "unavailable"));
        for (end, want) in [(end, 5), (None, 0)] {
            let step = Step::Stream(vec![welcome(1_000, 1_000)], end);
            let (port, fake) = listen(&ca, ca.chain(), vec![step]);
            let tmp = TempDir::new();
            enrolled(tmp.path(), &ca, port, 2999);
            let identity = state::load(tmp.path(), &tmp.path().join("identity"))
                .ok()
                .unwrap();
            let node = Node {
                data: tmp.path(),
                ca: ca.der.clone(),
                version: "0.1.0".to_owned(),
                keepalive: failpoint::keepalive(&|_| None),
                boot_id: Uuid::now_v7(),
                identity,
            };
            let mut report = Report {
                data: tmp.path(),
                pubkey_sha256: &node.identity.pubkey_sha256,
                now: state::read(tmp.path(), &node.identity.pubkey_sha256),
                written: None,
                warned: false,
                log: &|_| {},
            };
            let mut failures = 5;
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
            let ended = node.session(&mut report, &mut failures, beaten).await;
            assert_eq!(ended.map(|e| e.next), end.map(|_| Next::Retry));
            assert_eq!(failures, want);
        }
    }

    /// An `enroll --force` beside the daemon. The old certificate is refused while that `enroll`
    /// holds its lock and has not stored the new identity yet.
    #[tokio::test]
    async fn a_replaced_identity_asks_for_a_restart_not_for_an_enrollment() {
        let ca = Ca::new();
        let gate = Arc::new(tokio::sync::Notify::new());
        let step = Step::Held(
            gate.clone(),
            Code::Unauthenticated,
            "certificate_superseded",
        );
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
        let ca = Ca::new();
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
        let ca = Ca::new();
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
            // Long enough for a second attempt: the first wait is at most 1 s.
            let start = std::time::Instant::now();
            let ran = until(tmp.path(), || {
                start.elapsed() > Duration::from_millis(1_500)
            })
            .await;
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
        let ca = Ca::new();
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
        let ca = Ca::new();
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
                "an enroll is running on this data directory",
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
        let ca = Ca::new();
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
}
