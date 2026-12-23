//! The internal CA (docs/specs/WB-008-tasks.md 2.4, 2.5; ADR-0026): the envelope that seals its key,
//! the listener and node certificates it issues, and the reading of a CSR and of a client
//! certificate. Pure: no IO and no database. No error text holds a key, a CSR or a certificate.

use std::fmt::Write as _;
use std::net::IpAddr;

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, PKCS_ECDSA_P256_SHA256, PublicKeyData, SanType, SerialNumber,
    SignatureAlgorithm, SigningKey, SubjectPublicKeyInfo,
};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;
use x509_parser::certification_request::X509CertificationRequest;
use x509_parser::extensions::GeneralName;
use x509_parser::oid_registry::{OID_EC_P256, OID_KEY_TYPE_EC_PUBLIC_KEY};
use x509_parser::pem::parse_x509_pem;
use x509_parser::prelude::{FromDer, X509Certificate};
use zeroize::Zeroizing;

/// The reasons of 2.7 for a certificate that the layer does not take.
pub const CERTIFICATE_REQUIRED: &str = "certificate_required";
pub const CERTIFICATE_EXPIRED: &str = "certificate_expired";
/// The longest CSR that is parsed (ADR-0017 point 2).
pub const MAX_CSR_BYTES: usize = 4096;
/// The SAN URI prefix of a node certificate.
const NODE_URN: &str = "urn:wb:node:";
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;

/// A fixed text: it names the cause (and `WB_MASTER_KEY_FILE` when that is it), never a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PkiError(pub &'static str);

impl std::fmt::Display for PkiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for PkiError {}

pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub fn random<const N: usize>() -> Result<[u8; N], PkiError> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|_| PkiError("the OS random source failed"))?;
    Ok(bytes)
}

// ---- envelope ----

/// `key_id` of a master key: the first 16 hex characters of
/// SHA-256(`wb-master-key-id-v1` || master key).
pub fn key_id(master: &[u8; 32]) -> String {
    let mut h = Sha256::new();
    h.update(b"wb-master-key-id-v1");
    h.update(master);
    hex(&h.finalize()[..8])
}

fn aad(ca_id: Uuid, part: &str) -> String {
    format!("wb/pki_ca/v1/{ca_id}/{part}")
}

fn aead(key: &[u8]) -> Result<LessSafeKey, PkiError> {
    UnboundKey::new(&AES_256_GCM, key)
        .map(LessSafeKey::new)
        .map_err(|_| PkiError("bad key length"))
}

/// `nonce(12) || ciphertext || tag(16)`.
fn seal(key: &[u8], aad: &str, plain: &[u8]) -> Result<Vec<u8>, PkiError> {
    let nonce = random::<NONCE_LEN>()?;
    // Sized once: a reallocation would leave a copy of the plaintext behind.
    let mut out = Vec::with_capacity(NONCE_LEN + plain.len() + TAG_LEN);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(plain);
    let tag = aead(key)?
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad.as_bytes()),
            &mut out[NONCE_LEN..],
        )
        .map_err(|_| PkiError("sealing failed"))?;
    out.extend_from_slice(tag.as_ref());
    Ok(out)
}

fn open(key: &[u8], aad: &str, blob: &[u8]) -> Result<Zeroizing<Vec<u8>>, PkiError> {
    const FAIL: PkiError = PkiError("cannot open the stored CA key: check WB_MASTER_KEY_FILE");
    if blob.len() < NONCE_LEN + TAG_LEN {
        return Err(FAIL);
    }
    let (nonce, sealed) = blob.split_at(NONCE_LEN);
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| FAIL)?;
    let mut buf = Zeroizing::new(sealed.to_vec());
    let n = aead(key)?
        .open_in_place(nonce, Aad::from(aad.as_bytes()), &mut buf)
        .map_err(|_| FAIL)?
        .len();
    buf.truncate(n);
    Ok(buf)
}

// ---- CA ----

