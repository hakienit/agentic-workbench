//! `wb-daemon enroll`: the CA pin bootstrap of docs/specs/WB-008-tasks.md 2.6. The token and the
//! key are never logged, printed or put in an error.

use std::io::Write as _;
use std::io::{BufRead, IsTerminal, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use rcgen::{CertificateParams, KeyPair, PublicKeyData};
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use tonic::transport::{Channel, ClientTlsConfig, Endpoint, Identity};
use tonic::{Code, Status};
use uuid::Uuid;
use wb_proto::pb::node_gateway_client::NodeGatewayClient;
use wb_proto::pb::{EnrollRequest, NodeInfo};
use x509_parser::certificate::X509Certificate;
use x509_parser::extensions::GeneralName;
use x509_parser::pem::parse_x509_pem;

use crate::identity::{Kind, Url};
use crate::state::{FILE_LIMIT, sha256_hex};
use crate::{Failure, identity};

/// TCP connect and TLS handshake of the probe, together.
const PROBE_LIMIT: Duration = Duration::from_secs(10);
/// The only texts about a failed connection. Nothing that a peer or a library says is printed.
const TIMED_OUT: &str = "cannot connect to the control plane: timed out";
const NOT_ACCEPTED: &str =
    "cannot connect to the control plane: the server certificate was not accepted";
const FAILED: &str = "cannot connect to the control plane: the connection failed";
/// The largest message that the daemon takes from the control plane, on every call.
pub const MAX_MESSAGE: usize = 64 * 1024;
/// The second connection: TCP, TLS and HTTP/2 together. Nothing is sent yet.
pub const CONNECT_LIMIT: Duration = Duration::from_secs(10);
/// The `Enroll` call. No retry: the token works once.
const CALL_LIMIT: Duration = Duration::from_secs(30);
/// The one refusal that the server gives before it looks at the token (2.13).
const RATE_LIMITED: &str = "too many enroll requests from this address; try again later";
/// Ends every other failure from the moment the request is on its way.
const TOKEN_SPENT: &str = "The token may be used up: check the node list and create a new token.";
const MAX_CHAIN_CERTS: usize = 4;
const MAX_CHAIN_BYTES: usize = 16 * 1024;
const MAX_TOKEN_BYTES: u64 = 4096;

struct Token {
    url: Url,
    ca_sha256: String,
    secret: String,
}

/// `wbenroll1.<P>.<S>` (2.4).
fn parse_token(token: &str) -> Option<Token> {
    let mut parts = token.split('.');
    let (Some("wbenroll1"), Some(payload), Some(secret), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    if URL_SAFE_NO_PAD.decode(secret).ok()?.len() != 32 {
        return None;
    }
    let payload: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()?;
    let ca_sha256 = payload["ca_sha256"].as_str()?;
    let hex = ca_sha256.len() == 64
        && ca_sha256
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !hex || !matches!(payload["node_type"].as_str()?, "personal" | "shared") {
        return None;
    }
    Some(Token {
        url: identity::parse_url(payload["url"].as_str()?)?,
        ca_sha256: ca_sha256.to_owned(),
        secret: secret.to_owned(),
    })
}

/// `--token-file`, else a prompt without echo at a terminal, else one line of stdin. The error
/// names no path: a token typed in place of the file name must not come back.
pub fn read_token(file: Option<&Path>) -> Result<String, Failure> {
    let failed = |what: &str, e: std::io::Error| {
        Failure::Failed(format!("cannot read the token {what}: {}", e.kind()))
    };
    if let Some(path) = file {
        return identity::read_small(path, MAX_TOKEN_BYTES).map_err(|e| failed("file", e));
    }
    if std::io::stdin().is_terminal() {
        return rpassword::prompt_password("Enrollment token: ")
            .map_err(|e| failed("from the terminal", e));
    }
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .take(MAX_TOKEN_BYTES)
        .read_line(&mut line)
        .map_err(|e| failed("from stdin", e))?;
    Ok(line)
}

fn unreachable_plane(why: &'static str) -> Failure {
    Failure::Failed(why.to_owned())
}

/// The provider that `tonic` takes too (feature `tls-ring`).
#[allow(
    deprecated,
    reason = "deprecated for its lack of post-quantum key exchange; aws-lc is not allowed (2.3)"
)]
fn ring_provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The standard verifier takes a certificate with no extended key usage extension for every
/// purpose (ADR-0017, SP-03), so the presence of `serverAuth` is checked here.
fn has_server_auth(der: &[u8]) -> bool {
    x509_parser::parse_x509_certificate(der).is_ok_and(
        |(_, cert)| matches!(cert.extended_key_usage(), Ok(Some(usage)) if usage.value.server_auth),
    )
}

/// The standard verifier with the pinned CA as the only trust root, then one more refusal. It runs
/// in the handshake of every connection that carries the token or the identity, not only in the
/// probe. `refused` is set when it says no, so the caller need not read the error of a library.
fn pinned_verifier(
    ca: &[u8],
    refused: Arc<AtomicBool>,
) -> Result<Arc<dyn ServerCertVerifier>, rustls::Error> {
    #[derive(Debug)]
    struct RequireServerAuth(Arc<WebPkiServerVerifier>, Arc<AtomicBool>);

    impl RequireServerAuth {
        fn note<T>(&self, result: Result<T, rustls::Error>) -> Result<T, rustls::Error> {
            if result.is_err() {
                self.1.store(true, Ordering::Relaxed);
            }
            result
        }
    }

    impl ServerCertVerifier for RequireServerAuth {
        fn verify_server_cert(
            &self,
            end_entity: &CertificateDer<'_>,
            intermediates: &[CertificateDer<'_>],
            server_name: &ServerName<'_>,
            ocsp_response: &[u8],
            now: UnixTime,
        ) -> Result<ServerCertVerified, rustls::Error> {
            let verified = self.0.verify_server_cert(
                end_entity,
                intermediates,
                server_name,
                ocsp_response,
                now,
            );
            self.note(verified.and_then(|verified| {
                if has_server_auth(end_entity) {
                    Ok(verified)
                } else {
                    Err(rustls::Error::InvalidCertificate(
                        CertificateError::InvalidPurpose,
                    ))
                }
            }))
        }

        fn verify_tls12_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            self.note(self.0.verify_tls12_signature(message, cert, dss))
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            self.note(self.0.verify_tls13_signature(message, cert, dss))
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            self.0.supported_verify_schemes()
        }
    }

    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(ca.to_vec()))?;
    let standard = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), ring_provider())
        .build()
        .map_err(|_| rustls::Error::InvalidCertificate(CertificateError::BadEncoding))?;
    Ok(Arc::new(RequireServerAuth(standard, refused)))
}

