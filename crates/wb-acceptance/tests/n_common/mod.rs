//! Helpers of the WB-008 part A tests (task A-06). A test file includes them with
//! `mod a_common; mod b_common; mod n_common; mod support;`.
//!
//! How to run by hand (the binaries `scripts/check.sh` builds):
//!
//! ```text
//! cargo build -p wb-server -p wb-daemon --features failpoints --target-dir target/wb-acceptance
//! eval "$(scripts/pg-test-cluster.sh env)"
//! cargo test -p wb-acceptance --test n_enroll --test n_gateway
//! ```
#![allow(
    dead_code,
    unused_imports,
    reason = "every part A file of WB-008 includes this module and uses a subset of it"
)]

use std::collections::BTreeSet;
use std::process::Output;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use tokio::sync::watch;
use tonic::codegen::tokio_stream::wrappers::ReceiverStream;
use tonic::transport::server::TcpIncoming;
use tonic::transport::{Identity, Server as TonicServer, ServerTlsConfig};
use tonic::{Request, Response as TonicResponse, Status};
use wb_proto::pb;
use wb_proto::pb::node_gateway_client::NodeGatewayClient;
use wb_proto::pb::node_gateway_server::{NodeGateway, NodeGatewayServer};
use x509_parser::certification_request::X509CertificationRequest;
use x509_parser::prelude::FromDer as _;

use crate::b_common::*;
use crate::support::daemon::{Daemon, token_secret};
use crate::support::feed::OWNER;
use crate::support::node_client::{self as nc, ClientId, TestCa};
use crate::support::relay::Relay;
use crate::support::scan::{self, Seeds};
use crate::support::server::{master_key_hex, workspace_root};
use crate::support::{Client, Response, Server, ServerOpts};

/// `b_common::world_with` for `n_enroll` and `n_gateway`: a heartbeat of 60 s and a lease of ten,
/// so from part B on the sweeper does not change a node whose daemon does not run (part A reads the
/// two values and does not use them). `tweak` comes after and wins.
pub async fn world_with(tweak: impl FnOnce(ServerOpts) -> ServerOpts) -> World {
    crate::b_common::world_with(|o| {
        tweak(
            o.env("WB_HEARTBEAT_MS", "60000")
                .env("WB_LEASE_HEARTBEATS", "10"),
        )
    })
    .await
}

pub async fn world() -> World {
    world_with(|o| o).await
}

/// A world with the timings of the harness whose gateway URL names a relay, so every daemon of it
/// goes through the relay.
pub async fn relayed_world(extra: &[(&str, &str)]) -> (World, Relay) {
    // A port that was free a moment ago; the relay needs it before the server starts.
    let grpc = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("a free port")
        .port();
    let relay = Relay::start(grpc).await;
    let url = format!("https://127.0.0.1:{}", relay.port());
    let w = crate::b_common::world_with(|o| {
        extra.iter().fold(
            o.env("WB_GRPC_ADDR", &format!("127.0.0.1:{grpc}"))
                .env("WB_NODE_GATEWAY_URL", &url),
            |o, (name, value)| o.env(name, value),
        )
    })
    .await;
    (w, relay)
}

/// A world in the local or the hosted configuration (as 3B-28 does).
pub async fn world_in(hosted: bool) -> World {
    world_with(|o| if hosted { o.hosted() } else { o }).await
}

pub fn seeds(w: &World) -> Seeds {
    scan::seeds_for(&w.db.name)
}

pub fn daemon(w: &World) -> Daemon {
    Daemon::new(w.server.log_dir(), seeds(w))
}

/// Gives the installation admin a membership: it has no implicit `scope.read` (PM-2 (b)).
pub async fn admin_member(w: &World, org: &str) {
    if membership_rows(&w.owner, &w.admin_id, org, None, None).await == 0 {
        w.grant(&w.admin_id, org, None, None, "admin").await;
    }
}