/// A new CA, sealed: what goes into `pki_ca`. No clear key leaves `candidate`.
pub struct Candidate {
    pub id: Uuid,
    pub cert_pem: String,
    pub fingerprint_sha256: String,
    pub key_ciphertext: Vec<u8>,
    pub wrapped_dek: Vec<u8>,
    pub key_id: String,
    pub not_after: OffsetDateTime,
}

fn now_seconds() -> Result<OffsetDateTime, PkiError> {
    // Certificates hold whole seconds; so does what is stored and returned.
    OffsetDateTime::from_unix_timestamp(OffsetDateTime::now_utc().unix_timestamp())
        .map_err(|_| PkiError("the system clock is out of range"))
}

/// A key pair whose PKCS#8 copy inside `rcgen` is wiped when it goes (an unused candidate at once,
/// the CA key with the server).
// ponytail: `ring` also holds the key in its own object and offers no wipe.
struct Key(Zeroizing<KeyPair>);

impl PublicKeyData for Key {
    fn der_bytes(&self) -> &[u8] {
        self.0.der_bytes()
    }

    fn algorithm(&self) -> &'static SignatureAlgorithm {
        self.0.algorithm()
    }
}

impl SigningKey for Key {
    fn sign(&self, msg: &[u8]) -> Result<Vec<u8>, rcgen::Error> {
        self.0.sign(msg)
    }
}

fn generate_key() -> Result<Key, PkiError> {
    KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
        .map(|k| Key(Zeroizing::new(k)))
        .map_err(|_| PkiError("cannot generate a key"))
}

/// Parameters with an empty subject (the `rcgen` default has a common name of its own).
fn params(not_before: OffsetDateTime, not_after: OffsetDateTime) -> CertificateParams {
    let mut p = CertificateParams::default();
    p.distinguished_name = DistinguishedName::new();
    p.not_before = not_before;
    p.not_after = not_after;
    p
}

/// ECDSA P-256, `CA:true`, path length 0, `keyCertSign`, from 5 minutes ago, for 10 years.
pub fn candidate(master: &[u8; 32]) -> Result<Candidate, PkiError> {
    let id = Uuid::now_v7();
    let now = now_seconds()?;
    let not_after = now + Duration::days(3650);
    let mut p = params(now - Duration::minutes(5), not_after);
    p.distinguished_name
        .push(DnType::CommonName, "Workbench node CA");
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let key = generate_key()?;
    let cert = p
        .self_signed(&key)
        .map_err(|_| PkiError("cannot sign the CA certificate"))?;
    let der = Zeroizing::new(key.0.serialize_der());
    let dek = Zeroizing::new(random::<32>()?);
    Ok(Candidate {
        id,
        cert_pem: cert.pem(),
        fingerprint_sha256: sha256_hex(cert.der()),
        key_ciphertext: seal(dek.as_slice(), &aad(id, "key"), &der)?,
        wrapped_dek: seal(master, &aad(id, "dek"), dek.as_slice())?,
        key_id: key_id(master),
        not_after,
    })
}

/// The stored CA row, as `open_ca` reads it.
pub struct Stored<'a> {
    pub id: Uuid,
    pub cert_pem: &'a str,
    pub fingerprint_sha256: &'a str,
    pub key_ciphertext: &'a [u8],
    pub wrapped_dek: &'a [u8],
    pub key_id: &'a str,
}

/// The CA with its key open. It never prints.
pub struct Ca {
    issuer: Issuer<'static, Key>,
    pem: String,
    fingerprint: String,
    not_after: OffsetDateTime,
}