/// Reads the certificate chain that the listener presents and returns the certificate whose DER
/// hash the token pins. The handshake never completes and no application data is sent.
async fn probe(url: &Url, ca_sha256: &str, limit: Duration) -> Result<Vec<u8>, Failure> {
    /// Records the chain and accepts nothing. Private to this function on purpose.
    #[derive(Debug)]
    struct Record {
        chain: Mutex<Vec<Vec<u8>>>,
        schemes: Vec<SignatureScheme>,
    }

    fn refused() -> rustls::Error {
        rustls::Error::General("probe: nothing is accepted".to_owned())
    }

    impl ServerCertVerifier for Record {
        fn verify_server_cert(
            &self,
            end_entity: &CertificateDer<'_>,
            intermediates: &[CertificateDer<'_>],
            _server_name: &ServerName<'_>,
            _ocsp_response: &[u8],
            _now: UnixTime,
        ) -> Result<ServerCertVerified, rustls::Error> {
            *self.chain.lock().unwrap_or_else(PoisonError::into_inner) =
                std::iter::once(end_entity)
                    .chain(intermediates)
                    .map(|cert| cert.to_vec())
                    .collect();
            Err(refused())
        }

        fn verify_tls12_signature(
            &self,
            _message: &[u8],
            _cert: &CertificateDer<'_>,
            _dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            Err(refused())
        }

        fn verify_tls13_signature(
            &self,
            _message: &[u8],
            _cert: &CertificateDer<'_>,
            _dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            Err(refused())
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            self.schemes.clone()
        }
    }

    let provider = ring_provider();
    let record = Arc::new(Record {
        chain: Mutex::default(),
        schemes: provider
            .signature_verification_algorithms
            .supported_schemes(),
    });
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| unreachable_plane(FAILED))?
        .dangerous()
        .with_custom_certificate_verifier(record.clone())
        .with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec()];
    let name = ServerName::try_from(url.host.clone()).map_err(|_| unreachable_plane(FAILED))?;
    let handshake = async {
        let tcp =
            tokio::net::TcpStream::connect((url.host.as_str(), url.port.unwrap_or(443))).await?;
        tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(name, tcp)
            .await
            .map(drop)
    };
    let outcome = tokio::time::timeout(limit, handshake)
        .await
        .map_err(|_| unreachable_plane(TIMED_OUT))?;

    let mut chain =
        std::mem::take(&mut *record.chain.lock().unwrap_or_else(PoisonError::into_inner));
    // The handshake always fails here; an empty chain means that it failed before the certificate.
    drop(outcome);
    if chain.is_empty() {
        return Err(unreachable_plane(FAILED));
    }
    if too_large(&chain) {
        return Err(Failure::Failed(
            "the certificate chain of the control plane is too large".to_owned(),
        ));
    }
    let pinned = chain
        .iter()
        .position(|der| sha256_hex(der) == ca_sha256)
        .ok_or_else(|| Failure::Failed("CA does not match token".to_owned()))?;
    Ok(chain.swap_remove(pinned))
}

fn too_large(chain: &[Vec<u8>]) -> bool {
    chain.len() > MAX_CHAIN_CERTS || chain.iter().map(Vec::len).sum::<usize>() > MAX_CHAIN_BYTES
}

pub fn pem(der: &[u8]) -> String {
    let body = STANDARD.encode(der);
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for (i, c) in body.chars().enumerate() {
        if i > 0 && i % 64 == 0 {
            out.push('\n');
        }
        out.push(c);
    }
    out.push_str("\n-----END CERTIFICATE-----\n");
    out
}

/// Only the reasons of 2.7 are understood; the text of any other answer is not printed.
fn refusal(status: &Status) -> String {
    match (status.code(), status.message()) {
        (Code::PermissionDenied, "token_refused") => {
            "the control plane refused the token (unknown, used, expired or withdrawn)".to_owned()
        }
        (Code::InvalidArgument, "bad_request") => {
            "the control plane refused the request".to_owned()
        }
        (Code::ResourceExhausted, "rate_limited") => RATE_LIMITED.to_owned(),
        (code, _) => format!("enrollment failed ({code:?})"),
    }
}

/// The connection that carries the token (`enroll`) or the identity (`run`): the pinned CA is the
/// only trust root, and `pinned_verifier` checks chain, host, expiry and EKU. `enroll` gives no
/// identity, also with `--force` (docs/p0/04 section 6). The error is one of the three fixed texts.
pub async fn connect(
    url: &Url,
    ca: &[u8],
    identity: Option<Identity>,
    limit: Duration,
    tune: impl FnOnce(Endpoint) -> Endpoint,
) -> Result<Channel, &'static str> {
    let refused = Arc::new(AtomicBool::new(false));
    let verifier = pinned_verifier(ca, refused.clone()).map_err(|_| NOT_ACCEPTED)?;
    let mut tls = ClientTlsConfig::new();
    if let Some(identity) = identity {
        tls = tls.identity(identity);
    }
    let endpoint = Endpoint::from_shared(url.text.clone())
        .and_then(|e| e.tls_config_with_verifier(tls, verifier))
        .map_err(|_| FAILED)?;
    tokio::time::timeout(limit, tune(endpoint).connect())
        .await
        .map_err(|_| TIMED_OUT)?
        .map_err(|_| {
            if refused.load(Ordering::Relaxed) {
                NOT_ACCEPTED
            } else {
                FAILED
            }
        })
}

/// Everything from the send on. The error is the reason only; the caller adds [`TOKEN_SPENT`] in
/// one place to every one but [`RATE_LIMITED`], so no failure here can leave it out.
async fn send_and_store(
    data: &Path,
    channel: Channel,
    request: EnrollRequest,
    key: &KeyPair,
    ca: &[u8],
    url: &Url,
    limit: Duration,
) -> Result<(Uuid, Kind), String> {
    let mut client = NodeGatewayClient::new(channel).max_decoding_message_size(MAX_MESSAGE);
    let answer = tokio::time::timeout(limit, client.enroll(request))
        .await
        .map_err(|_| "the control plane did not answer in time".to_owned())?
        .map_err(|status| refusal(&status))?
        .into_inner();

    // Everything is checked before the first write.
    let bad = |what: &str| format!("the answer of the control plane: {what}");
    let node_id = Uuid::parse_str(&answer.node_id).map_err(|_| bad("node id is not a UUID"))?;
    if der_of(&answer.ca_certificate_pem).as_deref() != Some(ca) {
        return Err(bad("CA certificate differs from the pinned one"));
    }
    let cert = cert_for(&answer.client_certificate_pem, key, node_id)
        .ok_or_else(|| bad("client certificate is not for the key of this node"))?;

    let kind = kind_of(&answer.node_kind, answer.owner_user_id.as_deref())
        .ok_or_else(|| bad("node kind and owner do not fit together"))?;

    identity::store(
        data,
        [
            &key.serialize_pem(),
            &pem(&cert),
            &pem(ca),
            &identity::node_toml(node_id, url, kind),
        ],
    )
    .map_err(|e| format!("{}: cannot store the identity: {e}", data.display()))?;
    Ok((node_id, kind))
}

