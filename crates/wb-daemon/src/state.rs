//! `state.json` and the `status` command (docs/specs/WB-008-tasks.md 2.11). `status` only reads.

use std::fmt::Write;
use std::path::Path;

use rcgen::{KeyPair, PublicKeyData};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use x509_parser::pem::parse_x509_pem;
use x509_parser::time::ASN1Time;

use crate::{Failure, identity};

const STATES: [&str; 6] = [
    "connecting",
    "connected",
    "pending",
    "disabled",
    "upgrade_required",
    "reenroll_required",
];

/// Why no adapter is reported, as `run` left it for `status`.
const ADAPTERS: &str = "adapters";
/// What `run` says of the `process` profile, one line, left for `status`.
const PROFILE: &str = "profile";
/// The same of the `container` profile.
const CONTAINER: &str = "container";
/// The runtime that does not confirm the end of an open attempt (WB-010 part D, 1.6).
const UNCONFIRMED: &str = "container-open";

/// Keeps the word of `run` for `status`; `None` removes the one of an earlier check.
pub fn say_adapters(data: &Path, refused: Option<&str>) -> std::io::Result<()> {
    keep(data, ADAPTERS, refused)
}

/// The same for the line about the `process` profile.
pub fn say_profile(data: &Path, line: Option<&str>) -> std::io::Result<()> {
    keep(data, PROFILE, line)
}

pub fn say_contained(data: &Path, line: Option<&str>) -> std::io::Result<()> {
    keep(data, CONTAINER, line)
}

pub fn say_unconfirmed(data: &Path, line: Option<&str>) -> std::io::Result<()> {
    keep(data, UNCONFIRMED, line)
}

