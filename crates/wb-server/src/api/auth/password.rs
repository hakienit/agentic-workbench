//! Password hashing and rules (docs/specs/WB-003-tasks.md 2.7, ADR-0010).
//!
//! Argon2id, version 0x13, PHC string. Source of the numbers, OWASP Password Storage Cheat Sheet
//! (source commit `4d7a5dbd`, 2026-12-13, read 2026-12-15): "Use Argon2id with a minimum
//! configuration of 19 MiB of memory, an iteration count of 2, and 1 degree of parallelism."
//! The constants are named here and not taken from the crate default, so a later crate change
//! cannot weaken new hashes silently. Verification reads the parameters from the stored string.

use std::collections::HashSet;
use std::fmt;
use std::sync::{Arc, OnceLock};

use argon2::password_hash::{PasswordHasher as _, PasswordVerifier as _};
use argon2::{Algorithm, Argon2, Params, PasswordHash, Version};
use tokio::sync::Semaphore;

pub const M_COST_KIB: u32 = 19456;
pub const T_COST: u32 = 2;
pub const P_COST: u32 = 1;
const OUTPUT_LEN: usize = 32;

const MIN_CHARS: usize = 12;
const MAX_BYTES: usize = 1024;

pub const REASON_TOO_SHORT: &str = "password must have at least 12 characters";
pub const REASON_TOO_LONG: &str = "password must have at most 1024 bytes";
pub const REASON_WHITESPACE: &str = "password must not be only whitespace";
pub const REASON_COMMON: &str = "password is too common";
pub const REASON_EMAIL: &str = "password must not be the email address";

const COMMON_PASSWORDS: &str = include_str!("common-passwords.txt");

/// A password in transit. `Debug` redacts it; there is no `Display` and no `Serialize`.
#[cfg_attr(not(test), expect(dead_code, reason = "used by B-09 (auth handlers)"))]
pub struct Secret(pub String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// Hashing failed (CSPRNG, parameters or a lost blocking task). Carries no detail on purpose.
#[derive(Debug)]
#[cfg_attr(not(test), expect(dead_code, reason = "used by B-09 (auth handlers)"))]
pub struct HashError;

/// The reason a new password is refused; a fixed text, never the password.
///
/// Rules: at least 12 Unicode scalar values, at most 1024 bytes, not only whitespace, not in the
/// bundled list (compared lower-cased), not equal to the email (case-insensitive).
#[cfg_attr(not(test), expect(dead_code, reason = "used by B-09 (auth handlers)"))]
pub fn check_new(password: &str, email: &str) -> Result<(), &'static str> {
    if password.chars().count() < MIN_CHARS {
        return Err(REASON_TOO_SHORT);
    }
    if password.len() > MAX_BYTES {
        return Err(REASON_TOO_LONG);
    }
    if password.trim().is_empty() {
        return Err(REASON_WHITESPACE);
    }
    let lower = password.to_lowercase();
    if common_passwords().contains(lower.as_str()) {
        return Err(REASON_COMMON);
    }
    if lower == email.to_lowercase() {
        return Err(REASON_EMAIL);
    }
    Ok(())
}

fn common_passwords() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        COMMON_PASSWORDS
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect()
    })
}

fn argon2() -> Result<Argon2<'static>, HashError> {
    let params =
        Params::new(M_COST_KIB, T_COST, P_COST, Some(OUTPUT_LEN)).map_err(|_| HashError)?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

fn hash_blocking(password: &str) -> Result<String, HashError> {
    // The crate draws a 16-byte salt from the OS (`getrandom`) for each call.
    let hash = argon2()?
        .hash_password(password.as_bytes())
        .map_err(|_| HashError)?;
    Ok(hash.to_string())
}

/// `true` when `password` matches the stored PHC string. A string that does not parse is `false`.
fn verify_blocking(password: &str, phc: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(phc) else {
        return false;
    };
    // Algorithm, version and parameters come from the stored string.
    argon2().is_ok_and(|a| a.verify_password(password.as_bytes(), &parsed).is_ok())
}

