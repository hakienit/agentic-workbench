//! What a node, or an attacker on the node port, can send (WB-008 contract 2.15): a tonic channel
//! with a chosen identity, certificates from any CA, raw TLS probes, the two sides of a `Connect`
//! stream and the certificate chain the listener presents. No message of this file holds a key or a certificate request.
//!
//! `unseal_ca` opens the CA of the server with the master key of the test (the format of WB-008
//! 2.5), so a test can make a certificate of the right CA with the wrong content (8A-22, 8A-23).

use std::future::Future;
use std::net::{Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper_util::rt::TokioIo;
use rcgen::{
    BasicConstraints, CertificateParams, CustomExtension, DistinguishedName, DnType,
    ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair, KeyUsagePurpose, SanType,
};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::crypto::cipher::{AeadKey, Iv};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, HandshakeKind, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};
use tokio::sync::mpsc;
use tonic::codegen::tokio_stream::wrappers::ReceiverStream;
use tonic::codegen::{Service, http};
use tonic::transport::{Certificate, Channel, ClientTlsConfig, Endpoint, Identity};
use tonic::{Status, Streaming};
use wb_proto::pb;
use wb_proto::pb::node_gateway_client::NodeGatewayClient;

/// Longest wait for one answer on the node port.
const ANSWER: Duration = Duration::from_secs(30);
pub const P256: &rcgen::SignatureAlgorithm = &rcgen::PKCS_ECDSA_P256_SHA256;

pub fn p256() -> KeyPair {
    KeyPair::generate_for(P256).expect("a P-256 key")
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The DER of every certificate of a PEM text.
pub fn ders(pem: &str) -> Vec<Vec<u8>> {
    CertificateDer::pem_slice_iter(pem.as_bytes())
        .map(|c| c.expect("a certificate in PEM").to_vec())
        .collect()
}

pub struct ClientId {
    pub cert_pem: String,
    pub key_pem: String,
}

/// A certificate and key to present, or a listener certificate.
pub struct Leaf {
    pub sans: Vec<SanType>,
    pub usages: Vec<ExtendedKeyUsagePurpose>,
    /// Outside its validity: from 2020-01-01 to 2020-01-02.
    pub expired: bool,
}

impl Leaf {
    /// The shape of a node certificate of the control plane.
    pub fn node(node_id: &str) -> Leaf {
        Leaf {
            sans: vec![uri(&format!("urn:wb:node:{node_id}"))],
            usages: vec![ExtendedKeyUsagePurpose::ClientAuth],
            expired: false,
        }
    }
}

pub fn uri(text: &str) -> SanType {
    SanType::URI(text.try_into().expect("a URI"))
}

pub struct TestCa {
    pub pem: String,
    issuer: Issuer<'static, KeyPair>,
}

fn ca_params(common_name: &str) -> CertificateParams {
    let mut p = CertificateParams::default();
    p.distinguished_name = DistinguishedName::new();
    p.distinguished_name.push(DnType::CommonName, common_name);
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    p
}

/// The name of the CA of the control plane, so a certificate of another CA differs by its key only.
pub const CA_NAME: &str = "Workbench node CA";

impl TestCa {
    pub fn new() -> TestCa {
        let key = p256();
        let params = ca_params(CA_NAME);
        let pem = params.self_signed(&key).expect("a CA").pem();
        TestCa {
            pem,
            issuer: Issuer::new(params, key),
        }
    }

    /// A node certificate of this CA for a key that was made elsewhere (the fake control plane):
    /// the URI name of the node and `clientAuth`, which `enroll` requires.
    pub fn certify(&self, key: &impl rcgen::PublicKeyData, node_id: &str) -> String {
        let mut p = CertificateParams::default();
        p.subject_alt_names = vec![uri(&format!("urn:wb:node:{node_id}"))];
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        p.signed_by(key, &self.issuer).expect("a certificate").pem()
    }

    pub fn sign(&self, leaf: Leaf) -> ClientId {
        let key = p256();
        let mut p = CertificateParams::default();
        p.distinguished_name = DistinguishedName::new();
        p.subject_alt_names = leaf.sans;
        p.extended_key_usages = leaf.usages;
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        if leaf.expired {
            p.not_before = rcgen::date_time_ymd(2020, 1, 1);
            p.not_after = rcgen::date_time_ymd(2020, 1, 2);
        }
        let cert = p.signed_by(&key, &self.issuer).expect("a certificate");
        ClientId {
            cert_pem: cert.pem(),
            key_pem: key.serialize_pem(),
        }
    }
}

/// `ring`, the provider of the workspace (no `aws-lc`).
#[allow(
    deprecated,
    reason = "deprecated for its lack of post-quantum key exchange; aws-lc is not allowed (WB-008 2.3)"
)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// AES-256-GCM open of `nonce(12) || ciphertext || tag(16)`. The QUIC packet key of `rustls` is
/// the one AES-GCM with a free associated data this crate can reach without a new dependency:
/// with packet number 0 the nonce is the IV.
#[allow(
    deprecated,
    reason = "the same `ring` module as `provider`, for the same reason"
)]
fn open(key: &[u8], aad: &str, blob: &[u8]) -> Vec<u8> {
    let suite = rustls::crypto::ring::cipher_suite::TLS13_AES_256_GCM_SHA384
        .tls13()
        .and_then(|s| s.quic)
        .expect("AES-256-GCM of rustls");
    let key: [u8; 32] = key.try_into().expect("a 32 byte key");
    let nonce: [u8; 12] = blob[..12].try_into().expect("a nonce");
    let mut payload = blob[12..].to_vec();
    suite
        .packet_key(AeadKey::from(key), Iv::from(nonce))
        .decrypt_in_place(0, aad.as_bytes(), &mut payload)
        .expect("the stored CA key does not open with the master key and the format of 2.5")
        .to_vec()
}