/// An organization in which the installation admin is a member.
pub async fn org(w: &World, slug: &str) -> String {
    let id = mk_org(&w.admin, slug).await;
    admin_member(w, &id).await;
    id
}

/// `POST /node-enrollments`.
pub async fn ask_token(
    c: &Client,
    kind: &str,
    org: &str,
    workspace: Option<&str>,
    reenroll: Option<&str>,
) -> Response {
    let mut body = json!({ "kind": kind, "organizationId": org });
    if let Some(ws) = workspace {
        body["workspaceId"] = json!(ws);
    }
    if let Some(node) = reenroll {
        body["reenrollNodeId"] = json!(node);
    }
    send(c, "POST", &format!("{API}/node-enrollments"), Some(body)).await
}

/// The token of a 201 answer, registered as a seed.
pub fn token_of(w: &World, r: &Response) -> String {
    assert_eq!(
        status(r),
        201,
        "POST /node-enrollments answered {}",
        r.json()["error"]["code"]
    );
    let token = r.json()["token"]
        .as_str()
        .expect("NodeEnrollmentDto.token")
        .to_string();
    w.server.seed("enrollment token", &token);
    w.server
        .seed("enrollment token secret", token_secret(&token));
    token
}

pub async fn mint(w: &World, c: &Client, kind: &str, org: &str) -> String {
    token_of(w, &ask_token(c, kind, org, None, None).await)
}

/// The JSON part `P` of a token.
pub fn token_payload(token: &str) -> Value {
    let p = token.split('.').nth(1).expect("wbenroll1.P.S");
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(p).expect("base64url")).expect("JSON")
}

/// A well-formed token for a chosen URL and CA; its secret is 32 bytes of `n`.
pub fn forged_token(url: &str, ca_sha256: &str, n: u8) -> String {
    let payload = json!({ "url": url, "ca_sha256": ca_sha256, "node_type": "personal" });
    format!(
        "wbenroll1.{}.{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload).unwrap()),
        URL_SAFE_NO_PAD.encode([n; 32])
    )
}

/// The fingerprint a token pins for this CA.
pub fn fingerprint(ca_pem: &str) -> String {
    nc::sha256_hex(&nc::ders(ca_pem)[0])
}

/// The CA certificate the server stores.
pub async fn ca_pem(w: &World) -> String {
    texts(
        &w.owner,
        "SELECT cert_pem FROM pki_ca WHERE retired_at IS NULL",
    )
    .await
    .pop()
    .expect("an active CA")
}

pub async fn unsealed(w: &World) -> nc::StoredCa {
    nc::unseal_ca(&w.owner, &master_key_hex(&w.db.name)).await
}

pub fn node_info(hostname: &str) -> pb::NodeInfo {
    pb::NodeInfo {
        hostname: hostname.to_string(),
        os: "linux".to_string(),
        arch: "x86_64".to_string(),
        daemon_version: "0.1.0".to_string(),
    }
}

pub fn request(token: &str, csr_der: Vec<u8>, hostname: &str) -> pb::EnrollRequest {
    pb::EnrollRequest {
        token_secret: token_secret(token).to_string(),
        csr_der,
        node_info: Some(node_info(hostname)),
    }
}

/// `Enroll` on a fresh anonymous connection.
pub async fn enroll_call(w: &World, req: pb::EnrollRequest) -> Result<pb::EnrollResponse, Status> {
    let channel = nc::channel(w.server.node_port(), &ca_pem(w).await, None)
        .await
        .expect("an anonymous connection");
    NodeGatewayClient::new(channel)
        .enroll(req)
        .await
        .map(TonicResponse::into_inner)
}

/// Enrolls with a key of the test; returns the node id and the identity.
pub async fn enroll_raw(w: &World, token: &str, hostname: &str) -> (String, ClientId) {
    let (key, der) = nc::csr();
    let r = enroll_call(w, request(token, der, hostname))
        .await
        .unwrap_or_else(|s| panic!("Enroll refused: {:?} {}", s.code(), s.message()));
    let id = ClientId {
        cert_pem: r.client_certificate_pem,
        key_pem: key.serialize_pem(),
    };
    (r.node_id, id)
}