/// Hashes and verifies on the blocking pool, at most `available_parallelism()` at a time (each
/// holds about 19 MiB). Without this a login flood would exhaust CPU and memory.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by B-08 (state) and B-09 (auth handlers)")
)]
pub struct Hasher {
    permits: Arc<Semaphore>,
    /// PHC string verified against when the email is unknown, so the time does not reveal it.
    dummy: Arc<str>,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by B-08 (state) and B-09 (auth handlers)")
)]
impl Hasher {
    /// Makes the dummy PHC string (one hash, synchronously). It panics when the OS CSPRNG is
    /// unavailable: the server must not start without it.
    pub fn new() -> Hasher {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).expect("OS CSPRNG unavailable at start");
        // A random password nobody knows, so the dummy cannot match anything.
        let password = secret
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let dummy = hash_blocking(&password).expect("dummy password hash at start");
        let permits = std::thread::available_parallelism().map_or(1, |n| n.get());
        Hasher {
            permits: Arc::new(Semaphore::new(permits)),
            dummy: dummy.into(),
        }
    }

    pub async fn hash(&self, pw: Secret) -> Result<String, HashError> {
        let permit = Arc::clone(&self.permits)
            .acquire_owned()
            .await
            .map_err(|_| HashError)?;
        tokio::task::spawn_blocking(move || {
            // The permit lives as long as the blocking work, even if the caller is dropped.
            let _permit = permit;
            hash_blocking(&pw.0)
        })
        .await
        .map_err(|_| HashError)?
    }

    /// `phc = None` (unknown email) runs the same work against the dummy and returns `false`.
    pub async fn verify(&self, pw: Secret, phc: Option<&str>) -> bool {
        let known = phc.is_some();
        let phc: Arc<str> = phc.map_or_else(|| Arc::clone(&self.dummy), Arc::from);
        let Ok(permit) = Arc::clone(&self.permits).acquire_owned().await else {
            return false;
        };
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            verify_blocking(&pw.0, &phc) && known
        })
        .await
        .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMAIL: &str = "Admin@Example.com";

    #[test]
    fn check_new_accepts_a_good_password() {
        assert_eq!(check_new("correct horse battery", EMAIL), Ok(()));
        assert_eq!(check_new(&"a1".repeat(512), EMAIL), Ok(())); // exactly 1024 bytes
    }

    #[test]
    fn check_new_counts_unicode_scalar_values_not_bytes() {
        // 11 scalar values, 22 bytes.
        assert_eq!(
            check_new(&"\u{e9}".repeat(11), EMAIL),
            Err(REASON_TOO_SHORT)
        );
        assert_eq!(check_new(&"\u{e9}".repeat(12), EMAIL), Ok(()));
        assert_eq!(check_new("elevenchars", EMAIL), Err(REASON_TOO_SHORT));
        assert_eq!(check_new("twelve-chars", EMAIL), Ok(()));
        assert_eq!(check_new("", EMAIL), Err(REASON_TOO_SHORT));
    }

    #[test]
    fn check_new_refuses_more_than_1024_bytes() {
        assert_eq!(check_new(&"a".repeat(1025), EMAIL), Err(REASON_TOO_LONG));
        assert_eq!(
            check_new(&"\u{e9}".repeat(513), EMAIL),
            Err(REASON_TOO_LONG)
        );
    }

    #[test]
    fn check_new_refuses_only_whitespace() {
        assert_eq!(check_new(&" ".repeat(12), EMAIL), Err(REASON_WHITESPACE));
        assert_eq!(
            check_new(" \t\n\u{a0} \r \t\n \u{3000}  ", EMAIL),
            Err(REASON_WHITESPACE)
        );
        assert_eq!(check_new("            x", EMAIL), Ok(()));
    }

    #[test]
    fn check_new_refuses_bundled_common_passwords_in_any_case() {
        assert_eq!(check_new("zxcvbnm123456789", EMAIL), Err(REASON_COMMON));
        assert_eq!(check_new("ZxCvBnM123456789", EMAIL), Err(REASON_COMMON));
        assert_eq!(check_new("01telemike01", EMAIL), Err(REASON_COMMON));
        assert_eq!(check_new("zxcvbnm-not-listed-7f3a91c2", EMAIL), Ok(()));
    }

    #[test]
    fn check_new_refuses_the_email_in_any_case() {
        assert_eq!(check_new("admin@example.com", EMAIL), Err(REASON_EMAIL));
        assert_eq!(check_new("ADMIN@EXAMPLE.COM", EMAIL), Err(REASON_EMAIL));
        assert_eq!(check_new("admin@example.com!", EMAIL), Ok(()));
    }

    #[test]
    fn the_reasons_never_contain_the_password() {
        let secret = "s3cr3t-value-xyz";
        let err = check_new(secret, secret).unwrap_err();
        assert!(!err.contains(secret));
    }

    #[test]
    fn bundled_list_is_lower_case_sorted_unique_long_and_counted_in_its_header() {
        let entries: Vec<&str> = COMMON_PASSWORDS
            .lines()
            .filter(|l| !l.starts_with('#'))
            .collect();
        assert!(entries.len() > 100, "{}", entries.len());
        for e in &entries {
            assert!(e.chars().count() >= 12, "{e}");
            assert_eq!(*e, e.to_lowercase(), "{e}");
        }
        assert!(entries.windows(2).all(|w| w[0] < w[1]), "sorted and unique");
        let header = format!("# Entries: {}.", entries.len());
        assert!(COMMON_PASSWORDS.lines().any(|l| l == header), "{header}");
        assert_eq!(common_passwords().len(), entries.len());
    }

    #[test]
    fn secret_debug_is_redacted() {
        assert_eq!(
            format!("{:?}", Secret("hunter2hunter2".into())),
            "Secret(<redacted>)"
        );
    }

    fn secret(s: &str) -> Secret {
        Secret(s.to_owned())
    }

    #[tokio::test]
    async fn hash_has_the_owasp_prefix_and_verifies_only_the_right_password() {
        let hasher = Hasher::new();
        assert!(
            hasher.dummy.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "dummy uses the same parameters"
        );
        let phc = hasher.hash(secret("correct horse battery")).await.unwrap();
        assert!(phc.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"), "{phc}");
        let again = hasher.hash(secret("correct horse battery")).await.unwrap();
        assert_ne!(phc, again, "a fresh salt for each hash");

        assert!(
            hasher
                .verify(secret("correct horse battery"), Some(&phc))
                .await
        );
        assert!(
            !hasher
                .verify(secret("correct horse batterz"), Some(&phc))
                .await
        );
        assert!(!hasher.verify(secret(""), Some(&phc)).await);
    }

    #[tokio::test]
    async fn verify_against_no_hash_or_a_broken_hash_is_false() {
        let hasher = Hasher::new();
        assert!(!hasher.verify(secret("correct horse battery"), None).await);
        // Even the password of the dummy hash (unknown here) could not turn this into a success:
        // `None` is false by construction.
        assert!(!hasher.verify(secret("x"), Some("not a phc string")).await);
        assert!(!hasher.verify(secret("x"), Some("")).await);
    }

    #[tokio::test]
    async fn a_hash_made_with_other_parameters_still_verifies() {
        let hasher = Hasher::new();
        // Cheaper and different from the constants, as an older or newer release could store.
        let params = Params::new(8, 1, 1, Some(16)).unwrap();
        let old = Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password(b"an older password")
            .unwrap()
            .to_string();
        assert!(old.starts_with("$argon2id$v=19$m=8,t=1,p=1$"), "{old}");
        assert!(hasher.verify(secret("an older password"), Some(&old)).await);
        assert!(!hasher.verify(secret("another password"), Some(&old)).await);
    }

    #[tokio::test]
    async fn hashing_waits_for_a_permit() {
        let hasher = Hasher::new();
        let all =
            u32::try_from(std::thread::available_parallelism().map_or(1, |n| n.get())).unwrap();
        let held = hasher
            .permits
            .clone()
            .acquire_many_owned(all)
            .await
            .unwrap();
        let attempt = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            hasher.hash(secret("correct horse battery")),
        )
        .await;
        assert!(attempt.is_err(), "no permit, no hash");
        drop(held);
        assert!(hasher.hash(secret("correct horse battery")).await.is_ok());
    }
}