/// The stored CA row, opened.
pub struct StoredCa {
    pub cert_pem: String,
    pub fingerprint: String,
    pub key_ciphertext: Vec<u8>,
    /// PKCS#8 DER. A secret: never print it.
    pub key_der: Vec<u8>,
    pub ca: TestCa,
}

/// Opens the one active `pki_ca` row with the master key (64 hex characters) of the test.
pub async fn unseal_ca(owner: &super::db::Session, master_hex: &str) -> StoredCa {
    let row = owner
        .query_one(
            "SELECT id::text, cert_pem, fingerprint_sha256, key_ciphertext, wrapped_dek
             FROM pki_ca WHERE retired_at IS NULL",
            &[],
        )
        .await
        .unwrap_or_else(|e| panic!("cannot read pki_ca: {e}"));
    let id: String = row.get(0);
    let cert_pem: String = row.get(1);
    let key_ciphertext: Vec<u8> = row.get(3);
    let wrapped: Vec<u8> = row.get(4);
    let master: Vec<u8> = (0..32)
        .map(|i| u8::from_str_radix(&master_hex[2 * i..2 * i + 2], 16).expect("hex"))
        .collect();
    let dek = open(&master, &format!("wb/pki_ca/v1/{id}/dek"), &wrapped);
    let key_der = open(&dek, &format!("wb/pki_ca/v1/{id}/key"), &key_ciphertext);
    let key = KeyPair::try_from(key_der.as_slice()).expect("the unsealed bytes are a PKCS#8 key");
    let ca = TestCa {
        pem: cert_pem.clone(),
        issuer: Issuer::new(ca_params(CA_NAME), key),
    };
    StoredCa {
        cert_pem,
        fingerprint: row.get(2),
        key_ciphertext,
        key_der,
        ca,
    }
}

// ---- certificate requests ----

/// A certificate request for `key` with `params` (names, usages, extensions).
pub fn csr_of(params: CertificateParams, key: &KeyPair) -> Vec<u8> {
    params
        .serialize_request(key)
        .expect("a certificate request")
        .der()
        .to_vec()
}

/// A plain P-256 request, and its key.
pub fn csr() -> (KeyPair, Vec<u8>) {
    let key = p256();
    let der = csr_of(CertificateParams::default(), &key);
    (key, der)
}

/// A request with enough names to be longer than `at_least` bytes.
pub fn big_csr(at_least: usize) -> Vec<u8> {
    let names: Vec<String> = (0..=at_least / 64)
        .map(|i| format!("{i:060}.test"))
        .collect();
    let params = CertificateParams::new(names).expect("names");
    let der = csr_of(params, &p256());
    assert!(der.len() > at_least, "the request is {} bytes", der.len());
    der
}

/// `basicConstraints CA:true` as a requested extension (`rcgen` refuses `is_ca` in a request).
pub fn ca_extension() -> CustomExtension {
    let mut ext =
        CustomExtension::from_oid_content(&[2, 5, 29, 19], vec![0x30, 0x03, 0x01, 0x01, 0xff]);
    ext.set_criticality(true);
    ext
}

// ---- gRPC ----

