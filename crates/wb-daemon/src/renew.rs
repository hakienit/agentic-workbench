//! Renewal of the node certificate on the channel of the open session
//! (docs/specs/WB-008-tasks.md 2.11, "Renewal in the daemon"). Nothing that the server says is
//! printed or stored: every line is a text of this file or of `failpoint.rs`.

use std::path::Path;
use std::time::Duration;

use rcgen::{KeyPair, PublicKeyData};
use tonic::Code;
use tonic::transport::Channel;
use uuid::Uuid;
use wb_proto::pb::RenewCertificateRequest;
use wb_proto::pb::node_gateway_client::NodeGatewayClient;
use x509_parser::time::ASN1Time;

use crate::enroll::{self, MAX_MESSAGE};
use crate::identity;
use crate::state::{FILE_LIMIT, Loaded, sha256_hex};

const CALL_LIMIT: Duration = Duration::from_secs(30);

pub const RENEWED: &str = "the certificate was renewed";
pub const NOT_NOW: &str =
    "the certificate was not renewed; next attempt after one heartbeat interval";
pub const REFUSED: &str = "the certificate was not renewed: the control plane refused the request";
pub const BAD_ANSWER: &str =
    "the certificate was not renewed: the answer of the control plane is not valid";
pub const LOCKED: &str =
    "the certificate was not renewed: enroll.lock is not free; next attempt at the next check";
pub const NOT_STORED: &str = "the certificate was not renewed: the new one cannot be stored";
pub const UNREADABLE: &str = "the certificate was not renewed: the stored identity cannot be read";
pub const NO_KEY: &str = "the certificate was not renewed: cannot make a key";

/// The new identity. It is on disk already.
pub struct Renewed {
    pub key_pem: String,
    pub cert_pem: String,
    pub not_before: ASN1Time,
    pub not_after: ASN1Time,
    pub pubkey_sha256: String,
}