/// Code and message of a refusal; panics when the call succeeded.
pub fn refusal<T>(r: Result<T, Status>) -> (tonic::Code, String) {
    match r {
        Ok(_) => panic!("the call succeeded, a refusal was expected"),
        Err(s) => (s.code(), s.message().to_string()),
    }
}

pub fn refused_token() -> (tonic::Code, String) {
    (tonic::Code::PermissionDenied, "token_refused".to_string())
}

pub async fn node_count(w: &World) -> i64 {
    w.count("SELECT count(*) FROM execution_node").await
}

/// Whether the token with this secret was used.
pub async fn token_used(w: &World, token: &str) -> bool {
    let hash = nc::sha256_hex(token_secret(token).as_bytes());
    w.count(&format!(
        "SELECT count(*) FROM enrollment_token WHERE token_hash = '{hash}' AND used_at IS NOT NULL"
    ))
    .await
        == 1
}

pub fn text_of(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The value of the `name: value` line of the output.
pub fn field(out: &Output, name: &str) -> String {
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{name}: ")))
        .unwrap_or_else(|| panic!("no `{name}:` line; output: {}", text_of(out)))
        .to_string()
}

/// Enrolls a real daemon; returns it with its node id.
pub async fn enrolled_daemon(w: &World, token: &str) -> (Daemon, String) {
    let d = daemon(w);
    let out = d.enroll(token).await;
    assert_eq!(out.status.code(), Some(0), "enroll: {}", text_of(&out));
    let node_id = field(&out, "node_id");
    assert!(is_uuid(&node_id), "node_id is not a UUID");
    (d, node_id)
}

pub fn identity_of(d: &Daemon) -> ClientId {
    ClientId {
        cert_pem: d.read_identity("cert.pem"),
        key_pem: d.read_identity("key.pem"),
    }
}

/// Every file below `dir`, relative names.
pub fn files_below(dir: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                todo.push(path);
            } else {
                found.push(path.strip_prefix(dir).unwrap().display().to_string());
            }
        }
    }
    found.sort();
    found
}

/// A TCP listener that counts and closes every connection: "nothing was sent" is a count of 0.
pub struct Sink {
    pub port: u16,
    accepted: Arc<AtomicUsize>,
    /// Connections `connections` made itself.
    probes: AtomicUsize,
    task: tokio::task::JoinHandle<()>,
}

impl Sink {
    pub async fn start() -> Sink {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let port = listener.local_addr().unwrap().port();
        let accepted = Arc::new(AtomicUsize::new(0));
        let count = accepted.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                drop(stream);
            }
        });
        Sink {
            port,
            accepted,
            probes: AtomicUsize::new(0),
            task,
        }
    }

    /// Connections so far, those of this method apart. A command that has ended has made its
    /// connections already, and the queue is served in order: once a connection of our own made
    /// now is accepted, every earlier one is counted.
    pub async fn connections(&self) -> usize {
        let mine = self.probes.fetch_add(1, Ordering::SeqCst) + 1;
        let before = self.accepted.load(Ordering::SeqCst);
        let probe = tokio::net::TcpStream::connect(("127.0.0.1", self.port))
            .await
            .expect("the sink listens");
        poll(
            "the sink to accept the probe",
            std::time::Duration::from_secs(30),
            || async { self.accepted.load(Ordering::SeqCst) > before },
        )
        .await;
        drop(probe);
        self.accepted.load(Ordering::SeqCst) - mine
    }

    pub fn token(&self) -> String {
        forged_token(
            &format!("https://127.0.0.1:{}", self.port),
            &"0".repeat(64),
            7,
        )
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        self.task.abort();
    }
}

// ---- a fake control plane (8A-17, 8A-31) ----

