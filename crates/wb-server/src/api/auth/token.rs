//! Session token (docs/specs/WB-003-tasks.md 2.6, ADR-0010).
//!
//! The cookie value is 32 bytes from the OS CSPRNG as base64url without padding (43 characters).
//! The database key `user_session.id` is the lower-case hex SHA-256 of that string. The value is
//! never logged, stored or audited; `Debug` redacts it.

use std::fmt::{self, Write as _};

use axum::http::HeaderValue;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

use crate::config::{PublicUrl, Scheme};

const COOKIE_NAME: &str = "wb_session";
const TOKEN_BYTES: usize = 32;
const TOKEN_CHARS: usize = 43;

/// A session cookie value. Only `generate` and `parse` build one, so every value has the shape
/// `^[A-Za-z0-9_-]{43}$`.
pub struct SessionToken(String);

impl fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionToken(<redacted>)")
    }
}

impl SessionToken {
    /// A fresh token. An OS CSPRNG failure is an error (the caller answers 500); there is no weaker
    /// fallback.
    pub fn generate() -> Result<SessionToken, getrandom::Error> {
        let mut bytes = [0u8; TOKEN_BYTES];
        getrandom::fill(&mut bytes)?;
        Ok(SessionToken(URL_SAFE_NO_PAD.encode(bytes)))
    }

    /// The token for a cookie value, or `None` when the value does not match
    /// `^[A-Za-z0-9_-]{43}$` (treated as no session, without a database query).
    pub fn parse(value: &str) -> Option<SessionToken> {
        let valid = value.len() == TOKEN_CHARS
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        valid.then(|| SessionToken(value.to_owned()))
    }

    /// `user_session.id`: lower-case hex SHA-256 of the ASCII bytes of the cookie value.
    pub fn session_id(&self) -> String {
        let digest = Sha256::digest(self.0.as_bytes());
        let mut id = String::with_capacity(64);
        for byte in digest {
            let _ = write!(id, "{byte:02x}");
        }
        id
    }

    /// `Set-Cookie` value for login.
    pub fn cookie_header(&self, public_url: &PublicUrl) -> HeaderValue {
        header(&format!(
            "{COOKIE_NAME}={}; HttpOnly;{} SameSite=Lax; Path=/",
            self.0,
            secure_attribute(public_url)
        ))
    }

    /// `Set-Cookie` value for logout and password change.
    pub fn clear_cookie_header(public_url: &PublicUrl) -> HeaderValue {
        header(&format!(
            "{COOKIE_NAME}=; HttpOnly;{} SameSite=Lax; Path=/; Max-Age=0",
            secure_attribute(public_url)
        ))
    }
}

/// `Secure` is left out only for `http` on a loopback host (WB-003 amendment D-3): Safari does not
/// store a `Secure` cookie set over plain http. Every other case keeps it. Reads the configuration
/// only, never the request.
fn secure_attribute(public_url: &PublicUrl) -> &'static str {
    if public_url.scheme == Scheme::Http && public_url.is_loopback() {
        ""
    } else {
        " Secure;"
    }
}

/// Every input is ASCII from the alphabet above, so the conversion cannot fail.
fn header(text: &str) -> HeaderValue {
    HeaderValue::from_str(text).expect("cookie header is visible ASCII")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_makes_43_url_safe_characters_that_parse_back() {
        let token = SessionToken::generate().unwrap();
        assert_eq!(token.0.len(), 43);
        let parsed = SessionToken::parse(&token.0).unwrap();
        assert_eq!(parsed.0, token.0);
    }

    #[test]
    fn generate_gives_different_tokens() {
        let a = SessionToken::generate().unwrap();
        let b = SessionToken::generate().unwrap();
        assert_ne!(a.0, b.0);
    }

    #[test]
    fn parse_refuses_malformed_values() {
        let ok = "A".repeat(43);
        assert!(SessionToken::parse(&ok).is_some());
        assert!(SessionToken::parse(&"a-_Z9".repeat(9)[..43]).is_some());
        for bad in [
            "".to_owned(),
            "A".repeat(42),
            "A".repeat(44),
            format!("{}=", "A".repeat(42)),
            format!("{}+", "A".repeat(42)),
            format!("{}/", "A".repeat(42)),
            format!("{} ", "A".repeat(42)),
            format!("{}\n", "A".repeat(42)),
            format!("{}\u{e9}", "A".repeat(41)),
            format!("{}\u{ff21}", "A".repeat(40)),
        ] {
            assert!(SessionToken::parse(&bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn session_id_is_the_lower_case_hex_sha256_of_the_cookie_value() {
        // printf 'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA' | shasum -a 256
        let token = SessionToken::parse(&"A".repeat(43)).unwrap();
        let id = token.session_id();
        assert_eq!(id.len(), 64);
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert_eq!(
            id,
            "0f007385b6f9d4b7eeb2748605afe1a984a0a3bfa3f014d09e2a784ce9e5cd1a"
        );
    }

    #[test]
    fn debug_redacts_the_value() {
        let token = SessionToken::parse(&"B".repeat(43)).unwrap();
        assert_eq!(format!("{token:?}"), "SessionToken(<redacted>)");
    }

    #[test]
    fn cookie_headers_have_the_exact_attributes() {
        let token = SessionToken::parse(&"C".repeat(43)).unwrap();
        // Built by hand: the configuration refuses `http` off loopback, the predicate must not rely on it.
        for (scheme, host, secure) in [
            (Scheme::Http, "127.0.0.1", ""),
            (Scheme::Http, "localhost", ""),
            (Scheme::Http, "wb.example.com", " Secure;"),
            (Scheme::Http, "127.0.0.1.example.com", " Secure;"),
            (Scheme::Https, "wb.example.com", " Secure;"),
            (Scheme::Https, "127.0.0.1", " Secure;"),
            (Scheme::Https, "localhost", " Secure;"),
        ] {
            let url = PublicUrl {
                scheme,
                host: host.to_owned(),
                port: None,
            };
            assert_eq!(
                token.cookie_header(&url).to_str().unwrap(),
                format!(
                    "wb_session={}; HttpOnly;{secure} SameSite=Lax; Path=/",
                    "C".repeat(43)
                ),
                "{}",
                url.origin()
            );
            assert_eq!(
                SessionToken::clear_cookie_header(&url).to_str().unwrap(),
                format!("wb_session=; HttpOnly;{secure} SameSite=Lax; Path=/; Max-Age=0"),
                "{}",
                url.origin()
            );
        }
    }
}