/// The kind and the owner of an answer (docs/p0/04 section 6). An empty kind is an old server: the
/// node is stored with an unknown kind and refuses all work. A word outside the list, `personal`
/// without a valid owner and `shared` with an owner are `None`: the answer is bad and nothing is
/// stored. The owner of an old answer is not read: no kind is stored, so no owner is.
fn kind_of(kind: &str, owner: Option<&str>) -> Option<Kind> {
    match (kind, owner) {
        ("", _) => Some(Kind::Unknown),
        ("shared", None) => Some(Kind::Shared),
        ("personal", Some(owner)) => identity::owner_id(owner).map(Kind::Personal),
        _ => None,
    }
}

/// What the person reads after a good `enroll`: whose work the node will take.
fn who(kind: Kind) -> String {
    match kind {
        Kind::Personal(owner) => format!("node_kind: personal\nowner_user_id: {owner}\n"),
        Kind::Shared => "node_kind: shared\n".to_owned(),
        Kind::Unknown => "node_kind: unknown\nThis node will refuse all work: the control plane \
             did not report the kind of the node. Update the control plane and enroll the node \
             again (wb-daemon enroll --force).\n"
            .to_owned(),
    }
}

/// What the server accepts (A-04 security condition 4): at most 255 bytes and no control
/// character. An empty name, or one that is not UTF-8, is `unknown`.
fn bounded_hostname(raw: &[u8]) -> String {
    let mut name = String::new();
    for c in std::str::from_utf8(raw).unwrap_or_default().trim().chars() {
        if c.is_control() {
            continue;
        }
        if name.len() + c.len_utf8() > 255 {
            break;
        }
        name.push(c);
    }
    if name.is_empty() {
        "unknown".to_owned()
    } else {
        name
    }
}

fn hostname() -> String {
    bounded_hostname(rustix::system::uname().nodename().to_bytes())
}

/// A new P-256 key and its CSR in DER.
pub fn new_key() -> Result<(KeyPair, Vec<u8>), rcgen::Error> {
    // Not `KeyPair::generate`: in rcgen 0.14.12 that is P-384, and the control plane takes P-256.
    let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    let csr = CertificateParams::new(Vec::new())?.serialize_request(&key)?;
    Ok((key, csr.der().to_vec()))
}

/// The DER of the certificate in `text`, if it is one that the node `node_id` can use with `key`:
/// for that key, extended key usage `clientAuth`, exactly one URI name `urn:wb:node:<id>` with that
/// id, and small enough for `cert.pem` to be read back. Of `enroll` and of the renewal.
pub fn cert_for(text: &str, key: &KeyPair, node_id: Uuid) -> Option<Vec<u8>> {
    der_of(text).filter(|der| {
        x509_parser::parse_x509_certificate(der).is_ok_and(|(rest, c)| {
            rest.is_empty()
                && c.public_key().raw == key.subject_public_key_info()
                && c.extended_key_usage()
                    .is_ok_and(|eku| eku.is_some_and(|eku| eku.value.client_auth))
                && names_node(&c, node_id)
        }) && pem(der).len() <= FILE_LIMIT
    })
}

fn names_node(cert: &X509Certificate, node_id: Uuid) -> bool {
    let Ok(Some(names)) = cert.subject_alternative_name() else {
        return false;
    };
    let mut uris = names
        .value
        .general_names
        .iter()
        .filter_map(|name| match name {
            GeneralName::URI(uri) => Some(*uri),
            _ => None,
        });
    let urn = format!("urn:wb:node:{node_id}");
    uris.next() == Some(urn.as_str()) && uris.next().is_none()
}

/// The DER of the first PEM block.
pub fn der_of(text: &str) -> Option<Vec<u8>> {
    let (_, block) = parse_x509_pem(text.as_bytes()).ok()?;
    (block.label == "CERTIFICATE").then_some(block.contents)
}

pub async fn enroll(
    data: &Path,
    force: bool,
    read_token: impl FnOnce() -> Result<String, Failure>,
) -> Result<String, Failure> {
    identity::start_checks(data)?;
    enroll_checked(data, force, read_token, (CONNECT_LIMIT, CALL_LIMIT)).await
}

/// What follows the start checks.
async fn enroll_checked(
    data: &Path,
    force: bool,
    read_token: impl FnOnce() -> Result<String, Failure>,
    (connect_limit, call_limit): (Duration, Duration),
) -> Result<String, Failure> {
    let _lock = identity::lock_enroll(data)?;
    let io = |e: std::io::Error| Failure::Failed(format!("{}: {e}", data.display()));
    // The start checks skip the recovery while another `enroll` holds the lock, and that one may
    // have died between its two renames since: `store` would delete the only complete identity.
    identity::recover(data).map_err(io)?;
    // Before the token is read and before any connection.
    if !force && identity::current(data).map_err(io)?.is_some() {
        return Err(Failure::Failed(format!(
            "{}: already enrolled; use --force to replace the identity",
            data.display()
        )));
    }
    let token = parse_token(read_token()?.trim()).ok_or(Failure::Usage(Some(
        "the input is not a valid enrollment token",
    )))?;

    // The token is not sent before the pin holds.
    let ca = probe(&token.url, &token.ca_sha256, PROBE_LIMIT).await?;

    let key_failed = |e: rcgen::Error| Failure::Failed(format!("cannot make a key: {e}"));
    let (key, csr_der) = new_key().map_err(key_failed)?;
    let request = EnrollRequest {
        token_secret: token.secret,
        csr_der,
        node_info: Some(NodeInfo {
            hostname: hostname(),
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
        }),
    };
    let channel = connect(&token.url, &ca, None, connect_limit, |endpoint| endpoint)
        .await
        .map_err(unreachable_plane)?;
    let (node_id, kind) = send_and_store(data, channel, request, &key, &ca, &token.url, call_limit)
        .await
        .map_err(|why| {
            Failure::Failed(match why.as_str() {
                RATE_LIMITED => why,
                _ => format!("{why}. {TOKEN_SPENT}"),
            })
        })?;

    // The state of an earlier identity says nothing about this one. The new identity is stored,
    // so a failure here is not a failure of the command.
    match std::fs::remove_file(data.join("state.json")) {
        // Not `eprintln!`: with a closed stderr it panics, and the command has succeeded.
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            let _ = writeln!(
                std::io::stderr(),
                "wb-daemon: warning: cannot remove state.json: {e}; `status` may show an old state"
            );
        }
        _ => {}
    }
    Ok(format!(
        "node_id: {node_id}\npubkey_sha256: {}\n{}",
        sha256_hex(&key.subject_public_key_info()),
        who(kind)
    ))
}