fn keep(data: &Path, name: &str, text: Option<&str>) -> std::io::Result<()> {
    let Some(text) = text else {
        return match std::fs::remove_file(data.join(name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    };
    identity::write_file(data, name, text.as_bytes())
}

/// Smallest, largest and default value of a timing, the ranges of 2.1.
pub const HEARTBEAT_MS: (u64, u64, u64) = (1_000, 60_000, 15_000);
pub const BACKOFF_MAX_MS: (u64, u64, u64) = (1_000, 300_000, 60_000);

/// A value from `Welcome` or `state.json`. Outside the range means the default, so that no peer and
/// no file can make a busy loop.
pub fn within(value: Option<u64>, (min, max, default): (u64, u64, u64)) -> u64 {
    value.filter(|v| (min..=max).contains(v)).unwrap_or(default)
}

/// The content of `state.json`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Saved {
    pub state: &'static str,
    pub heartbeat_ms: u64,
    pub backoff_max_ms: u64,
}

/// A missing or bad file, and the file of another key, mean the defaults; they never block a
/// command.
pub fn read(data: &Path, pubkey_sha256: &str) -> Saved {
    let json = identity::read_small(&data.join("state.json"), 4096)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .filter(|json| json["pubkeySha256"] == *pubkey_sha256)
        .unwrap_or_default();
    Saved {
        state: STATES
            .into_iter()
            .find(|s| json["state"] == *s)
            .unwrap_or(STATES[0]),
        heartbeat_ms: within(json["heartbeatIntervalMs"].as_u64(), HEARTBEAT_MS),
        backoff_max_ms: within(json["reconnectBackoffMaxMs"].as_u64(), BACKOFF_MAX_MS),
    }
}

pub fn write(data: &Path, saved: Saved, pubkey_sha256: &str) -> std::io::Result<()> {
    let json = serde_json::json!({
        "state": saved.state,
        "heartbeatIntervalMs": saved.heartbeat_ms,
        "reconnectBackoffMaxMs": saved.backoff_max_ms,
        "updatedAt": rfc3339(ASN1Time::now()),
        "pubkeySha256": pubkey_sha256,
    });
    identity::write_file(data, "state.json", format!("{json}\n").as_bytes())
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

fn rfc3339(time: ASN1Time) -> String {
    let t = time.to_datetime();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        t.year(),
        t.month() as u8,
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
    )
}

/// The stored identity of one directory, read and parsed.
pub struct Loaded {
    pub node_id: Uuid,
    pub url: identity::Url,
    /// Who may give work to this node; `Unknown` for a file of the old shape.
    pub kind: identity::Kind,
    pub key_pem: String,
    pub cert_pem: String,
    /// The time of issue; renewal is due at two thirds of the life.
    pub not_before: ASN1Time,
    pub not_after: ASN1Time,
    pub pubkey_sha256: String,
}

impl Loaded {
    pub fn expired(&self) -> bool {
        self.not_after.timestamp() <= ASN1Time::now().timestamp()
    }
}

/// No file of an identity is read beyond this.
pub const FILE_LIMIT: usize = 16 * 1024;

/// `dir` is the answer of `identity::current`.
pub fn load(data: &Path, dir: &Path) -> Result<Loaded, Failure> {
    let failed = |why: &str| Failure::Failed(format!("{}: {why}", data.display()));
    let file = |name| {
        identity::read_small(&dir.join(name), FILE_LIMIT as u64)
            .map_err(|e| failed(&format!("cannot read {name}: {e}")))
    };
    let (node_id, url, kind) = identity::parse_node_toml(&file("node.toml")?)
        .ok_or_else(|| failed("node.toml is not valid"))?;
    let key_pem = file("key.pem")?;
    let key = KeyPair::from_pem(&key_pem).map_err(|_| failed("key.pem is not a valid key"))?;
    let cert_pem = file("cert.pem")?;
    let bad_cert = || failed("cert.pem is not a valid certificate");
    let (_, pem) = parse_x509_pem(cert_pem.as_bytes()).map_err(|_| bad_cert())?;
    let validity = pem.parse_x509().map_err(|_| bad_cert())?.validity().clone();
    Ok(Loaded {
        node_id,
        url,
        kind,
        key_pem,
        cert_pem,
        not_before: validity.not_before,
        not_after: validity.not_after,
        pubkey_sha256: sha256_hex(&key.subject_public_key_info()),
    })
}

pub fn status(data: &Path) -> Result<String, Failure> {
    let failed = |why: &str| Failure::Failed(format!("{}: {why}", data.display()));
    let dir = identity::current(data)
        .map_err(|e| failed(&e.to_string()))?
        .ok_or_else(|| failed("not enrolled"))?;
    let id = load(data, &dir)?;
    let state = if id.expired() {
        "reenroll_required"
    } else {
        read(data, &id.pubkey_sha256).state
    };
    // Only a known word: the file is never printed.
    let adapters = identity::read_small(&data.join(ADAPTERS), 64)
        .ok()
        .filter(|word| *word == crate::adapters::OTHER_VERSION)
        .map(|word| format!("adapters: not reported, {word}\n"))
        .unwrap_or_default();
    let said = |file, what: &str| {
        identity::read_small(&data.join(file), 1024)
            .ok()
            // One line of plain text, so that it can add no line of its own to the answer.
            .filter(|line| line.bytes().all(|b| b.is_ascii_graphic() || b == b' '))
            .map(|line| format!("{what}: {line}\n"))
            .unwrap_or_default()
    };
    let profile = said(PROFILE, "isolation/process");
    // One line for the profile, and one for each image that is left out; each gets the key, so
    // none of them can pass for another line of the answer.
    let contained: String = identity::read_small(&data.join(CONTAINER), 16 * 1024)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.bytes().all(|b| b.is_ascii_graphic() || b == b' '))
        .map(|line| format!("isolation/container: {line}\n"))
        .collect();
    let contained = contained + &said(UNCONFIRMED, "container");
    Ok(format!(
        "node_id: {}\ncontrol_plane_url: {}\npubkey_sha256: {}\ncert_not_after: {}\nstate: {state}\nprocess: {}\n{adapters}{profile}{contained}",
        id.node_id,
        id.url.text,
        id.pubkey_sha256,
        rfc3339(id.not_after),
        identity::daemon_process(data),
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
        let toml = identity::node_toml(uuid::Uuid::from_u128(1), &url, identity::Kind::Unknown);
        identity::store(data, [&key.serialize_pem(), &cert, &cert, &toml]).unwrap();
        key
    }

    /// The kind that `run` hands to the supervisor is the one that `node.toml` holds.
    #[test]
    fn load_returns_the_kind_of_the_file() {
        let owner = uuid::Uuid::from_u128(0x42);
        let url = identity::parse_url("https://wb.example.com").unwrap();
        for kind in [
            identity::Kind::Unknown,
            identity::Kind::Shared,
            identity::Kind::Personal(owner),
        ] {
            let tmp = TempDir::new();
            enrolled(tmp.path(), 2999);
            let dir = tmp.path().join("identity");
            let toml = identity::node_toml(uuid::Uuid::from_u128(1), &url, kind);
            identity::write_file(&dir, "node.toml", toml.as_bytes()).unwrap();
            let loaded = load(tmp.path(), &dir).unwrap_or_else(|_| panic!("load"));
            assert_eq!(loaded.kind, kind);
        }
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
        let hash = sha256_hex(&key.subject_public_key_info());
        let other = "0".repeat(64);
        for (file, state) in [
            (None, "connecting"),
            (Some((r#""state":"pending""#, &hash)), "pending"),
            (Some((r#""state":"disabled","extra":1"#, &hash)), "disabled"),
            // Of the key of an identity that was replaced: ignored.
            (Some((r#""state":"disabled""#, &other)), "connecting"),
            (
                Some((r#""state":"something\nnode_id: x""#, &hash)),
                "connecting",
            ),
        ] {
            if let Some((fields, hash)) = file {
                let text = format!(r#"{{{fields},"pubkeySha256":"{hash}"}}"#);
                std::fs::write(tmp.path().join("state.json"), text).unwrap();
            }
            assert_eq!(
                status(tmp.path()).unwrap(),
                format!("{head}state: {state}\nprocess: not running\n"),
                "{file:?}"
            );
        }
        // A file without the field, as no writer makes it, and no JSON at all.
        for text in [r#"{"state":"pending"}"#, "not json"] {
            std::fs::write(tmp.path().join("state.json"), text).unwrap();
            assert!(
                status(tmp.path())
                    .unwrap()
                    .contains("\nstate: connecting\n")
            );
        }
    }

    #[test]
    fn status_names_why_no_adapter_is_reported() {
        let tmp = TempDir::new();
        enrolled(tmp.path(), 2999);
        let line = "\nadapters: not reported, worker_version\n";
        say_adapters(tmp.path(), None).unwrap();
        assert!(!status(tmp.path()).unwrap().contains("adapters:"));
        say_adapters(tmp.path(), Some(crate::adapters::OTHER_VERSION)).unwrap();
        assert!(status(tmp.path()).unwrap().ends_with(line));
        // What is not a word of the daemon is not printed.
        say_adapters(tmp.path(), Some("x\nnode_id: y")).unwrap();
        assert!(!status(tmp.path()).unwrap().contains("node_id: y"));
        say_adapters(tmp.path(), None).unwrap();
        assert!(!tmp.path().join(ADAPTERS).exists());
    }

    #[test]
    fn status_says_what_run_said_of_the_process_profile() {
        let tmp = TempDir::new();
        enrolled(tmp.path(), 2999);
        let said = "not reported, landlock_too_old (landlock_too_old errno 0)";
        say_profile(tmp.path(), Some(said)).unwrap();
        let line = format!("\nisolation/process: {said}\n");
        assert!(status(tmp.path()).unwrap().ends_with(&line));
        say_profile(tmp.path(), Some("x\nnode_id: y")).unwrap();
        assert!(!status(tmp.path()).unwrap().contains("isolation"));
        say_profile(tmp.path(), None).unwrap();
        assert!(!tmp.path().join(PROFILE).exists());
    }

    #[test]
    fn timings_of_the_state_file_are_taken_only_within_their_ranges() {
        let tmp = TempDir::new();
        for (heartbeat, ceiling, want) in [
            (1_000, 1_000, (1_000, 1_000)),
            (60_000, 300_000, (60_000, 300_000)),
            (999, 999, (15_000, 60_000)),
            (60_001, 300_001, (15_000, 60_000)),
            (0, 5_000, (15_000, 5_000)),
        ] {
            let saved = Saved {
                state: "connected",
                heartbeat_ms: heartbeat,
                backoff_max_ms: ceiling,
            };
            write(tmp.path(), saved, "k").unwrap();
            let got = read(tmp.path(), "k");
            assert_eq!((got.heartbeat_ms, got.backoff_max_ms), want);
            assert_eq!(read(tmp.path(), "another key").state, "connecting");
            assert_eq!(read(tmp.path(), "another key").backoff_max_ms, 60_000);
        }
    }

    #[test]
    fn an_expired_certificate_wins_over_the_state_file() {
        let tmp = TempDir::new();
        enrolled(tmp.path(), 2001);
        let hash = load(tmp.path(), &tmp.path().join("identity"))
            .unwrap_or_else(|_| panic!("load"))
            .pubkey_sha256;
        let text = format!(r#"{{"state":"connected","pubkeySha256":"{hash}"}}"#);
        std::fs::write(tmp.path().join("state.json"), text).unwrap();
        let out = status(tmp.path()).unwrap();
        assert!(out.contains("\nstate: reenroll_required\n"), "{out}");
    }

    #[test]
    fn status_without_identity_fails_and_creates_nothing() {
        let tmp = TempDir::new();
        let data = tmp.path().join("absent");
        assert!(matches!(status(&data), Err(Failure::Failed(m)) if m.contains("not enrolled")));
        assert!(!data.exists());
    }

    /// WB-010 part D: each line of the file of `container` gets the key, a line with anything but
    /// plain text is left out, and the open attempts have a line of their own.
    #[test]
    fn status_prints_what_run_said_of_container() {
        let tmp = TempDir::new();
        enrolled(tmp.path(), 2999);
        let lines = || status(tmp.path()).unwrap();
        assert!(!lines().contains("container"));
        say_contained(
            tmp.path(),
            Some("reported\nnot offered, x (a)\nbad\u{1b}[2J"),
        )
        .unwrap();
        say_unconfirmed(tmp.path(), Some("an attempt stays open: /run/r.sock")).unwrap();
        let said = lines();
        let found: Vec<&str> = said.lines().filter(|l| l.contains("container")).collect();
        assert_eq!(
            found,
            [
                "isolation/container: reported",
                "isolation/container: not offered, x (a)",
                "container: an attempt stays open: /run/r.sock",
            ]
        );
        say_contained(tmp.path(), None).unwrap();
        say_unconfirmed(tmp.path(), None).unwrap();
        assert!(!lines().contains("container"));
    }
}
