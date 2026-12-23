//! `state.json` and the `status` command (docs/specs/WB-008-tasks.md 2.11). `status` only reads.

use std::fmt::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rcgen::{KeyPair, PublicKeyData};
use sha2::{Digest, Sha256};
use x509_parser::pem::parse_x509_pem;

use crate::{Failure, identity};

const STATES: [&str; 6] = [
    "connecting",
    "connected",
    "pending",
    "disabled",
    "upgrade_required",
    "reenroll_required",
];

/// A missing or bad file means the default, `connecting`; it never blocks a command.
fn read(data: &Path) -> &'static str {
    identity::read_small(&data.join("state.json"), 4096)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|json| STATES.into_iter().find(|s| json["state"] == *s))
        .unwrap_or(STATES[0])
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            // Writing to a `String` cannot fail.
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

pub fn status(data: &Path) -> Result<String, Failure> {
    let failed = |why: &str| Failure::Failed(format!("{}: {why}", data.display()));
    let dir = identity::current(data)
        .map_err(|e| failed(&e.to_string()))?
        .ok_or_else(|| failed("not enrolled"))?;
    let load = |name| {
        identity::read_small(&dir.join(name), 16 * 1024)
            .map_err(|e| failed(&format!("cannot read {name}: {e}")))
    };
    let (node_id, url) = identity::parse_node_toml(&load("node.toml")?)
        .ok_or_else(|| failed("node.toml is not valid"))?;
    let key =
        KeyPair::from_pem(&load("key.pem")?).map_err(|_| failed("key.pem is not a valid key"))?;
    let bad_cert = || failed("cert.pem is not a valid certificate");
    let (_, pem) = parse_x509_pem(load("cert.pem")?.as_bytes())
        .map(|(rest, pem)| (rest.len(), pem))
        .map_err(|_| bad_cert())?;
    let cert = pem.parse_x509().map_err(|_| bad_cert())?;
    let not_after = cert.validity().not_after;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().cast_signed());
    let state = if not_after.timestamp() <= now {
        "reenroll_required"
    } else {
        read(data)
    };
    let t = not_after.to_datetime();
    Ok(format!(
        "node_id: {node_id}\ncontrol_plane_url: {}\npubkey_sha256: {}\n\
         cert_not_after: {:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z\nstate: {state}\n",
        url.text,
        sha256_hex(&key.subject_public_key_info()),
        t.year(),
        t.month() as u8,
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
    ))
}

#[cfg(test)]
mod tests {
    use rcgen::CertificateParams;

    use super::*;
    use crate::identity::testing::TempDir;

    fn enrolled(data: &Path, not_after_year: i32) -> KeyPair {
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut params = CertificateParams::new(vec![]).unwrap();
        params.not_after = rcgen::date_time_ymd(not_after_year, 3, 4);
        let cert = params.self_signed(&key).unwrap().pem();
        let url = identity::parse_url("https://wb.example.com").unwrap();
        let toml = identity::node_toml(uuid::Uuid::from_u128(1), &url);
        identity::store(data, [&key.serialize_pem(), &cert, &cert, &toml]).unwrap();
        key
    }

    #[test]
    fn status_prints_the_identity_and_the_stored_state() {
        let tmp = TempDir::new();
        let key = enrolled(tmp.path(), 2999);
        let head = format!(
            "node_id: 00000000-0000-0000-0000-000000000001\n\
             control_plane_url: https://wb.example.com\n\
             pubkey_sha256: {}\ncert_not_after: 2999-03-04T00:00:00Z\n",
            sha256_hex(&key.subject_public_key_info())
        );
        for (file, state) in [
            (None, "connecting"),
            (Some(r#"{"state":"pending"}"#), "pending"),
            (Some(r#"{"state":"disabled","extra":1}"#), "disabled"),
            (Some(r#"{"state":"something\nnode_id: x"}"#), "connecting"),
            (Some("not json"), "connecting"),
        ] {
            if let Some(file) = file {
                std::fs::write(tmp.path().join("state.json"), file).unwrap();
            }
            assert_eq!(
                status(tmp.path()).unwrap(),
                format!("{head}state: {state}\n"),
                "{file:?}"
            );
        }
    }

    #[test]
    fn an_expired_certificate_wins_over_the_state_file() {
        let tmp = TempDir::new();
        enrolled(tmp.path(), 2001);
        std::fs::write(tmp.path().join("state.json"), r#"{"state":"connected"}"#).unwrap();
        let out = status(tmp.path()).unwrap();
        assert!(out.ends_with("state: reenroll_required\n"), "{out}");
    }

    #[test]
    fn status_without_identity_fails_and_creates_nothing() {
        let tmp = TempDir::new();
        let data = tmp.path().join("absent");
        assert!(matches!(status(&data), Err(Failure::Failed(m)) if m.contains("not enrolled")));
        assert!(!data.exists());
    }
}