/// The test PKI, also of the session tests.
#[cfg(test)]
pub mod testing {
    use std::net::{IpAddr, Ipv4Addr};

    use rcgen::{
        BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
        KeyUsagePurpose, PublicKeyData, SanType, SignatureAlgorithm,
    };

    pub fn p256() -> KeyPair {
        KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap()
    }

    pub struct Ca {
        pub pem: String,
        pub der: Vec<u8>,
        pub issuer: Issuer<'static, KeyPair>,
    }

    impl Ca {
        pub fn new() -> Self {
            let key = p256();
            let mut params = CertificateParams::new(Vec::new()).unwrap();
            params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
            params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
            // Two CAs of this test must differ by more than their key.
            params
                .distinguished_name
                .push(rcgen::DnType::CommonName, "wb test CA");
            let cert = params.self_signed(&key).unwrap();
            Ca {
                pem: cert.pem(),
                der: cert.der().to_vec(),
                issuer: Issuer::new(params, key),
            }
        }

        /// Certificate and key of a listener.
        pub fn leaf(&self, ip: u8, usage: Option<ExtendedKeyUsagePurpose>) -> (String, String) {
            let key = p256();
            let mut params = CertificateParams::new(Vec::new()).unwrap();
            params.subject_alt_names =
                vec![SanType::IpAddress(IpAddr::V4(Ipv4Addr::new(127, 0, 0, ip)))];
            params.extended_key_usages = usage.into_iter().collect();
            let cert = params.signed_by(&key, &self.issuer).unwrap();
            (cert.pem(), key.serialize_pem())
        }

        /// The listener of a correct control plane: its own leaf, then this CA.
        pub fn chain(&self) -> (String, String) {
            let (leaf, key) = self.leaf(1, Some(ExtendedKeyUsagePurpose::ServerAuth));
            (format!("{leaf}{}", self.pem), key)
        }
    }

    /// The public key bits of a CSR.
    pub struct CsrKey(pub Vec<u8>);

    impl PublicKeyData for CsrKey {
        fn der_bytes(&self) -> &[u8] {
            &self.0
        }