/// Opens and checks a stored CA: the master key, then that the certificate is a CA certificate of
/// the unsealed key and that the stored fingerprint is of that certificate (ADR-0026 point 4).
pub fn open_ca(master: &[u8; 32], row: &Stored<'_>) -> Result<Ca, PkiError> {
    if row.key_id != key_id(master) {
        return Err(PkiError(
            "WB_MASTER_KEY_FILE is not the master key that sealed the stored CA",
        ));
    }
    let dek = open(master, &aad(row.id, "dek"), row.wrapped_dek)?;
    let der = open(&dek, &aad(row.id, "key"), row.key_ciphertext)?;
    let key = KeyPair::try_from(der.as_slice())
        .map(|k| Key(Zeroizing::new(k)))
        .map_err(|_| PkiError("the stored CA key is not a usable key"))?;

    const BAD_CERT: PkiError = PkiError("the stored CA certificate is not readable");
    let (_, pem) = parse_x509_pem(row.cert_pem.as_bytes()).map_err(|_| BAD_CERT)?;
    let (_, cert) = X509Certificate::from_der(&pem.contents).map_err(|_| BAD_CERT)?;
    if sha256_hex(&pem.contents) != row.fingerprint_sha256 {
        return Err(PkiError(
            "the stored CA fingerprint does not match the stored CA certificate",
        ));
    }
    if cert.public_key().raw != key.subject_public_key_info() {
        return Err(PkiError(
            "the stored CA certificate does not match the CA key",
        ));
    }
    if !cert.is_ca() {
        return Err(PkiError(
            "the stored CA certificate is not a CA certificate",
        ));
    }
    let not_after = cert.validity().not_after.to_datetime();
    if not_after <= OffsetDateTime::now_utc() {
        return Err(PkiError("the stored CA certificate has expired"));
    }
    let issuer = Issuer::from_ca_cert_pem(row.cert_pem, key).map_err(|_| BAD_CERT)?;
    Ok(Ca {
        issuer,
        pem: row.cert_pem.to_owned(),
        fingerprint: row.fingerprint_sha256.to_owned(),
        not_after,
    })
}

/// A certificate issued to a node.
pub struct NodeCert {
    pub pem: String,
    /// 32 lower-case hex characters.
    pub serial: String,
    pub not_after: OffsetDateTime,
}

impl Ca {
    pub fn pem(&self) -> &str {
        &self.pem
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// A new key and certificate for the listener, only in memory: `serverAuth` only, the gateway
    /// host as the one SAN, to the end of the CA. Returns the chain (leaf, then CA) and the key.
    pub fn listener_identity(
        &self,
        host: &str,
        host_is_ip: bool,
    ) -> Result<(String, Zeroizing<String>), PkiError> {
        const BAD_HOST: PkiError =
            PkiError("WB_NODE_GATEWAY_URL: the host cannot be in a certificate");
        let san = if host_is_ip {
            SanType::IpAddress(host.parse::<IpAddr>().map_err(|_| BAD_HOST)?)
        } else {
            SanType::DnsName(host.try_into().map_err(|_| BAD_HOST)?)
        };
        let mut p = params(now_seconds()? - Duration::minutes(5), self.not_after);
        p.subject_alt_names = vec![san];
        p.is_ca = IsCa::ExplicitNoCa;
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let key = generate_key()?;
        let cert = p
            .signed_by(&key, &self.issuer)
            .map_err(|_| PkiError("cannot sign the listener certificate"))?;
        Ok((
            format!("{}{}", cert.pem(), self.pem),
            Zeroizing::new(key.0.serialize_pem()),
        ))
    }

    /// A node certificate over `key` only: nothing else of the request reaches it. SAN
    /// `urn:wb:node:<id>`, `clientAuth` only, `CA:false`, empty subject, `ttl` from now.
    pub fn issue_node(
        &self,
        node_id: Uuid,
        key: &NodeKey,
        ttl: Duration,
    ) -> Result<NodeCert, PkiError> {
        let not_before = now_seconds()?;
        self.sign_node(node_id, key, not_before, not_before + ttl)
    }

    /// The tests sign certificates of another age with this.
    pub(super) fn sign_node(
        &self,
        node_id: Uuid,
        key: &NodeKey,
        not_before: OffsetDateTime,
        not_after: OffsetDateTime,
    ) -> Result<NodeCert, PkiError> {
        const FAIL: PkiError = PkiError("cannot sign the node certificate");
        let mut serial = random::<16>()?;
        serial[0] = serial[0] % 0x7f + 1;
        let mut p = params(not_before, not_after);
        p.serial_number = Some(SerialNumber::from_slice(&serial));
        p.subject_alt_names = vec![SanType::URI(
            format!("{NODE_URN}{node_id}")
                .try_into()
                .map_err(|_| FAIL)?,
        )];
        p.is_ca = IsCa::ExplicitNoCa;
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        let public = SubjectPublicKeyInfo::from_der(&key.spki_der).map_err(|_| FAIL)?;
        let cert = p.signed_by(&public, &self.issuer).map_err(|_| FAIL)?;
        Ok(NodeCert {
            pem: cert.pem(),
            serial: hex(&serial),
            not_after,
        })
    }
}

// ---- CSR and client certificate ----

/// The one thing taken from a CSR: its public key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeKey {
    /// DER `SubjectPublicKeyInfo`.
    spki_der: Vec<u8>,
    /// Lower-case hex SHA-256 of `spki_der` (2.4).
    pub pubkey_sha256: String,
}