/// A connected channel to the node port, trusting `ca_pem`, with `id` as client certificate.
pub async fn channel(port: u16, ca_pem: &str, id: Option<&ClientId>) -> Result<Channel, String> {
    let mut tls = ClientTlsConfig::new().ca_certificate(Certificate::from_pem(ca_pem));
    if let Some(id) = id {
        tls = tls.identity(Identity::from_pem(&id.cert_pem, &id.key_pem));
    }
    Endpoint::from_shared(format!("https://127.0.0.1:{port}"))
        .and_then(|e| e.tls_config(tls))
        .map_err(|e| format!("endpoint: {e}"))?
        .connect_timeout(ANSWER)
        .timeout(ANSWER)
        .connect()
        .await
        .map_err(|e| format!("connect: {e:?}"))
}

/// Calls `path` with one empty message and returns `(grpc-status, grpc-message)` from the headers
/// (a refusal) or the trailers. `Err`: the transport failed, no server answered.
pub async fn raw_call(channel: &Channel, path: &str) -> Result<(i32, String), String> {
    raw_call_sized(channel, path, 0).await
}

/// `raw_call` with a message of `len` zero bytes.
pub async fn raw_call_sized(
    channel: &Channel,
    path: &str,
    len: usize,
) -> Result<(i32, String), String> {
    // The gRPC frame: no compression flag, the length, the message.
    let mut frame = vec![0u8];
    frame.extend_from_slice(&u32::try_from(len).expect("a short message").to_be_bytes());
    frame.resize(5 + len, 0);
    let mut channel = channel.clone();
    let request = http::Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/grpc")
        .header("te", "trailers")
        .body(tonic::body::Body::new(Full::new(bytes::Bytes::from(frame))))
        .expect("a request");
    let exchange = async {
        std::future::poll_fn(|cx| channel.poll_ready(cx))
            .await
            .map_err(|e| format!("not ready: {e:?}"))?;
        let response = channel
            .call(request)
            .await
            .map_err(|e| format!("call: {e:?}"))?;
        let (parts, body) = response.into_parts();
        let trailers = body
            .collect()
            .await
            .map_err(|e| format!("body: {e:?}"))?
            .trailers()
            .cloned()
            .unwrap_or_default();
        let get = |name: &str| {
            parts
                .headers
                .get(name)
                .or_else(|| trailers.get(name))
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        let status = get("grpc-status")
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| format!("no grpc-status (HTTP {})", parts.status))?;
        Ok((status, get("grpc-message").unwrap_or_default()))
    };
    tokio::time::timeout(ANSWER, exchange)
        .await
        .map_err(|_| "no answer".to_string())?
}

/// The full path of every method of `service NodeGateway`, read from the `.proto` source.
pub fn gateway_methods() -> Vec<String> {
    let file = super::server::workspace_root().join("proto/workbench/node/v1/gateway.proto");
    let text = std::fs::read_to_string(&file).expect("gateway.proto");
    let service = text
        .split_once("service NodeGateway {")
        .expect("the service")
        .1
        .split_once('}')
        .expect("the end of the service")
        .0;
    service
        .lines()
        .filter_map(|l| l.trim().strip_prefix("rpc "))
        .map(|l| {
            let name = l.split('(').next().expect("a method name").trim();
            format!("/workbench.node.v1.NodeGateway/{name}")
        })
        .collect()
}

/// The two sides of one `Connect` stream. It sends what it is told to, in any order.
pub struct Session {
    send: mpsc::Sender<pb::DaemonMessage>,
    answers: Streaming<pb::ControlMessage>,
}

impl Session {
    /// Calls `Connect` with `first` already in the request stream (2.12 step 1; at most 64). `Err`
    /// is a refusal of the call itself; a later refusal is the last item of `next`.
    pub async fn open(
        channel: &Channel,
        first: Vec<pb::daemon_message::Body>,
    ) -> Result<Session, Status> {
        let (send, stream) = mpsc::channel(64);
        for body in first {
            send.try_send(pb::DaemonMessage { body: Some(body) })
                .expect("room for the first messages");
        }
        let mut client = NodeGatewayClient::new(channel.clone());
        let answers = tokio::time::timeout(ANSWER, client.connect(ReceiverStream::new(stream)))
            .await
            .expect("Connect answers in time")?
            .into_inner();
        Ok(Session { send, answers })
    }

    /// `false` when the stream has ended and takes no message.
    pub async fn send(&self, body: pb::daemon_message::Body) -> bool {
        self.send
            .send(pb::DaemonMessage { body: Some(body) })
            .await
            .is_ok()
    }