struct Fake {
    ca: Arc<TestCa>,
    node_id: String,
    /// `node_kind` and `owner_user_id` of the answer to `Enroll`.
    kind: String,
    owner: Option<String>,
    enrolls: Arc<AtomicUsize>,
    received: Arc<Mutex<Vec<pb::DaemonMessage>>>,
    answer: Arc<watch::Sender<bool>>,
}

/// The public key bits of a request.
struct CsrKey(Vec<u8>);

impl rcgen::PublicKeyData for CsrKey {
    fn der_bytes(&self) -> &[u8] {
        &self.0
    }

    fn algorithm(&self) -> &'static rcgen::SignatureAlgorithm {
        nc::P256
    }
}

#[tonic::async_trait]
impl NodeGateway for Fake {
    type ConnectStream = tonic::codegen::BoxStream<pb::ControlMessage>;

    async fn enroll(
        &self,
        request: Request<pb::EnrollRequest>,
    ) -> Result<TonicResponse<pb::EnrollResponse>, Status> {
        self.enrolls.fetch_add(1, Ordering::SeqCst);
        let csr = request.into_inner().csr_der;
        let (_, parsed) = X509CertificationRequest::from_der(&csr)
            .map_err(|_| Status::invalid_argument("csr"))?;
        let point = parsed
            .certification_request_info
            .subject_pki
            .subject_public_key
            .data
            .to_vec();
        Ok(TonicResponse::new(pb::EnrollResponse {
            node_id: self.node_id.clone(),
            client_certificate_pem: self.ca.certify(&CsrKey(point), &self.node_id),
            ca_certificate_pem: self.ca.pem.clone(),
            node_kind: self.kind.clone(),
            owner_user_id: self.owner.clone(),
            ..Default::default()
        }))
    }

    async fn renew_certificate(
        &self,
        _: Request<pb::RenewCertificateRequest>,
    ) -> Result<TonicResponse<pb::RenewCertificateResponse>, Status> {
        Err(Status::unimplemented(""))
    }

    /// `Welcome` (heartbeat 1 s), records every message, and acknowledges each batch once
    /// `FakePlane::acknowledge` was called; until then the batches wait.
    async fn connect(
        &self,
        request: Request<tonic::Streaming<pb::DaemonMessage>>,
    ) -> Result<TonicResponse<Self::ConnectStream>, Status> {
        use pb::control_message::Body as Answer;
        use pb::daemon_message::Body;
        let mut incoming = request.into_inner();
        let (send, answers) = tokio::sync::mpsc::channel(64);
        let received = self.received.clone();
        let mut answer = self.answer.subscribe();
        tokio::spawn(async move {
            let reply = |body| Ok::<_, Status>(pb::ControlMessage { body: Some(body) });
            let mut waiting = Vec::new();
            loop {
                tokio::select! {
                    message = incoming.message() => {
                        let Ok(Some(message)) = message else { break };
                        match &message.body {
                            Some(Body::Hello(_)) => {
                                let welcome = pb::Welcome {
                                    session_id: uuid::Uuid::now_v7().to_string(),
                                    accepted_protocol_version: 1,
                                    heartbeat_interval_ms: 1_000,
                                    lease_ms: 60_000,
                                    reconnect_backoff_max_ms: 1_000,
                                    event_ack_timeout_ms: 300_000,
                                    max_in_flight_events: 500,
                                    ..Default::default()
                                };
                                let _ = send.send(reply(Answer::Welcome(welcome))).await;
                            }
                            Some(Body::EventBatch(batch)) => {
                                if let Some(last) = batch.events.last() {
                                    waiting.push((last.stream_id.clone(), last.sequence));
                                }
                            }
                            _ => {}
                        }
                        received.lock().unwrap().push(message);
                    }
                    Ok(()) = answer.changed() => {}
                }
                if *answer.borrow_and_update() {
                    for (stream_id, acked_seq) in waiting.drain(..) {
                        let ack = pb::EventAck {
                            stream_id,
                            acked_seq,
                        };
                        let _ = send.send(reply(Answer::EventAck(ack))).await;
                    }
                }
            }
        });
        Ok(TonicResponse::new(Box::pin(ReceiverStream::new(answers))))
    }