/// The public key of a CSR: at most `MAX_CSR_BYTES`, signed by that key, EC P-256, uncompressed.
/// Names, extensions and attributes of the request are not read.
pub fn node_key(csr_der: &[u8]) -> Option<NodeKey> {
    if csr_der.len() > MAX_CSR_BYTES {
        return None;
    }
    let (rest, csr) = X509CertificationRequest::from_der(csr_der).ok()?;
    if !rest.is_empty() {
        return None;
    }
    let spki = &csr.certification_request_info.subject_pki;
    let curve = spki.algorithm.parameters.as_ref()?.clone().oid().ok()?;
    let point: &[u8] = &spki.subject_public_key.data;
    if spki.algorithm.algorithm != OID_KEY_TYPE_EC_PUBLIC_KEY
        || curve != OID_EC_P256
        || point.len() != 65
        || point.first() != Some(&4)
    {
        return None;
    }
    csr.verify_signature().ok()?;
    Some(NodeKey {
        spki_der: spki.raw.to_vec(),
        pubkey_sha256: sha256_hex(spki.raw),
    })
}

/// Who a client certificate is. TLS has already checked the chain, the dates and the usage purpose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeIdentity {
    pub node_id: Uuid,
    /// 32 lower-case hex characters.
    pub serial: String,
    /// End of this certificate; the accept check reads it on a connection that stays open.
    pub not_after: OffsetDateTime,
    /// Its start, the time of issue: `RenewCertificate` needs the life of the certificate.
    pub not_before: OffsetDateTime,
}

/// Exactly one node SAN URI and `clientAuth` named in the extended key usage. TLS lets a
/// certificate without that extension through (08 section 10), so its presence is checked here.
pub fn node_identity(cert_der: &[u8]) -> Result<NodeIdentity, &'static str> {
    let identity = read_identity(cert_der).ok_or(CERTIFICATE_REQUIRED)?;
    // TLS checks the dates only at a full handshake: a resumed session and an open connection keep
    // a certificate past its end.
    let now = OffsetDateTime::now_utc();
    if now > identity.not_after {
        Err(CERTIFICATE_EXPIRED)
    } else if now < identity.not_before {
        Err(CERTIFICATE_REQUIRED)
    } else {
        Ok(identity)
    }
}