    /// The next answer; `Ok(None)` is a clean end, `Err` the final status.
    pub async fn next(&mut self) -> Result<Option<pb::ControlMessage>, Status> {
        tokio::time::timeout(ANSWER, self.answers.message())
            .await
            .expect("an answer or an end in time")
    }
}

/// `RenewCertificate` on `channel` with a request for a fresh key (2.15): the new identity, or the
/// refusal. The server issues only on a connection with an open `Session` (2.10 step 3).
pub async fn renew(channel: &Channel) -> Result<ClientId, Status> {
    let (key, csr_der) = csr();
    let answer = NodeGatewayClient::new(channel.clone())
        .renew_certificate(pb::RenewCertificateRequest { csr_der })
        .await?
        .into_inner();
    Ok(ClientId {
        cert_pem: answer.client_certificate_pem,
        key_pem: key.serialize_pem(),
    })
}

/// An `EXECUTION_FAILED` of an execution that was never dispatched, number `seq` of the daemon
/// stream `stream_id` of the node: valid by 06 section 2.1, so the server files it as
/// `not_dispatched` (2.18). `message` is its content.
pub fn event(node_id: &str, stream_id: &str, seq: u64, message: &str) -> pb::PlatformEvent {
    let now = std::time::UNIX_EPOCH.elapsed().expect("a clock after 1970");
    let id = || uuid::Uuid::now_v7().to_string();
    let run = id();
    let mut event = pb::PlatformEvent {
        event_id: id(),
        event_type: pb::EventType::ExecutionFailed as i32,
        schema_version: 1,
        organization_id: id(),
        workspace_id: Some(id()),
        project_id: Some(id()),
        workflow_run_id: Some(run.clone()),
        task_id: Some(id()),
        execution_id: Some(id()),
        node_id: Some(node_id.to_string()),
        stream_id: stream_id.to_string(),
        sequence: seq,
        fence: Some(1),
        occurred_at: Some(Default::default()),
        source: Some(pb::EventSource {
            r#type: "daemon".to_string(),
            id: node_id.to_string(),
        }),
        correlation_id: run,
        payload: Some(pb::platform_event::Payload::ExecutionFailed(
            pb::ExecutionFailedPayload {
                error: Some(pb::ErrorInfo {
                    code: "daemon.test".to_string(),
                    message: message.to_string(),
                }),
                ..Default::default()
            },
        )),
        ..Default::default()
    };
    // The type of the field is of a crate this one does not depend on.
    if let Some(at) = &mut event.occurred_at {
        at.seconds = now.as_secs() as i64;
    }
    event
}

// ---- raw TLS ----

fn client_config(ca_pem: &str, id: Option<&ClientId>) -> ClientConfig {
    let mut roots = RootCertStore::empty();
    for der in ders(ca_pem) {
        roots.add(CertificateDer::from(der)).expect("a root");
    }
    let builder = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .with_root_certificates(roots);
    let mut config = match id {
        Some(id) => builder
            .with_client_auth_cert(
                ders(&id.cert_pem)
                    .into_iter()
                    .map(CertificateDer::from)
                    .collect(),
                PrivateKeyDer::from_pem_slice(id.key_pem.as_bytes()).expect("a key"),
            )
            .expect("a client certificate"),
        None => builder.with_no_client_auth(),
    };
    config.alpn_protocols = vec![b"h2".to_vec()];
    config
}

/// The TLS settings of one client, kept so a second connection can resume the first session.
#[derive(Clone)]
pub struct TlsClient {
    config: Arc<ClientConfig>,
    /// TCP connections made through `channel`.
    connects: Arc<AtomicUsize>,
    /// Whether the last handshake of `channel` resumed a session.
    resumed: Arc<AtomicBool>,
    /// The source address of the connections; `None` lets the system choose.
    source: Option<Ipv4Addr>,
}