    async fn upload_artifact(
        &self,
        _: Request<tonic::Streaming<pb::ArtifactChunk>>,
    ) -> Result<TonicResponse<pb::ArtifactReceipt>, Status> {
        Err(Status::unimplemented(""))
    }

    async fn fetch_secret(
        &self,
        _: Request<pb::FetchSecretRequest>,
    ) -> Result<TonicResponse<pb::FetchSecretResponse>, Status> {
        Err(Status::unimplemented(""))
    }
}

pub struct FakePlane {
    pub url: String,
    enrolls: Arc<AtomicUsize>,
    received: Arc<Mutex<Vec<pb::DaemonMessage>>>,
    answer: Arc<watch::Sender<bool>>,
    task: tokio::task::JoinHandle<()>,
}

impl FakePlane {
    /// Serves `chain_pem` with `key_pem`; `Enroll` answers `node_id` and a certificate of `ca`,
    /// for a personal node of [`OWNER`].
    pub async fn start(
        chain_pem: String,
        key_pem: String,
        ca: Arc<TestCa>,
        node_id: &str,
    ) -> FakePlane {
        let owner = Some(OWNER);
        FakePlane::start_as(chain_pem, key_pem, ca, node_id, "personal", owner).await
    }

    /// As `start`, with the kind and owner that `Enroll` answers. Both empty: an older server.
    pub async fn start_as(
        chain_pem: String,
        key_pem: String,
        ca: Arc<TestCa>,
        node_id: &str,
        kind: &str,
        owner: Option<&str>,
    ) -> FakePlane {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let port = listener.local_addr().unwrap().port();
        let enrolls = Arc::new(AtomicUsize::new(0));
        let received: Arc<Mutex<Vec<pb::DaemonMessage>>> = Arc::default();
        let answer = Arc::new(watch::Sender::new(false));
        let fake = Fake {
            ca,
            node_id: node_id.to_string(),
            kind: kind.to_string(),
            owner: owner.map(str::to_string),
            enrolls: enrolls.clone(),
            received: received.clone(),
            answer: answer.clone(),
        };
        let mut server = TonicServer::builder()
            .tls_config(ServerTlsConfig::new().identity(Identity::from_pem(chain_pem, key_pem)))
            .expect("fake TLS");
        let task = tokio::spawn(async move {
            server
                .add_service(NodeGatewayServer::new(fake))
                .serve_with_incoming(TcpIncoming::from(listener))
                .await
                .expect("fake control plane");
        });
        FakePlane {
            url: format!("https://127.0.0.1:{port}"),
            enrolls,
            received,
            answer,
            task,
        }
    }

    /// The messages of every `Connect`, in order.
    pub fn received(&self) -> Vec<pb::DaemonMessage> {
        self.received.lock().unwrap().clone()
    }

    /// From now on every batch is acknowledged, those that wait too.
    pub fn acknowledge(&self) {
        self.answer.send_replace(true);
    }

    pub fn enrolls(&self) -> usize {
        self.enrolls.load(Ordering::SeqCst)
    }
}

impl Drop for FakePlane {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A log directory and seed list for a daemon test that needs no server. All daemons of one test
/// share both, so one `assert_clean_logs` at the end covers every command.
pub fn lone_daemon() -> Daemon {
    static CLEANED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let thread = std::thread::current();
    let name = crate::support::server::sanitize(thread.name().unwrap_or("unnamed"));
    let logs = workspace_root()
        .join("target")
        .join("wb-acceptance")
        .join("logs")
        .join(&name);
    if CLEANED.lock().unwrap().insert(name.clone()) {
        let _ = std::fs::remove_dir_all(&logs);
    }
    std::fs::create_dir_all(&logs).expect("log directory");
    Daemon::new(&logs, scan::seeds_for(&name))
}