/// The identity a certificate names.
fn read_identity(cert_der: &[u8]) -> Option<NodeIdentity> {
    let (_, cert) = X509Certificate::from_der(cert_der).ok()?;
    if !cert.extended_key_usage().ok()??.value.client_auth {
        return None;
    }
    let san = cert.subject_alternative_name().ok()??;
    let mut ids = san.value.general_names.iter().filter_map(|g| match g {
        GeneralName::URI(u) => u.strip_prefix(NODE_URN),
        _ => None,
    });
    let (Some(id), None) = (ids.next(), ids.next()) else {
        return None;
    };
    let validity = cert.validity();
    let identity = NodeIdentity {
        node_id: Uuid::parse_str(id).ok()?,
        serial: hex(cert.raw_serial()),
        not_after: validity.not_after.to_datetime(),
        not_before: validity.not_before.to_datetime(),
    };
    Some(identity)
}

#[cfg(test)]
pub(crate) mod tests {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use x509_parser::extensions::ParsedExtension;

    use super::*;

    pub const MASTER: [u8; 32] = [7; 32];

    pub fn stored(c: &Candidate) -> Stored<'_> {
        Stored {
            id: c.id,
            cert_pem: &c.cert_pem,
            fingerprint_sha256: &c.fingerprint_sha256,
            key_ciphertext: &c.key_ciphertext,
            wrapped_dek: &c.wrapped_dek,
            key_id: &c.key_id,
        }
    }

    /// A key and its CSR, as a daemon makes them.
    pub fn csr() -> (KeyPair, Vec<u8>) {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let der = CertificateParams::default()
            .serialize_request(&key)
            .unwrap()
            .der()
            .to_vec();
        (key, der)
    }

    fn ca() -> Ca {
        let c = candidate(&MASTER).unwrap();
        open_ca(&MASTER, &stored(&c)).unwrap()
    }

    fn der_of(pem: &str) -> Vec<u8> {
        parse_x509_pem(pem.as_bytes()).unwrap().1.contents
    }

    /// The curve of the key a certificate certifies. 2.4 wants P-256 for the CA and the listener; the
    /// daemon does not notice another one, and the default of `rcgen` is P-384.
    fn is_p256(cert: &X509Certificate<'_>) -> bool {
        let algorithm = &cert.public_key().algorithm;
        algorithm.algorithm == OID_KEY_TYPE_EC_PUBLIC_KEY
            && algorithm
                .parameters
                .clone()
                .and_then(|p| p.oid().ok())
                .is_some_and(|curve| curve == OID_EC_P256)
    }

    /// A sound RSA-2048 request (`openssl req -newkey rsa:2048 -keyout /dev/null`): it holds only
    /// the public key, and the private key was never written.
    const RSA_CSR: &str = concat!(
        "MIICWzCCAUMCAQAwFjEUMBIGA1UEAwwLcnNhLWZpeHR1cmUwggEiMA0GCSqGSIb3DQEBAQUAA4IBDwAw",
        "ggEKAoIBAQC+fqGEOy1if737jWs54LSrf7qkuI4pclLGC+CPBWkJwYtWABQILZN2uuiN9eTaX6Q6XH8y",
        "DyCaWQHCi6Y25fNMBFQ4bQm+uCCaBXXMVgTJrngDqUydFfe9+OCMZVDqDnytv61kVEeCtZ32YvhDeiE/",
        "wZT4UQrzHch3US9++Mn/StqGgJbxwASsN1Z4vRSFN2qNjvj9IOiluw4KID+nWW+MDfYaa0pS/XiN9kOv",
        "gpLRl6NraUB4eWqXxEQEh7nQWfu8HPSWH/RPUvaggCxvNjcyn4erGGq0Ha8GDwfT/hWd21B/WIkA43Nd",
        "nXJRGh1Ooz3dQ+eUcNjna6UHtU5gchLdAgMBAAGgADANBgkqhkiG9w0BAQsFAAOCAQEAPgGqtBQFck5W",
        "Plr/4URvmYEsb+MLt5wX4hxZPDJbNVFxtZGUa3PjUHUAhtN/Wvgp4AlVv519qjEJITxaJ8pIV4WwMN72",
        "oIOIPdYLXaeUulgog11D1iKYwGH7erdJ/sz+7oTz7WBvOdF7kR0g8PYMsQz1zCSbGjN016kyNbJCj+WI",
        "5+DllWFdKr6mgXr/i39jEzLHMoK0SJVSHngpY5KEqnixLolN9SFKMZXRBfVrYkyHKdavx79lr6/3p8hF",
        "eF9h4ypJr4xVtxdIh036w3ErtoCurKRQc7Sfxa/WAAeR5F1idK9OjOAh4hh10l7FubpN9twPEq9akr8C",
        "PGMU5uAz+g==",
    );

    #[test]
    fn the_pkcs8_copy_of_a_key_is_wiped() {
        let mut key = generate_key().unwrap();
        assert!(!key.0.serialize_der().is_empty());
        zeroize::Zeroize::zeroize(&mut *key.0);
        assert!(key.0.serialize_der().is_empty());
    }

    #[test]
    fn what_is_sealed_opens_with_the_same_key_and_data_only() {
        let sealed = seal(&MASTER, "a", b"secret").unwrap();
        assert_eq!(sealed.len(), NONCE_LEN + 6 + TAG_LEN);
        assert!(!sealed.windows(6).any(|w| w == b"secret"));
        assert_eq!(open(&MASTER, "a", &sealed).unwrap().as_slice(), b"secret");
        assert!(open(&[8; 32], "a", &sealed).is_err(), "another key");
        assert!(open(&MASTER, "b", &sealed).is_err(), "another row or part");
        let mut bent = sealed.clone();
        *bent.last_mut().unwrap() ^= 1;
        assert!(open(&MASTER, "a", &bent).is_err(), "a changed byte");
        assert!(open(&MASTER, "a", &sealed[..20]).is_err(), "too short");
        assert_ne!(seal(&MASTER, "a", b"secret").unwrap(), sealed, "new nonce");
    }

    #[test]
    fn the_key_id_is_16_hex_characters_of_the_labelled_hash() {
        let want = sha256_hex(&[b"wb-master-key-id-v1".as_slice(), &MASTER].concat());
        assert_eq!(key_id(&MASTER), want[..16]);
    }

    #[test]
    fn the_ca_certificate_has_the_fields_of_2_4() {
        let c = candidate(&MASTER).unwrap();
        let der = der_of(&c.cert_pem);
        let (_, cert) = X509Certificate::from_der(&der).unwrap();
        let bc = cert.basic_constraints().unwrap().unwrap().value;
        assert_eq!((bc.ca, bc.path_len_constraint), (true, Some(0)));
        let usage = cert.key_usage().unwrap().unwrap().value;
        assert!(usage.key_cert_sign() && !usage.digital_signature());
        assert!(is_p256(&cert), "CA key");
        assert_eq!(c.fingerprint_sha256, sha256_hex(&der));
        let validity = cert.validity();
        let life = validity.not_after.timestamp() - validity.not_before.timestamp();
        assert_eq!(life, 3650 * 86_400 + 300);
    }

    #[test]
    fn a_wrong_master_key_or_a_row_that_does_not_match_is_refused() {
        let c = candidate(&MASTER).unwrap();
        let other = candidate(&MASTER).unwrap();
        let why = |master: &[u8; 32], row: Stored<'_>| open_ca(master, &row).err().unwrap().0;
        assert!(why(&[8; 32], stored(&c)).contains("WB_MASTER_KEY_FILE"));
        // Same `key_id`, wrong bytes: the open itself fails.
        let forged = key_id(&[8; 32]);
        let row = Stored {
            key_id: &forged,
            ..stored(&c)
        };
        assert!(why(&[8; 32], row).contains("WB_MASTER_KEY_FILE"));
        let row = Stored {
            fingerprint_sha256: &other.fingerprint_sha256,
            ..stored(&c)
        };
        assert!(why(&MASTER, row).contains("fingerprint"));
        // Another CA's certificate with its own fingerprint over this key.
        let row = Stored {
            cert_pem: &other.cert_pem,
            fingerprint_sha256: &other.fingerprint_sha256,
            ..stored(&c)
        };
        assert!(why(&MASTER, row).contains("does not match the CA key"));
        let row = Stored {
            id: other.id,
            ..stored(&c)
        };
        assert!(
            why(&MASTER, row).contains("cannot open"),
            "moved to another row"
        );
    }

    #[test]
    fn a_node_certificate_holds_the_node_name_client_auth_and_nothing_of_the_request() {
        // The request asks for another name, server usage and CA rights (8A-19).
        let key = generate_key().unwrap();
        let mut asked = CertificateParams::new(vec!["evil.example".to_owned()]).unwrap();
        asked.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        asked.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        asked
            .distinguished_name
            .push(DnType::CommonName, "evil.example");
        let request = asked.serialize_request(&key).unwrap();
        let parsed = node_key(request.der()).expect("a P-256 request");

        let ca = ca();
        let node = Uuid::now_v7();
        let issued = ca.issue_node(node, &parsed, Duration::days(7)).unwrap();
        let der = der_of(&issued.pem);
        let (_, cert) = X509Certificate::from_der(&der).unwrap();

        assert_eq!(cert.public_key().raw, key.subject_public_key_info());
        assert_eq!(cert.subject().iter().count(), 0, "empty subject");
        let names = &cert
            .subject_alternative_name()
            .unwrap()
            .unwrap()
            .value
            .general_names;
        let urn = format!("urn:wb:node:{node}");
        assert!(matches!(names.as_slice(), [GeneralName::URI(u)] if *u == urn));
        let eku = cert.extended_key_usage().unwrap().unwrap().value;
        assert!(eku.client_auth && !eku.server_auth && !eku.any && eku.other.is_empty());
        assert!(!cert.basic_constraints().unwrap().unwrap().value.ca);
        assert!(!cert.key_usage().unwrap().unwrap().value.key_cert_sign());
        assert!(
            cert.extensions()
                .iter()
                .all(|e| !matches!(e.parsed_extension(), ParsedExtension::NSCertType(_)))
        );
        let validity = cert.validity();
        assert_eq!(
            validity.not_after.timestamp() - validity.not_before.timestamp(),
            7 * 86_400
        );
        assert_eq!(validity.not_after.to_datetime(), issued.not_after);

        assert_eq!(issued.serial.len(), 32);
        assert_eq!(issued.serial, hex(cert.raw_serial()));
        assert!(cert.raw_serial()[0] >= 1 && cert.raw_serial()[0] <= 0x7f);
        assert_eq!(
            node_identity(&der),
            Ok(NodeIdentity {
                node_id: node,
                serial: issued.serial.clone(),
                not_after: issued.not_after,
                not_before: validity.not_before.to_datetime(),
            })
        );
        let ca_der = der_of(ca.pem());
        let (_, issuer) = X509Certificate::from_der(&ca_der).unwrap();
        cert.verify_signature(Some(issuer.public_key()))
            .expect("signed by the CA");
    }

    #[test]
    fn the_listener_certificate_is_server_auth_only_with_the_host_as_its_name() {
        let ca = ca();
        for (host, is_ip) in [("gateway.example", false), ("127.0.0.1", true)] {
            let (chain, _key) = ca.listener_identity(host, is_ip).unwrap();
            assert!(chain.ends_with(ca.pem()), "leaf then CA");
            assert_eq!(chain.matches("BEGIN CERTIFICATE").count(), 2);
            let der = der_of(&chain);
            let (_, cert) = X509Certificate::from_der(&der).unwrap();
            let eku = cert.extended_key_usage().unwrap().unwrap().value;
            assert!(eku.server_auth && !eku.client_auth && eku.other.is_empty());
            assert!(is_p256(&cert), "listener key");
            assert!(!cert.basic_constraints().unwrap().unwrap().value.ca);
            let names = &cert
                .subject_alternative_name()
                .unwrap()
                .unwrap()
                .value
                .general_names;
            match names.as_slice() {
                [GeneralName::DNSName(n)] if !is_ip => assert_eq!(*n, host),
                [GeneralName::IPAddress(a)] if is_ip => assert_eq!(*a, [127, 0, 0, 1]),
                other => panic!("{other:?}"),
            }
            assert_eq!(cert.validity().not_after.to_datetime(), ca.not_after);
            assert!(node_identity(&der).is_err(), "not a node certificate");
        }
    }

    #[test]
    fn only_a_signed_p256_request_of_at_most_4_kib_is_read() {
        let (key, der) = csr();
        let parsed = node_key(&der).expect("P-256");
        // 2.4: the hash is over the DER SubjectPublicKeyInfo, which `rcgen` also gives.
        assert_eq!(
            parsed.pubkey_sha256,
            sha256_hex(&key.subject_public_key_info())
        );

        let p384 = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384).unwrap();
        let other = CertificateParams::default()
            .serialize_request(&p384)
            .unwrap();
        assert!(node_key(other.der()).is_none(), "P-384");
        let ed = KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
        let other = CertificateParams::default().serialize_request(&ed).unwrap();
        assert!(node_key(other.der()).is_none(), "Ed25519");
        let rsa = STANDARD.decode(RSA_CSR).unwrap();
        let (_, sound) = X509CertificationRequest::from_der(&rsa).unwrap();
        sound.verify_signature().expect("refused for its key only");
        assert!(node_key(&rsa).is_none(), "RSA");
        let mut bent = der.clone();
        *bent.last_mut().unwrap() ^= 1;
        assert!(node_key(&bent).is_none(), "bad signature");
        let mut long = der.clone();
        long.push(0);
        assert!(node_key(&long).is_none(), "trailing bytes");
        assert!(
            node_key(&vec![0x30; MAX_CSR_BYTES + 1]).is_none(),
            "over 4 KiB"
        );
        assert!(node_key(b"").is_none());
    }

    #[test]
    fn a_certificate_outside_its_dates_is_no_identity() {
        let key = generate_key().unwrap();
        let now = OffsetDateTime::now_utc();
        let make = |from: i64, to: i64| {
            let mut p = params(now + Duration::hours(from), now + Duration::hours(to));
            let name = format!("urn:wb:node:{}", Uuid::now_v7());
            p.subject_alt_names = vec![SanType::URI(name.try_into().unwrap())];
            p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
            node_identity(p.self_signed(&key).unwrap().der())
        };
        assert!(make(-1, 1).is_ok());
        assert_eq!(make(-2, -1), Err("certificate_expired"));
        assert_eq!(make(1, 2), Err("certificate_required"), "not yet valid");
    }

    #[test]
    fn a_certificate_without_a_node_name_or_without_client_auth_is_no_identity() {
        let key = generate_key().unwrap();
        let node = format!("urn:wb:node:{}", Uuid::now_v7());
        let make = |sans: &[&str], eku: &[ExtendedKeyUsagePurpose]| {
            let mut p = CertificateParams::default();
            p.subject_alt_names = sans
                .iter()
                .map(|s| SanType::URI((*s).try_into().unwrap()))
                .collect();
            p.extended_key_usages = eku.to_vec();
            node_identity(p.self_signed(&key).unwrap().der())
        };
        let client = [ExtendedKeyUsagePurpose::ClientAuth];
        let none = Err("certificate_required");
        assert!(make(&[&node], &client).is_ok());
        assert_eq!(make(&[], &client), none, "no name");
        assert_eq!(make(&[&node], &[]), none, "no usage extension");
        assert_eq!(make(&[&node], &[ExtendedKeyUsagePurpose::ServerAuth]), none);
        assert_eq!(make(&[&node, &node], &client), none, "two names");
        assert_eq!(make(&["urn:wb:node:x"], &client), none, "not a UUID");
    }
}