async fn handshake(
    config: Arc<ClientConfig>,
    port: u16,
    host: &str,
    source: Option<Ipv4Addr>,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>, String> {
    let tcp = async {
        let socket = TcpSocket::new_v4()?;
        if let Some(source) = source {
            socket.bind(SocketAddr::from((source, 0)))?;
        }
        socket
            .connect(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
            .await
    }
    .await
    .map_err(|e: std::io::Error| format!("tcp: {e}"))?;
    let name = ServerName::try_from(host.to_string()).expect("a server name");
    tokio_rustls::TlsConnector::from(config)
        .connect(name, tcp)
        .await
        .map_err(|e| format!("handshake: {e}"))
}

/// The connector of `TlsClient::channel`: our TLS under the HTTP/2 of `tonic`.
struct Connector {
    client: TlsClient,
    port: u16,
}

impl Service<http::Uri> for Connector {
    type Response = TokioIo<tokio_rustls::client::TlsStream<TcpStream>>;
    type Error = std::io::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, _: http::Uri) -> Self::Future {
        let (client, port) = (self.client.clone(), self.port);
        Box::pin(async move {
            client.connects.fetch_add(1, Ordering::SeqCst);
            let tls = handshake(client.config.clone(), port, "127.0.0.1", client.source)
                .await
                .map_err(std::io::Error::other)?;
            client.resumed.store(
                tls.get_ref().1.handshake_kind() == Some(HandshakeKind::Resumed),
                Ordering::SeqCst,
            );
            Ok(TokioIo::new(tls))
        })
    }
}

impl TlsClient {
    pub fn new(ca_pem: &str, id: Option<&ClientId>) -> TlsClient {
        TlsClient {
            config: Arc::new(client_config(ca_pem, id)),
            connects: Arc::default(),
            resumed: Arc::default(),
            source: None,
        }
    }

    /// The same client with this source address.
    pub fn with_source(mut self, source: Ipv4Addr) -> TlsClient {
        self.source = Some(source);
        self
    }

    /// A channel over one connection of this client. `connects` tells whether it was remade.
    pub async fn channel(&self, port: u16) -> Result<Channel, String> {
        let connector = Connector {
            client: self.clone(),
            port,
        };
        Endpoint::from_static("http://node.invalid")
            .timeout(ANSWER)
            .connect_with_connector(connector)
            .await
            .map_err(|e| format!("connect: {e:?}"))
    }

    /// A connection that has finished the TLS handshake and sends nothing; the caller reads or
    /// drops it, before `Server::finish`: the drain of the server waits for this connection.
    pub async fn silent(
        &self,
        port: u16,
    ) -> Result<tokio_rustls::client::TlsStream<TcpStream>, String> {
        handshake(self.config.clone(), port, "127.0.0.1", self.source).await
    }

    pub fn connects(&self) -> usize {
        self.connects.load(Ordering::SeqCst)
    }

    pub fn resumed(&self) -> bool {
        self.resumed.load(Ordering::SeqCst)
    }

    /// A TLS connection for `host`, then the HTTP/2 preface, then the first bytes of the server.
    /// `Err` holds the TLS or socket error: a rejected client certificate is a TLS alert here (in
    /// TLS 1.3 the client finishes its handshake before the server has checked the certificate).
    pub async fn probe(&self, port: u16, host: &str) -> Result<(), String> {
        let exchange = async {
            let mut tls = handshake(self.config.clone(), port, host, self.source).await?;
            // Preface and an empty SETTINGS frame.
            tls.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0")
                .await
                .map_err(|e| format!("write: {e}"))?;
            let mut first = [0u8; 9];
            tls.read_exact(&mut first)
                .await
                .map_err(|e| format!("read: {e}"))?;
            Ok(())
        };
        tokio::time::timeout(ANSWER, exchange)
            .await
            .map_err(|_| "no answer".to_string())?
    }
}

/// Records the chain the server presents and accepts nothing.
#[derive(Debug)]
struct Record {
    chain: Mutex<Vec<Vec<u8>>>,
    schemes: Vec<SignatureScheme>,
}

fn refused() -> rustls::Error {
    rustls::Error::General("test: nothing is accepted".to_string())
}

impl ServerCertVerifier for Record {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        *self.chain.lock().unwrap() = std::iter::once(end_entity)
            .chain(intermediates)
            .map(|c| c.to_vec())
            .collect();
        Err(refused())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(refused())
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(refused())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes.clone()
    }
}

/// The DER chain the listener on `port` presents to a client that asks for `host`.
pub async fn presented_chain(port: u16, host: &str) -> Vec<Vec<u8>> {
    let provider = provider();
    let record = Arc::new(Record {
        chain: Mutex::default(),
        schemes: provider
            .signature_verification_algorithms
            .supported_schemes(),
    });
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .dangerous()
        .with_custom_certificate_verifier(record.clone())
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_string()).expect("a server name");
    let tcp = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect to the node port");
    let outcome = tokio::time::timeout(
        ANSWER,
        tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, tcp),
    )
    .await
    .expect("handshake in time");
    assert!(outcome.is_err(), "the probe accepts nothing");
    std::mem::take(&mut *record.chain.lock().unwrap())
}