        fn algorithm(&self) -> &'static SignatureAlgorithm {
            &rcgen::PKCS_ECDSA_P256_SHA256
        }
    }

    /// What the control plane puts into a certificate of the node `node_id`.
    pub fn node_params(node_id: &str) -> CertificateParams {
        let mut params = CertificateParams::new(Vec::new()).unwrap();
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        let urn = format!("urn:wb:node:{node_id}");
        params.subject_alt_names = vec![SanType::URI(urn.try_into().unwrap())];
        params
    }
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;
    use std::net::TcpListener;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;

    use rcgen::ExtendedKeyUsagePurpose;
    use tonic::transport::server::TcpIncoming;
    use tonic::transport::{Identity, Server, ServerTlsConfig};
    use tonic::{Request, Response};
    use wb_proto::pb;
    use wb_proto::pb::EnrollResponse;
    use wb_proto::pb::node_gateway_server::{NodeGateway, NodeGatewayServer};
    use x509_parser::prelude::FromDer;

    use super::testing::{Ca, CsrKey, node_params, p256};
    use super::*;
    use crate::identity::testing::TempDir;

    const NODE_ID: &str = "0195c3a0-0000-7000-8000-000000000001";
    /// The full text for a node of an unknown kind, written out here and not taken from `who`.
    const NO_KIND: &str = "node_kind: unknown\nThis node will refuse all work: the control plane \
        did not report the kind of the node. Update the control plane and enroll the node \
        again (wb-daemon enroll --force).\n";
    const OWNER: &str = "0195c3a0-0000-7000-8000-000000000042";

    #[derive(Clone, Copy, PartialEq)]
    enum Answer {
        Good,
        NodeIdNotUuid,
        OtherCa,
        OtherKey,
        Refused(Code, &'static str),
        /// Takes the request and never answers.
        Silent,
        /// An answer above `MAX_MESSAGE`.
        Huge,
        /// Takes the request and breaks the stream: no gRPC answer at all.
        Broken,
        /// A good answer with this `node_kind` and `owner_user_id`.
        Kinded(&'static str, Option<&'static str>),
    }

    /// What reached the `Enroll` handler: the token secret and the SHA-256 of the CSR key.
    type Seen = Arc<Mutex<Vec<(String, String)>>>;

    struct Fake {
        ca: Arc<Ca>,
        answer: Answer,
        seen: Seen,
    }

    #[tonic::async_trait]
    impl NodeGateway for Fake {
        type ConnectStream = tonic::codegen::BoxStream<pb::ControlMessage>;

        async fn enroll(
            &self,
            request: Request<EnrollRequest>,
        ) -> Result<Response<EnrollResponse>, Status> {
            let request = request.into_inner();
            let (_, csr) = x509_parser::certification_request::X509CertificationRequest::from_der(
                &request.csr_der,
            )
            .unwrap();
            let spki = &csr.certification_request_info.subject_pki;
            // DER length of a P-256 `SubjectPublicKeyInfo`; the real server takes nothing else.
            assert_eq!(spki.raw.len(), 91, "the CSR key is not P-256");
            self.seen
                .lock()
                .unwrap()
                .push((request.token_secret, sha256_hex(spki.raw)));
            match self.answer {
                Answer::Refused(code, reason) => return Err(Status::new(code, reason)),
                Answer::Silent => std::future::pending().await,
                Answer::Broken => panic!("the fake server breaks the stream on purpose"),
                _ => {}
            }
            let key = if self.answer == Answer::OtherKey {
                p256().der_bytes().to_vec()
            } else {
                spki.subject_public_key.data.to_vec()
            };
            let cert = node_params(NODE_ID)
                .signed_by(&CsrKey(key), &self.ca.issuer)
                .unwrap();
            Ok(Response::new(EnrollResponse {
                node_id: match self.answer {
                    Answer::NodeIdNotUuid => "../../escape".to_owned(),
                    Answer::Huge => "x".repeat(MAX_MESSAGE),
                    _ => NODE_ID.to_owned(),
                },
                client_certificate_pem: cert.pem(),
                ca_certificate_pem: match self.answer {
                    Answer::OtherCa => Ca::new().pem,
                    _ => self.ca.pem.clone(),
                },
                node_kind: match self.answer {
                    Answer::Kinded(kind, _) => kind.to_owned(),
                    _ => String::new(),
                },
                owner_user_id: match self.answer {
                    Answer::Kinded(_, owner) => owner.map(str::to_owned),
                    _ => None,
                },
                ..Default::default()
            }))
        }

        async fn renew_certificate(
            &self,
            _: Request<pb::RenewCertificateRequest>,
        ) -> Result<Response<pb::RenewCertificateResponse>, Status> {
            Err(Status::unimplemented(""))
        }

        async fn connect(
            &self,
            _: Request<tonic::Streaming<pb::DaemonMessage>>,
        ) -> Result<Response<Self::ConnectStream>, Status> {
            Err(Status::unimplemented(""))
        }

        async fn upload_artifact(
            &self,
            _: Request<tonic::Streaming<pb::ArtifactChunk>>,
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

    /// A gRPC listener with the given chain and key. Returns its port and what `Enroll` saw.
    fn serve(ca: &Arc<Ca>, (chain, key): (String, String), answer: Answer) -> (u16, Seen) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Seen::default();
        let fake = Fake {
            ca: ca.clone(),
            answer,
            seen: seen.clone(),
        };
        let listener = tokio::net::TcpListener::from_std(listener).unwrap();
        tokio::spawn(
            Server::builder()
                .tls_config(ServerTlsConfig::new().identity(Identity::from_pem(chain, key)))
                .unwrap()
                .add_service(NodeGatewayServer::new(fake))
                .serve_with_incoming(TcpIncoming::from(listener)),
        );
        (port, seen)
    }

    fn secret() -> String {
        URL_SAFE_NO_PAD.encode([7u8; 32])
    }

    fn token_with(json: &str, secret: &str) -> String {
        format!("wbenroll1.{}.{secret}", URL_SAFE_NO_PAD.encode(json))
    }

    fn token(port: u16, ca: &Ca) -> String {
        token_with(
            &format!(
                r#"{{"url":"https://127.0.0.1:{port}","ca_sha256":"{}","node_type":"personal"}}"#,
                sha256_hex(&ca.der)
            ),
            &secret(),
        )
    }

    async fn run(data: &Path, force: bool, token: String) -> Result<String, Failure> {
        enroll(data, force, move || Ok(format!("{token}\n"))).await
    }

    fn message(result: Result<String, Failure>) -> String {
        match result {
            Err(Failure::Failed(message)) => message,
            other => panic!("expected a failure, got {other:?}"),
        }
    }

    fn mode(path: PathBuf) -> u32 {
        std::fs::symlink_metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    }

    /// The `enroll` that held the lock during the start checks of this one has since died between
    /// its two renames.
    #[tokio::test]
    async fn a_swap_cut_in_two_after_the_start_checks_is_finished_under_the_lock() {
        let tmp = TempDir::new();
        let data = tmp.path();
        identity::start_checks(data).unwrap();
        identity::store(data, ["key", "cert", "ca", "toml"]).unwrap();
        std::fs::rename(data.join("identity"), data.join("identity.new")).unwrap();

        let read = || panic!("the token was read");
        let error = message(enroll_checked(data, false, read, (CONNECT_LIMIT, CALL_LIMIT)).await);
        assert!(error.contains("already enrolled"), "{error}");
        let node_toml = std::fs::read_to_string(data.join("identity/node.toml"));
        assert_eq!(node_toml.unwrap(), "toml");
        assert!(!data.join("identity.new").exists());
    }

    #[tokio::test]
    async fn enroll_stores_the_identity_closed_and_force_replaces_it() {
        let ca = Arc::new(Ca::new());
        let (port, seen) = serve(&ca, ca.chain(), Answer::Good);
        let tmp = TempDir::new();
        let data = tmp.path().join("data");
        std::fs::create_dir(&data).unwrap();
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(data.join("state.json"), r#"{"state":"disabled"}"#).unwrap();

        let out = run(&data, false, token(port, &ca)).await.unwrap();
        let (sent, hash) = seen.lock().unwrap()[0].clone();
        assert_eq!(sent, secret());
        // The fake plane sends no kind, as an old server: the node is stored with an unknown kind.
        // The old two lines stay as they were; the new lines follow in full.
        assert_eq!(
            out,
            format!("node_id: {NODE_ID}\npubkey_sha256: {hash}\n{NO_KIND}")
        );
        let identity = data.join("identity");
        assert_eq!(mode(identity.clone()), 0o700);
        for file in ["key.pem", "cert.pem", "ca.pem", "node.toml"] {
            assert_eq!(mode(identity.join(file)), 0o600, "{file}");
        }
        assert_eq!(std::fs::read_dir(&identity).unwrap().count(), 4);
        assert_eq!(
            std::fs::read_to_string(identity.join("node.toml")).unwrap(),
            format!("node_id = \"{NODE_ID}\"\ncontrol_plane_url = \"https://127.0.0.1:{port}\"\n")
        );
        let stored_ca = std::fs::read_to_string(identity.join("ca.pem")).unwrap();
        assert_eq!(der_of(&stored_ca), Some(ca.der.clone()));
        assert!(!data.join("state.json").exists(), "stale state removed");
        // `status` reads the same key: its hash is the one of the CSR.
        let status = crate::state::status(&data).unwrap();
        assert!(
            status.contains(&format!("pubkey_sha256: {hash}\n")),
            "{status}"
        );
        for stored in std::fs::read_dir(&identity).unwrap() {
            let text = std::fs::read_to_string(stored.unwrap().path()).unwrap();
            assert!(!text.contains(&secret()), "the token is in no file");
        }

        let out = run(&data, true, token(port, &ca)).await.unwrap();
        let (_, new_hash) = seen.lock().unwrap()[1].clone();
        assert_ne!(hash, new_hash);
        assert!(out.contains(&new_hash));
        assert!(crate::state::status(&data).unwrap().contains(&new_hash));
        assert!(!data.join("identity.new").exists() && !data.join("identity.old").exists());
    }

    fn stored_toml(data: &Path) -> String {
        std::fs::read_to_string(data.join("identity/node.toml")).unwrap()
    }

    /// 12A-06: kind and owner come from the answer; the file and the printed text say them.
    #[tokio::test]
    async fn the_kind_and_the_owner_of_the_answer_are_stored_and_printed() {
        let ca = Arc::new(Ca::new());
        let toml = |port: u16| {
            format!("node_id = \"{NODE_ID}\"\ncontrol_plane_url = \"https://127.0.0.1:{port}\"\n")
        };
        let cases = [
            (
                Answer::Kinded("personal", Some(OWNER)),
                format!("node_kind: personal\nowner_user_id: {OWNER}\n"),
                4,
            ),
            (
                Answer::Kinded("shared", None),
                "node_kind: shared\n".to_owned(),
                3,
            ),
            (Answer::Kinded("", None), NO_KIND.to_owned(), 2),
            (Answer::Good, NO_KIND.to_owned(), 2),
        ];
        for (answer, printed, lines) in cases {
            let (port, _) = serve(&ca, ca.chain(), answer);
            let tmp = TempDir::new();
            let out = run(tmp.path(), false, token(port, &ca)).await.unwrap();
            let (_, tail) = out.split_once("pubkey_sha256: ").unwrap();
            let (_, tail) = tail.split_once('\n').unwrap();
            assert_eq!(tail, printed, "{out}");
            let stored = stored_toml(tmp.path());
            assert_eq!(stored.lines().count(), lines, "{stored}");
            let own = match answer {
                Answer::Kinded("personal", _) => {
                    format!("node_kind = \"personal\"\nowner_user_id = \"{OWNER}\"\n")
                }
                Answer::Kinded("shared", _) => "node_kind = \"shared\"\n".to_owned(),
                _ => String::new(),
            };
            assert_eq!(stored, format!("{}{own}", toml(port)));
            assert_eq!(mode(tmp.path().join("identity/node.toml")), 0o600);
            // `run` reads the same value back.
            let dir = tmp.path().join("identity");
            let loaded = crate::state::load(tmp.path(), &dir).unwrap_or_else(|_| panic!("load"));
            let want = match answer {
                Answer::Kinded("personal", _) => Kind::Personal(OWNER.parse().unwrap()),
                Answer::Kinded("shared", _) => Kind::Shared,
                _ => Kind::Unknown,
            };
            assert_eq!(loaded.kind, want);
        }
    }

    /// A bad kind or owner in the answer: the command fails and stores nothing.
    #[tokio::test]
    async fn a_kind_or_owner_that_does_not_fit_stores_nothing() {
        let ca = Arc::new(Ca::new());
        for (kind, owner) in [
            // The nil UUID is no owner.
            ("personal", Some("00000000-0000-0000-0000-000000000000")),
            ("personal", None),
            ("personal", Some("")),
            ("personal", Some("not-a-uuid")),
            ("personal", Some("0195C3A0-0000-7000-8000-000000000042")),
            ("shared", Some(OWNER)),
            ("shared", Some("")),
            ("admin", None),
            ("Personal", Some(OWNER)),
            ("unknown", None),
        ] {
            let (port, seen) = serve(&ca, ca.chain(), Answer::Kinded(kind, owner));
            let tmp = TempDir::new();
            let error = message(run(tmp.path(), false, token(port, &ca)).await);
            let case = format!("{kind} {owner:?}: {error}");
            assert!(error.contains("the answer of the control plane"), "{case}");
            assert!(error.ends_with(TOKEN_SPENT), "{case}");
            assert_eq!(seen.lock().unwrap().len(), 1, "{case}");
            assert!(identity::current(tmp.path()).unwrap().is_none(), "{case}");
            assert!(!tmp.path().join("identity.new").exists(), "{case}");
            assert!(!tmp.path().join("identity").exists(), "{case}");
        }
    }

    /// Fails, sends no `Enroll`, writes no identity.
    async fn refused_without_a_token(ca: &Arc<Ca>, listener: (String, String), expected: &str) {
        let (port, seen) = serve(ca, listener, Answer::Good);
        let tmp = TempDir::new();
        let result = run(tmp.path(), false, token(port, ca)).await;
        assert!(seen.lock().unwrap().is_empty(), "the token was sent");
        let error = message(result);
        assert!(error.contains(expected), "{error}");
        assert!(!error.contains(&secret()), "{error}");
        assert!(!error.contains(TOKEN_SPENT), "nothing was sent: {error}");
        assert!(identity::current(tmp.path()).unwrap().is_none());
    }

    #[tokio::test]
    async fn a_server_of_another_ca_never_receives_the_token() {
        let ca = Arc::new(Ca::new());
        // Correct in every way under its own CA.
        refused_without_a_token(&ca, Ca::new().chain(), "CA does not match token").await;
    }

    #[tokio::test]
    async fn the_genuine_ca_certificate_beside_a_foreign_leaf_is_not_enough() {
        let ca = Arc::new(Ca::new());
        let (leaf, key) = Ca::new().leaf(1, Some(ExtendedKeyUsagePurpose::ServerAuth));
        refused_without_a_token(&ca, (format!("{leaf}{}", ca.pem), key), NOT_ACCEPTED).await;
    }

    #[tokio::test]
    async fn a_wrong_host_or_a_certificate_without_server_auth_is_refused() {
        let ca = Arc::new(Ca::new());
        for (ip, usage) in [
            (2, Some(ExtendedKeyUsagePurpose::ServerAuth)),
            (1, Some(ExtendedKeyUsagePurpose::ClientAuth)),
            // No extension at all: the standard verifier alone would accept it.
            (1, None),
        ] {
            let (leaf, key) = ca.leaf(ip, usage);
            refused_without_a_token(&ca, (format!("{leaf}{}", ca.pem), key), NOT_ACCEPTED).await;
        }
    }

    /// Why the verifier says no, one case for each cause.
    #[test]
    fn the_verifier_refuses_each_bad_certificate_for_its_own_reason_and_records_it() {
        let ca = Ca::new();
        let server_auth = Some(ExtendedKeyUsagePurpose::ServerAuth);
        let client_auth = Some(ExtendedKeyUsagePurpose::ClientAuth);
        let cases = [
            (ca.leaf(1, server_auth.clone()).0, "accepted"),
            (Ca::new().leaf(1, server_auth.clone()).0, "BadSignature"),
            (ca.leaf(2, server_auth).0, "NotValidForName"),
            (ca.leaf(1, client_auth).0, "InvalidPurpose"),
            (ca.leaf(1, None).0, "InvalidPurpose"),
        ];
        let name = ServerName::try_from("127.0.0.1").unwrap();
        for (leaf, expected) in cases {
            let refused = Arc::new(AtomicBool::new(false));
            let verifier = pinned_verifier(&ca.der, refused.clone()).unwrap();
            let der = CertificateDer::from(der_of(&leaf).unwrap());
            let result = verifier.verify_server_cert(&der, &[], &name, &[], UnixTime::now());
            let got = match &result {
                Ok(_) => "accepted".to_owned(),
                Err(e) => format!("{e:?}"),
            };
            assert!(got.contains(expected), "{expected}: {got}");
            assert_eq!(refused.load(Ordering::Relaxed), result.is_err(), "{got}");
        }
    }

    /// A connection that fails says one of three texts and nothing of the library.
    #[tokio::test]
    async fn a_failed_connection_has_a_fixed_text() {
        let ca = Arc::new(Ca::new());
        let pinned = ca.der.clone();
        let try_port = async |port: u16, limit| {
            let url = identity::parse_url(&format!("https://127.0.0.1:{port}")).unwrap();
            connect(&url, &pinned, None, limit, |e| e).await.map(drop)
        };
        let (leaf, key) = ca.leaf(2, Some(ExtendedKeyUsagePurpose::ServerAuth));
        let (wrong_host, _) = serve(&ca, (format!("{leaf}{}", ca.pem), key), Answer::Good);
        assert_eq!(try_port(wrong_host, CONNECT_LIMIT).await, Err(NOT_ACCEPTED));
        // Accepts and closes: a port that is only free could be taken by another test.
        let closing = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = closing.local_addr().unwrap().port();
        std::thread::spawn(move || closing.incoming().for_each(drop));
        assert_eq!(try_port(port, CONNECT_LIMIT).await, Err(FAILED));
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = silent.local_addr().unwrap().port();
        let limit = Duration::from_millis(200);
        assert_eq!(try_port(port, limit).await, Err(TIMED_OUT));
    }

    #[tokio::test]
    async fn the_probe_limits_the_chain_and_the_time() {
        let ca = Arc::new(Ca::new());
        let (chain, key) = ca.chain();
        let five = format!("{chain}{}{}{}", ca.pem, ca.pem, ca.pem);
        refused_without_a_token(&ca, (five, key.clone()), "too large").await;
        let four = format!("{chain}{}{}", ca.pem, ca.pem);
        let (port, _) = serve(&ca, (four, key), Answer::Good);
        let url = identity::parse_url(&format!("https://127.0.0.1:{port}")).unwrap();
        let pin = sha256_hex(&ca.der);
        assert_eq!(probe(&url, &pin, PROBE_LIMIT).await.unwrap(), ca.der);

        // A listener that accepts TCP and then says nothing.
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = silent.local_addr().unwrap().port();
        let url = identity::parse_url(&format!("https://127.0.0.1:{port}")).unwrap();
        let error = probe(&url, &pin, Duration::from_millis(200)).await;
        assert!(matches!(error, Err(Failure::Failed(m)) if m.contains("timed out")));
    }

    #[tokio::test]
    async fn every_failure_after_the_send_writes_no_identity_and_says_the_token_may_be_used_up() {
        let ca = Arc::new(Ca::new());
        for (answer, expected) in [
            (Answer::NodeIdNotUuid, "not a UUID"),
            (Answer::OtherCa, "differs from the pinned one"),
            (Answer::OtherKey, "not for the key"),
            (
                Answer::Refused(Code::PermissionDenied, "token_refused"),
                "refused the token",
            ),
            (
                Answer::Refused(Code::InvalidArgument, "bad_request"),
                "refused the request",
            ),
            (
                Answer::Refused(Code::Unavailable, "zz9 server text"),
                "enrollment failed (Unavailable)",
            ),
            (Answer::Silent, "did not answer in time"),
            (Answer::Huge, "enrollment failed (OutOfRange)"),
            (Answer::Broken, "enrollment failed ("),
        ] {
            let (port, seen) = serve(&ca, ca.chain(), answer);
            let tmp = TempDir::new();
            let read = || Ok(token(port, &ca));
            let limits = (CONNECT_LIMIT, Duration::from_secs(1));
            let error = message(enroll_checked(tmp.path(), false, read, limits).await);
            assert!(error.contains(expected), "{error}");
            assert!(error.ends_with(TOKEN_SPENT), "{error}");
            assert!(!error.contains("zz9"), "{error}");
            assert_eq!(seen.lock().unwrap().len(), 1, "{error}");
            assert!(identity::current(tmp.path()).unwrap().is_none());
            assert!(!tmp.path().join("identity.new").exists());
        }
    }

    #[tokio::test]
    async fn a_rate_limited_call_does_not_say_that_the_token_is_used_up() {
        let ca = Arc::new(Ca::new());
        let limited = Answer::Refused(Code::ResourceExhausted, "rate_limited");
        let (port, seen) = serve(&ca, ca.chain(), limited);
        let tmp = TempDir::new();
        let error = message(run(tmp.path(), false, token(port, &ca)).await);
        assert_eq!(error, RATE_LIMITED);
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert!(identity::current(tmp.path()).unwrap().is_none());
    }

    #[tokio::test]
    async fn a_failed_store_says_the_token_may_be_used_up() {
        let ca = Arc::new(Ca::new());
        let (port, seen) = serve(&ca, ca.chain(), Answer::Good);
        let tmp = TempDir::new();
        // A file where `store` makes its directory, put there after the checks.
        let read = || {
            std::fs::write(tmp.path().join("identity.new"), "").unwrap();
            Ok(token(port, &ca))
        };
        let limits = (CONNECT_LIMIT, CALL_LIMIT);
        let error = message(enroll_checked(tmp.path(), false, read, limits).await);
        assert!(error.contains("cannot store the identity"), "{error}");
        assert!(error.ends_with(TOKEN_SPENT), "{error}");
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    /// Forwards the first connection to `backend` and never answers a later one, so the probe
    /// passes and the second connection stalls.
    fn answers_once(backend: u16) -> u16 {
        let front = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = front.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut held = Vec::new();
            for client in front.incoming().map(Result::unwrap) {
                if held.is_empty() {
                    let server = std::net::TcpStream::connect(("127.0.0.1", backend)).unwrap();
                    let (mut up, mut down) =
                        (server.try_clone().unwrap(), client.try_clone().unwrap());
                    let (mut from_client, mut from_server) = (client.try_clone().unwrap(), server);
                    std::thread::spawn(move || std::io::copy(&mut from_client, &mut up));
                    std::thread::spawn(move || std::io::copy(&mut from_server, &mut down));
                }
                held.push(client);
            }
        });
        port
    }

    #[tokio::test]
    async fn a_connection_that_times_out_is_not_a_spent_token() {
        let ca = Arc::new(Ca::new());
        let (backend, seen) = serve(&ca, ca.chain(), Answer::Good);
        let port = answers_once(backend);
        let tmp = TempDir::new();
        let read = || Ok(token(port, &ca));
        let limits = (Duration::from_secs(1), CALL_LIMIT);
        let error = message(enroll_checked(tmp.path(), false, read, limits).await);
        assert_eq!(error, "cannot connect to the control plane: timed out");
        assert!(seen.lock().unwrap().is_empty(), "the token was sent");
    }

    #[tokio::test]
    async fn a_state_file_that_cannot_be_removed_is_only_a_warning() {
        let ca = Arc::new(Ca::new());
        let (port, _) = serve(&ca, ca.chain(), Answer::Good);
        let tmp = TempDir::new();
        std::fs::create_dir(tmp.path().join("state.json")).unwrap();
        let out = run(tmp.path(), false, token(port, &ca)).await.unwrap();
        assert!(out.starts_with(&format!("node_id: {NODE_ID}\n")), "{out}");
        assert!(identity::current(tmp.path()).unwrap().is_some());
    }

    /// A listener that accepts nothing: a connection attempt stays in its queue.
    fn watched_port() -> (TcpListener, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        (listener, port)
    }

    fn assert_no_connection(listener: &TcpListener) {
        let error = listener.accept().map(|_| ()).expect_err("it connected");
        assert_eq!(error.kind(), ErrorKind::WouldBlock);
    }

    /// The token reader must not be called and nothing may be connected.
    async fn refused_before_anything(data: &Path) -> String {
        let (listener, port) = watched_port();
        let ca = Ca::new();
        let mut asked = false;
        // A short limit: without the guard the probe would wait on this listener.
        let result = enroll(data, false, || {
            asked = true;
            Ok(token(port, &ca))
        });
        let result = tokio::time::timeout(Duration::from_secs(2), result)
            .await
            .expect("it went on to connect");
        assert!(!asked, "the token was read");
        assert_no_connection(&listener);
        message(result)
    }

    #[tokio::test]
    async fn an_existing_identity_is_refused_before_any_connection() {
        let tmp = TempDir::new();
        identity::store(tmp.path(), ["key", "cert", "ca", "toml"]).unwrap();
        let error = refused_before_anything(tmp.path()).await;
        assert!(error.contains("already enrolled"), "{error}");
        let node_toml = std::fs::read_to_string(tmp.path().join("identity/node.toml"));
        assert_eq!(node_toml.unwrap(), "toml");
    }

    #[tokio::test]
    async fn an_unsafe_data_directory_is_refused_before_any_connection() {
        let tmp = TempDir::new();
        let real = tmp.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let chmod = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        chmod(&real, 0o700);
        symlink(&real, tmp.path().join("link")).unwrap();
        let error = refused_before_anything(&tmp.path().join("link")).await;
        assert!(error.contains("link: is not a real directory"), "{error}");

        for open in [0o750, 0o705] {
            chmod(&real, open);
            let error = refused_before_anything(&real).await;
            assert!(error.contains("open to group or others"), "{error}");
        }
        chmod(&real, 0o700);

        for name in ["identity", "identity.new", "identity.old"] {
            let elsewhere = tmp.path().join("elsewhere");
            std::fs::create_dir_all(&elsewhere).unwrap();
            chmod(&elsewhere, 0o700);
            symlink(&elsewhere, real.join(name)).unwrap();
            let error = refused_before_anything(&real).await;
            assert!(error.contains(&format!("{name}: is not a real")), "{error}");
            std::fs::remove_file(real.join(name)).unwrap();

            std::fs::create_dir(real.join(name)).unwrap();
            chmod(&real.join(name), 0o740);
            let error = refused_before_anything(&real).await;
            assert!(error.contains("open to group or others"), "{error}");
            std::fs::remove_dir(real.join(name)).unwrap();
        }
    }

    #[tokio::test]
    async fn a_second_enroll_on_the_same_directory_waits_for_nothing_and_fails() {
        let tmp = TempDir::new();
        let _held = identity::lock_enroll(tmp.path()).unwrap();
        let error = refused_before_anything(tmp.path()).await;
        assert!(
            error.contains("an enroll or a renewal is running on this data directory, try again"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_bad_token_is_a_usage_error_before_any_connection() {
        let (listener, port) = watched_port();
        let good = format!(
            r#"{{"url":"https://127.0.0.1:{port}","ca_sha256":"{}","node_type":"shared"}}"#,
            "a".repeat(64)
        );
        assert!(parse_token(&token_with(&good, &secret())).is_some());
        for bad in [
            String::new(),
            "zz9".to_owned(),
            format!("{}.x", token_with(&good, &secret())),
            token_with(&good, "short"),
            token_with(&good, &secret()).replace("wbenroll1", "wbenroll2"),
            token_with(&good.replace("https", "http"), &secret()),
            token_with(&good.replace("127.0.0.1", "a\\\"b"), &secret()),
            token_with(&good.replace(&"a".repeat(64), &"A".repeat(64)), &secret()),
            token_with(&good.replace("shared", "root"), &secret()),
            token_with("[]", &secret()),
        ] {
            let tmp = TempDir::new();
            let result = run(tmp.path(), false, bad.clone()).await;
            assert!(matches!(result, Err(Failure::Usage(Some(_)))), "{bad:?}");
        }
        assert_no_connection(&listener);
    }

    #[test]
    fn a_chain_is_at_most_4_certificates_and_16_kib() {
        assert!(!too_large(&vec![vec![0]; 4]));
        assert!(too_large(&vec![vec![0]; 5]));
        assert!(!too_large(&[vec![0; 8 * 1024], vec![0; 8 * 1024]]));
        assert!(too_large(&[vec![0; 8 * 1024], vec![0; 8 * 1024 + 1]]));
    }

    #[test]
    fn the_hostname_is_bounded_and_cleaned() {
        assert_eq!(bounded_hostname(b" node-1.example \n"), "node-1.example");
        assert_eq!(bounded_hostname(b"a\x00b\x1b[c\x7f\td"), "ab[cd");
        for unusable in [&b""[..], b" \n", b"\x00\x01", b"\xff\xfe"] {
            assert_eq!(bounded_hostname(unusable), "unknown", "{unusable:?}");
        }
        assert_eq!(bounded_hostname(&[b'a'; 300]), "a".repeat(255));
        // A two-byte character that would cross the limit is left out, not cut.
        let name = format!("{}\u{e9}", "a".repeat(254));
        assert_eq!(bounded_hostname(name.as_bytes()), "a".repeat(254));
    }

    #[test]
    fn this_machine_has_a_hostname() {
        // Not `assert_ne!`: that would print the name.
        assert!(hostname() != "unknown");
    }

    #[test]
    fn the_token_file_error_does_not_name_the_path() {
        let error = read_token(Some(Path::new("/nonexistent/zz9-secret"))).unwrap_err();
        assert!(matches!(error, Failure::Failed(m) if !m.contains("zz9")));
    }
}
