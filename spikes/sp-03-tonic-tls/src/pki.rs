//! Test PKI with rcgen 0.14. P-256 everywhere, as in docs/p0/08 section 10.
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, SanType,
};
use std::net::IpAddr;
use time::{Duration, OffsetDateTime};

#[derive(Clone)]
pub struct Pem {
    pub cert: String,
    pub key: String,
}

pub struct Ca {
    pub cert_pem: String,
    issuer: Issuer<'static, KeyPair>,
}

fn dn(cn: &str) -> DistinguishedName {
    let mut d = DistinguishedName::new();
    d.push(DnType::CommonName, cn);
    d
}

impl Ca {
    pub fn new(cn: &str) -> Self {
        let key = KeyPair::generate().unwrap(); // default alg: ECDSA P-256
        let mut p = CertificateParams::new(vec![]).unwrap();
        p.distinguished_name = dn(cn);
        p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let cert = p.self_signed(&key).unwrap();
        Ca { cert_pem: cert.pem(), issuer: Issuer::new(p, key) }
    }

    /// Generic leaf. `ekus` empty means the EKU extension is omitted.
    pub fn leaf(
        &self,
        cn: &str,
        sans: Vec<SanType>,
        ekus: Vec<ExtendedKeyUsagePurpose>,
        not_after_offset: Duration,
    ) -> Pem {
        let key = KeyPair::generate().unwrap();
        let mut p = CertificateParams::new(vec![]).unwrap();
        p.distinguished_name = dn(cn);
        p.subject_alt_names = sans;
        p.extended_key_usages = ekus;
        p.is_ca = IsCa::ExplicitNoCa;
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        let now = OffsetDateTime::now_utc();
        p.not_before = now - Duration::days(2);
        p.not_after = now + not_after_offset;
        let cert = p.signed_by(&key, &self.issuer).unwrap();
        Pem { cert: cert.pem(), key: key.serialize_pem() }
    }

    /// ADR-0017 point 3: serverAuth only, SAN DNS or IP equal to the gateway host.
    pub fn server(&self, dns: &[&str], ips: &[IpAddr]) -> Pem {
        let mut sans: Vec<SanType> =
            dns.iter().map(|d| SanType::DnsName((*d).try_into().unwrap())).collect();
        sans.extend(ips.iter().map(|i| SanType::IpAddress(*i)));
        self.leaf("wb-gateway", sans, vec![ExtendedKeyUsagePurpose::ServerAuth], Duration::days(30))
    }

    /// ADR-0017 point 2: SAN URI urn:wb:node:<id>, EKU clientAuth only, CA:false.
    pub fn node(&self, node_id: &str) -> Pem {
        self.node_with(node_id, vec![ExtendedKeyUsagePurpose::ClientAuth], Duration::days(7))
    }

    pub fn node_with(
        &self,
        node_id: &str,
        ekus: Vec<ExtendedKeyUsagePurpose>,
        life: Duration,
    ) -> Pem {
        let uri = format!("urn:wb:node:{node_id}");
        self.leaf(node_id, vec![SanType::URI(uri.as_str().try_into().unwrap())], ekus, life)
    }
}