/// What a check ended with.
pub enum Answer {
    Renewed(Box<Renewed>),
    /// Again after one heartbeat interval.
    Soon(&'static str),
    /// Again at the next check.
    Later(&'static str),
    /// `identity/` no longer holds the certificate in use.
    Changed,
    /// Refused as on the stream: the daemon ends.
    Disabled,
    Reenroll,
}

/// Past two thirds of the life. Times are in seconds since 1970.
fn due(not_before: i64, not_after: i64, now: i64) -> bool {
    let life = not_after.saturating_sub(not_before);
    now.saturating_sub(not_before).saturating_mul(3) > life.saturating_mul(2)
}

/// An hour, or a second when the whole life of the certificate is shorter than that.
fn period(not_before: i64, not_after: i64) -> Duration {
    Duration::from_secs(if not_after.saturating_sub(not_before) < 3600 {
        1
    } else {
        3600
    })
}

pub fn is_due(id: &Loaded) -> bool {
    due(
        id.not_before.timestamp(),
        id.not_after.timestamp(),
        ASN1Time::now().timestamp(),
    )
}

pub fn check_every(id: &Loaded) -> Duration {
    period(id.not_before.timestamp(), id.not_after.timestamp())
}

/// The refusals of the call (2.7). No refusal of a renewal ends the session by itself; a pair that
/// is not named here is a call that failed.
fn refusal(code: Code, reason: &str) -> Answer {
    match (code, reason) {
        (Code::PermissionDenied, "node_disabled") => Answer::Disabled,
        (Code::Unauthenticated, "certificate_expired" | "certificate_superseded") => {
            Answer::Reenroll
        }
        // Also "too early" (2.10), so never fatal.
        (Code::InvalidArgument, "bad_request") => Answer::Later(REFUSED),
        _ => Answer::Soon(NOT_NOW),
    }
}

/// The new identity, if the certificate passes `enroll::cert_for` for the node in use, is signed by
/// the stored CA, ends later than the one in use and is valid before that one ends. The local clock
/// plays no part.
fn accept(cert_text: &str, key: &KeyPair, ca: &[u8], used: (Uuid, i64)) -> Option<Renewed> {
    let (node_id, used_end) = used;
    let der = enroll::cert_for(cert_text, key, node_id)?;
    let (_, cert) = x509_parser::parse_x509_certificate(&der).ok()?;
    let (_, ca) = x509_parser::parse_x509_certificate(ca).ok()?;
    cert.verify_signature(Some(ca.public_key())).ok()?;
    let validity = cert.validity();
    let fits =
        validity.not_after.timestamp() > used_end && validity.not_before.timestamp() <= used_end;
    fits.then(|| Renewed {
        key_pem: key.serialize_pem(),
        cert_pem: enroll::pem(&der),
        not_before: validity.not_before,
        not_after: validity.not_after,
        pubkey_sha256: sha256_hex(&key.subject_public_key_info()),
    })
}

/// `enroll.lock` is held from before the key is made to the end of the swap, without waiting for
/// it. There is no `await` after the store: when this returns `Renewed`, the caller switches at once.
/// `discard` is the failpoint `daemon.renew_discard`.
pub async fn renew(
    data: &Path,
    used: &Loaded,
    ca: &[u8],
    channel: Channel,
    discard: Option<&'static str>,
) -> Answer {
    // Busy, or a lock that cannot be taken: skip.
    let Ok(_lock) = identity::lock_enroll(data) else {
        return Answer::Later(LOCKED);
    };
    // As `enroll` does: `store` removes `identity.new/`, which may be the only complete set.
    if identity::recover(data).is_err() {
        return Answer::Later(UNREADABLE);
    }
    let dir = match identity::current(data) {
        Ok(Some(dir)) => dir,
        Ok(None) => return Answer::Changed,
        Err(_) => return Answer::Later(UNREADABLE),
    };
    let read = |name| identity::read_small(&dir.join(name), FILE_LIMIT as u64);
    let (Ok(cert), Ok(ca_pem), Ok(node_toml)) =
        (read("cert.pem"), read("ca.pem"), read("node.toml"))
    else {
        return Answer::Later(UNREADABLE);
    };
    if cert != used.cert_pem {
        return Answer::Changed;
    }
    let Ok((key, csr_der)) = enroll::new_key() else {
        return Answer::Later(NO_KEY);
    };
    let mut client = NodeGatewayClient::new(channel).max_decoding_message_size(MAX_MESSAGE);
    let call = client.renew_certificate(RenewCertificateRequest { csr_der });
    let answer = match tokio::time::timeout(CALL_LIMIT, call).await {
        Err(_) => return Answer::Soon(NOT_NOW),
        Ok(Err(status)) => return refusal(status.code(), status.message()),
        Ok(Ok(answer)) => answer.into_inner(),
    };
    if let Some(line) = discard {
        return Answer::Soon(line);
    }
    let in_use = (used.node_id, used.not_after.timestamp());
    let Some(new) = accept(&answer.client_certificate_pem, &key, ca, in_use) else {
        return Answer::Later(BAD_ANSWER);
    };
    // The CA and the node id stay as they were read.
    match identity::store(data, [&new.key_pem, &new.cert_pem, &ca_pem, &node_toml]) {
        Ok(()) => Answer::Renewed(Box::new(new)),
        Err(_) => Answer::Later(NOT_STORED),
    }
}

#[cfg(test)]
mod tests {
    use rcgen::{CertificateParams, ExtendedKeyUsagePurpose, SanType};

    use super::*;
    use crate::enroll::testing::{Ca, node_params, p256};

    #[test]
    fn a_renewal_is_due_past_two_thirds_of_the_life() {
        assert!(!due(100, 400, 100));
        assert!(!due(100, 400, 300));
        assert!(due(100, 400, 301));
        assert!(due(100, 400, 9_000));
        // A certificate from the future is not due, and no value overflows.
        assert!(!due(100, 400, 0));
        assert!(!due(i64::MIN, i64::MAX, 0));
        assert_eq!(period(0, 3_599), Duration::from_secs(1));
        assert_eq!(period(0, 3_600), Duration::from_secs(3600));
    }

    #[test]
    fn no_refusal_of_a_renewal_is_fatal_except_three() {
        let kind = |code, reason| match refusal(code, reason) {
            Answer::Disabled => "disabled",
            Answer::Reenroll => "reenroll",
            Answer::Later(REFUSED) => "next check",
            Answer::Soon(NOT_NOW) => "soon",
            _ => "other",
        };
        for (code, reason, expected) in [
            (Code::PermissionDenied, "node_disabled", "disabled"),
            (Code::Unauthenticated, "certificate_expired", "reenroll"),
            (Code::Unauthenticated, "certificate_superseded", "reenroll"),
            (Code::InvalidArgument, "bad_request", "next check"),
            (Code::Unavailable, "session_unsettled", "soon"),
            (Code::Unavailable, "unavailable", "soon"),
            (Code::Unimplemented, "", "soon"),
            (Code::Internal, "node_disabled", "soon"),
            (Code::Unauthenticated, "bad_request", "soon"),
        ] {
            assert_eq!(kind(code, reason), expected, "{code:?} {reason}");
        }
    }

    #[test]
    fn only_a_later_certificate_of_the_stored_ca_for_the_new_key_and_node_is_accepted() {
        let (ca, other_ca) = (Ca::new(), Ca::new());
        let key = p256();
        let node = Uuid::from_u128(1);
        let at = |seconds: u64| {
            rcgen::date_time_ymd(1970, 1, 1) + std::time::Duration::from_secs(seconds)
        };
        let params = |change: &dyn Fn(&mut CertificateParams)| {
            let mut params = node_params(&node.to_string());
            params.not_before = at(1_000);
            params.not_after = at(9_000);
            change(&mut params);
            params
        };
        let issue = |ca: &Ca, key: &KeyPair, change: &dyn Fn(&mut CertificateParams)| {
            params(change).signed_by(key, &ca.issuer).unwrap().pem()
        };
        let good = issue(&ca, &key, &|_| {});
        let taken = |pem: &str, used_end| accept(pem, &key, &ca.der, (node, used_end)).is_some();
        // Ends after the one in use, and is valid from the moment that one ends at the latest.
        assert!(taken(&good, 8_999));
        assert!(taken(&good, 1_000));

        let uri = |text: &str| SanType::URI(text.to_owned().try_into().unwrap());
        let this = format!("urn:wb:node:{node}");
        let other = format!("urn:wb:node:{}", Uuid::from_u128(2));
        let huge: Vec<SanType> = (0..1_000)
            .map(|n| SanType::DnsName(format!("name-{n:020}.example").try_into().unwrap()))
            .chain([uri(&this)])
            .collect();
        let large = issue(&ca, &key, &|p| p.subject_alt_names = huge.clone());
        assert!(large.len() > FILE_LIMIT);
        for (case, pem, used_end) in [
            ("ends at the same time", good.clone(), 9_000),
            ("ends earlier", good.clone(), 9_001),
            ("valid only after the one in use ends", good.clone(), 999),
            ("another CA", issue(&other_ca, &key, &|_| {}), 8_000),
            ("another key", issue(&ca, &p256(), &|_| {}), 8_000),
            (
                "no extended key usage",
                issue(&ca, &key, &|p| p.extended_key_usages = Vec::new()),
                8_000,
            ),
            (
                "no clientAuth",
                issue(&ca, &key, &|p| {
                    p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
                }),
                8_000,
            ),
            (
                "no name",
                issue(&ca, &key, &|p| p.subject_alt_names = Vec::new()),
                8_000,
            ),
            (
                "another node",
                issue(&ca, &key, &|p| p.subject_alt_names = vec![uri(&other)]),
                8_000,
            ),
            (
                "two nodes",
                issue(&ca, &key, &|p| {
                    p.subject_alt_names = vec![uri(&this), uri(&other)];
                }),
                8_000,
            ),
            ("too large to be read back", large.clone(), 8_000),
            ("no certificate", "zz9".to_owned(), 8_000),
        ] {
            assert!(!taken(&pem, used_end), "{case}");
        }
    }
}
