//! Configuration from the environment (docs/specs/WB-003-tasks.md 2.3).
//!
//! `Config::from_env` is pure: the caller passes the lookup (`std::env::var` in `main`, a map in tests).
//! A `ConfigError` names the variable and a fixed reason; it never carries a value.

use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

use tracing::Level;

type Lookup<'a> = &'a dyn Fn(&str) -> Option<String>;

/// A value that must never reach a log line or an error: `Debug` hides it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// The variable at fault and a fixed reason. No value is ever stored here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub var: &'static str,
    pub reason: &'static str,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.var, self.reason)
    }
}

impl std::error::Error for ConfigError {}

fn err(var: &'static str, reason: &'static str) -> ConfigError {
    ConfigError { var, reason }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    Json,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Http,
    Https,
}

/// `WB_PUBLIC_URL`, parsed. The host is lower-cased and a port equal to the scheme default is dropped,
/// so `origin()` and `authority()` equal what a browser sends in `Origin` and `Host`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicUrl {
    pub scheme: Scheme,
    pub host: String,
    pub port: Option<u16>,
}

impl PublicUrl {
    pub fn authority(&self) -> String {
        match self.port {
            Some(p) => format!("{}:{p}", self.host),
            None => self.host.clone(),
        }
    }

    pub fn origin(&self) -> String {
        let scheme = match self.scheme {
            Scheme::Http => "http",
            Scheme::Https => "https",
        };
        format!("{scheme}://{}", self.authority())
    }

    pub fn is_loopback(&self) -> bool {
        self.host == "127.0.0.1" || self.host == "localhost"
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub database_url: Secret,
    pub public_url: PublicUrl,
    pub http_addr: SocketAddr,
    pub session_absolute_ttl_seconds: u64,
    pub session_idle_ttl_seconds: u64,
    pub login_fail_limit: u64,
    pub login_addr_per_minute: u64,
    /// `None`: `/metrics` answers 404.
    pub metrics_token: Option<Secret>,
    pub log_level: Level,
    pub log_format: LogFormat,
    pub cli_login_enabled: bool,
    pub api_key_to_personal_nodes: bool,
    pub api_key_relay_verified: bool,
    /// `WB_WEB_DIR`: the web build `serve` loads into memory at start. `None`: no UI, an unknown
    /// path answers the JSON 404. Only the shape is checked here (no file access, ADR-0024).
    pub web_dir: Option<PathBuf>,
}

impl Config {
    /// Configuration of `serve` (and `admin create`). `migrate` reads its own variable in `main`.
    pub fn from_env(lookup: Lookup<'_>) -> Result<Config, ConfigError> {
        if lookup("WB_MIGRATION_DATABASE_URL").is_some() {
            return Err(err(
                "WB_MIGRATION_DATABASE_URL",
                "must not be set for this command (owner role is for `migrate` only)",
            ));
        }
        let database_url = required(lookup, "WB_DATABASE_URL")?;
        let public_url = parse_public_url(&required(lookup, "WB_PUBLIC_URL")?)?;
        let http_addr = match lookup("WB_HTTP_ADDR") {
            // Loopback by default: a bare start does not listen on the network. A container sets
            // `0.0.0.0:8080` explicitly (WB-004).
            None => SocketAddr::from(([127, 0, 0, 1], 8080)),
            Some(v) => v.parse().map_err(|_| {
                err(
                    "WB_HTTP_ADDR",
                    "must be a socket address such as 127.0.0.1:8080",
                )
            })?,
        };
        let session_absolute_ttl_seconds = integer(
            lookup,
            "WB_SESSION_ABSOLUTE_TTL_SECONDS",
            43_200,
            1,
            604_800,
        )?;
        let session_idle_ttl_seconds =
            integer(lookup, "WB_SESSION_IDLE_TTL_SECONDS", 1_800, 1, 86_400)?;
        if session_idle_ttl_seconds > session_absolute_ttl_seconds {
            return Err(err(
                "WB_SESSION_IDLE_TTL_SECONDS",
                "must be at most WB_SESSION_ABSOLUTE_TTL_SECONDS",
            ));
        }
        let (log_format, log_level) = log_settings(lookup)?;
        Ok(Config {
            database_url: Secret(database_url),
            public_url,
            http_addr,
            session_absolute_ttl_seconds,
            session_idle_ttl_seconds,
            login_fail_limit: integer(lookup, "WB_LOGIN_FAIL_LIMIT", 5, 1, 1_000_000)?,
            login_addr_per_minute: integer(lookup, "WB_LOGIN_ADDR_PER_MINUTE", 20, 1, 1_000_000)?,
            metrics_token: metrics_token(lookup)?,
            log_level,
            log_format,
            cli_login_enabled: boolean(lookup, "WB_CLI_LOGIN_ENABLED", true)?,
            api_key_to_personal_nodes: boolean(lookup, "WB_API_KEY_TO_PERSONAL_NODES", false)?,
            api_key_relay_verified: boolean(lookup, "WB_API_KEY_RELAY_VERIFIED", false)?,
            web_dir: web_dir(lookup)?,
        })
    }
}

/// Unset: `None`. Set: an absolute path (empty or relative is refused, with a fixed text).
fn web_dir(lookup: Lookup<'_>) -> Result<Option<PathBuf>, ConfigError> {
    match lookup("WB_WEB_DIR") {
        None => Ok(None),
        Some(v) if !v.is_empty() && PathBuf::from(&v).is_absolute() => Ok(Some(PathBuf::from(v))),
        Some(_) => Err(err(
            "WB_WEB_DIR",
            "must be an absolute path to the web build (or unset)",
        )),
    }
}

/// Shortest `WB_METRICS_TOKEN` (characters). A bearer token that can be guessed in a few requests
/// protects nothing; 32 characters is 128 bits for a hex token.
const METRICS_TOKEN_MIN_CHARS: usize = 32;

/// Empty or unset: `None` (`/metrics` answers 404). Set but shorter than 32 characters: refused,
/// with a fixed text (the value is never in it).
fn metrics_token(lookup: Lookup<'_>) -> Result<Option<Secret>, ConfigError> {
    match lookup("WB_METRICS_TOKEN").filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some(v) if v.chars().count() < METRICS_TOKEN_MIN_CHARS => Err(err(
            "WB_METRICS_TOKEN",
            "must be at least 32 characters (or empty, to turn /metrics off)",
        )),
        Some(v) => Ok(Some(Secret(v))),
    }
}

/// `WB_LOG_FORMAT` and `WB_LOG_LEVEL`, for every command (`migrate` has no other configuration here).
pub fn log_settings(lookup: Lookup<'_>) -> Result<(LogFormat, Level), ConfigError> {
    let format = match lookup("WB_LOG_FORMAT").as_deref() {
        None | Some("json") => LogFormat::Json,
        Some("text") => LogFormat::Text,
        Some(_) => return Err(err("WB_LOG_FORMAT", "must be json or text")),
    };
    let level = match lookup("WB_LOG_LEVEL").as_deref() {
        None | Some("info") => Level::INFO,
        Some("error") => Level::ERROR,
        Some("warn") => Level::WARN,
        Some("debug") => Level::DEBUG,
        Some("trace") => Level::TRACE,
        Some(_) => {
            return Err(err(
                "WB_LOG_LEVEL",
                "must be error, warn, info, debug or trace",
            ));
        }
    };
    Ok((format, level))
}

fn required(lookup: Lookup<'_>, var: &'static str) -> Result<String, ConfigError> {
    lookup(var)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| err(var, "is required"))
}

/// Digits only (no sign, no space), within `min..=max`; unset gives `default`.
fn integer(
    lookup: Lookup<'_>,
    var: &'static str,
    default: u64,
    min: u64,
    max: u64,
) -> Result<u64, ConfigError> {
    let Some(v) = lookup(var) else {
        return Ok(default);
    };
    let bad = || err(var, "must be an integer within the documented range");
    if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    match v.parse::<u64>() {
        Ok(n) if (min..=max).contains(&n) => Ok(n),
        _ => Err(bad()),
    }
}

fn boolean(lookup: Lookup<'_>, var: &'static str, default: bool) -> Result<bool, ConfigError> {
    match lookup(var).as_deref() {
        None => Ok(default),
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(_) => Err(err(var, "must be true or false")),
    }
}

/// `https://host[:port]`, or `http://` with host `127.0.0.1` or `localhost`. Path only `/`; no query,
/// fragment or user info. Hand-written (no `url` crate, docs/specs/WB-003-tasks.md 2.1).
fn parse_public_url(value: &str) -> Result<PublicUrl, ConfigError> {
    const VAR: &str = "WB_PUBLIC_URL";
    let bad = |reason| err(VAR, reason);
    let (scheme, rest) = match value.split_once("://") {
        Some((s, r)) if s.eq_ignore_ascii_case("https") => (Scheme::Https, r),
        Some((s, r)) if s.eq_ignore_ascii_case("http") => (Scheme::Http, r),
        _ => return Err(bad("must start with https:// or http://")),
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    if !path.is_empty() && path != "/" {
        return Err(bad("must not have a path, query or fragment"));
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    let host_ok = !host.is_empty()
        && host.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    if !host_ok {
        return Err(bad(
            "host must be a DNS name or IPv4 address, with no user info, query or fragment",
        ));
    }
    let port = match port {
        None => None,
        Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
            match p.parse::<u16>() {
                Ok(n) if n > 0 => Some(n),
                _ => return Err(bad("port must be 1 to 65535")),
            }
        }
        Some(_) => return Err(bad("port must be 1 to 65535")),
    };
    let host = host.to_ascii_lowercase();
    let default_port = match scheme {
        Scheme::Http => 80,
        Scheme::Https => 443,
    };
    let url = PublicUrl {
        scheme,
        host,
        port: port.filter(|p| *p != default_port),
    };
    if scheme == Scheme::Http && !url.is_loopback() {
        return Err(bad(
            "http:// is allowed only for host 127.0.0.1 or localhost; use https://",
        ));
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    const DB: &str = "postgres://app:s3cret-db-pw@db.internal/wb";
    /// 32 characters: the shortest metrics token.
    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn base() -> HashMap<&'static str, String> {
        HashMap::from([
            ("WB_DATABASE_URL", DB.to_owned()),
            ("WB_PUBLIC_URL", "https://wb.example.com".to_owned()),
        ])
    }

    fn load(map: &HashMap<&'static str, String>) -> Result<Config, ConfigError> {
        Config::from_env(&|k| map.get(k).cloned())
    }

    fn with(var: &'static str, value: &str) -> Result<Config, ConfigError> {
        let mut m = base();
        m.insert(var, value.to_owned());
        load(&m)
    }

    #[test]
    fn defaults_apply_when_only_the_required_variables_are_set() {
        let c = load(&base()).unwrap();
        assert_eq!(c.database_url.expose(), DB);
        assert_eq!(
            c.public_url,
            PublicUrl {
                scheme: Scheme::Https,
                host: "wb.example.com".into(),
                port: None
            }
        );
        assert_eq!(c.http_addr, "127.0.0.1:8080".parse().unwrap());
        assert_eq!(c.session_absolute_ttl_seconds, 43_200);
        assert_eq!(c.session_idle_ttl_seconds, 1_800);
        assert_eq!(c.login_fail_limit, 5);
        assert_eq!(c.login_addr_per_minute, 20);
        assert_eq!(c.metrics_token, None);
        assert_eq!(c.log_level, Level::INFO);
        assert_eq!(c.log_format, LogFormat::Json);
        assert!(c.cli_login_enabled);
        assert!(!c.api_key_to_personal_nodes);
        assert!(!c.api_key_relay_verified);
        assert_eq!(c.web_dir, None);
    }

    #[test]
    fn web_dir_is_unset_or_an_absolute_path_and_nothing_else() {
        assert_eq!(
            with("WB_WEB_DIR", "/srv/wb/web/dist").unwrap().web_dir,
            Some(PathBuf::from("/srv/wb/web/dist"))
        );
        for bad in ["", "dist", "./dist", "../dist", "~/dist"] {
            let e = with("WB_WEB_DIR", bad).unwrap_err();
            assert_eq!(e.var, "WB_WEB_DIR", "{bad:?}");
            assert_eq!(
                e.to_string(),
                "WB_WEB_DIR: must be an absolute path to the web build (or unset)"
            );
        }
        // the error never carries the value
        assert!(
            !with("WB_WEB_DIR", "secret-relative")
                .unwrap_err()
                .to_string()
                .contains("secret")
        );
    }

    #[test]
    fn every_variable_is_read() {
        let mut m = base();
        for (k, v) in [
            ("WB_HTTP_ADDR", "127.0.0.1:9000"),
            ("WB_SESSION_ABSOLUTE_TTL_SECONDS", "600"),
            ("WB_SESSION_IDLE_TTL_SECONDS", "300"),
            ("WB_LOGIN_FAIL_LIMIT", "7"),
            ("WB_LOGIN_ADDR_PER_MINUTE", "9"),
            ("WB_METRICS_TOKEN", TOKEN),
            ("WB_LOG_LEVEL", "debug"),
            ("WB_LOG_FORMAT", "text"),
            ("WB_CLI_LOGIN_ENABLED", "false"),
            ("WB_API_KEY_TO_PERSONAL_NODES", "true"),
            ("WB_API_KEY_RELAY_VERIFIED", "true"),
        ] {
            m.insert(k, v.to_owned());
        }
        let c = load(&m).unwrap();
        assert_eq!(c.http_addr, "127.0.0.1:9000".parse().unwrap());
        assert_eq!(c.session_absolute_ttl_seconds, 600);
        assert_eq!(c.session_idle_ttl_seconds, 300);
        assert_eq!(c.login_fail_limit, 7);
        assert_eq!(c.login_addr_per_minute, 9);
        assert_eq!(c.metrics_token.unwrap().expose(), TOKEN);
        assert_eq!(c.log_level, Level::DEBUG);
        assert_eq!(c.log_format, LogFormat::Text);
        assert!(!c.cli_login_enabled);
        assert!(c.api_key_to_personal_nodes);
        assert!(c.api_key_relay_verified);
    }

    #[test]
    fn required_variables_are_required_and_empty_counts_as_missing() {
        for var in ["WB_DATABASE_URL", "WB_PUBLIC_URL"] {
            let mut m = base();
            m.remove(var);
            assert_eq!(load(&m).unwrap_err().var, var);
            m.insert(var, String::new());
            assert_eq!(load(&m).unwrap_err().var, var);
        }
    }

    #[test]
    fn migration_url_is_refused_by_name_even_when_empty() {
        for v in ["postgres://owner:ownerpw@db/wb", ""] {
            let e = with("WB_MIGRATION_DATABASE_URL", v).unwrap_err();
            assert_eq!(e.var, "WB_MIGRATION_DATABASE_URL");
            assert!(!e.to_string().contains("ownerpw"));
        }
    }

    #[test]
    fn empty_metrics_token_means_none() {
        assert_eq!(with("WB_METRICS_TOKEN", "").unwrap().metrics_token, None);
    }

    #[test]
    fn a_metrics_token_shorter_than_32_characters_is_refused_without_its_value() {
        for short in ["shortsecret", &TOKEN[..31]] {
            let e = with("WB_METRICS_TOKEN", short).unwrap_err();
            assert_eq!(e.var, "WB_METRICS_TOKEN", "{short}");
            assert_eq!(
                e.to_string(),
                "WB_METRICS_TOKEN: must be at least 32 characters (or empty, to turn /metrics off)"
            );
            assert!(!e.to_string().contains(short), "{short}");
        }
        assert_eq!(
            with("WB_METRICS_TOKEN", TOKEN)
                .unwrap()
                .metrics_token
                .unwrap()
                .expose(),
            TOKEN
        );
        // Characters, not bytes: 32 two-byte characters pass, 31 do not.
        assert!(with("WB_METRICS_TOKEN", &"é".repeat(32)).is_ok());
        assert!(with("WB_METRICS_TOKEN", &"é".repeat(31)).is_err());
    }

    #[test]
    fn public_url_accepts_the_allowed_forms() {
        for (input, origin, authority) in [
            (
                "https://wb.example.com",
                "https://wb.example.com",
                "wb.example.com",
            ),
            (
                "https://wb.example.com/",
                "https://wb.example.com",
                "wb.example.com",
            ),
            (
                "https://WB.Example.COM:8443",
                "https://wb.example.com:8443",
                "wb.example.com:8443",
            ),
            (
                "HTTPS://wb.example.com:443",
                "https://wb.example.com",
                "wb.example.com",
            ),
            (
                "https://10.0.0.5:8443/",
                "https://10.0.0.5:8443",
                "10.0.0.5:8443",
            ),
            (
                "http://127.0.0.1:8080",
                "http://127.0.0.1:8080",
                "127.0.0.1:8080",
            ),
            (
                "http://localhost:3000/",
                "http://localhost:3000",
                "localhost:3000",
            ),
            ("http://localhost:80", "http://localhost", "localhost"),
        ] {
            let u = parse_public_url(input).unwrap_or_else(|e| panic!("{input}: {e}"));
            assert_eq!(u.origin(), origin, "{input}");
            assert_eq!(u.authority(), authority, "{input}");
        }
        assert!(parse_public_url("http://localhost").unwrap().is_loopback());
        assert!(
            !parse_public_url("https://wb.example.com")
                .unwrap()
                .is_loopback()
        );
    }

    #[test]
    fn public_url_refuses_everything_else_and_names_only_the_variable() {
        for input in [
            "http://wb.example.com",
            "http://127.0.0.1.evil.com",
            "http://10.0.0.5:8080",
            "ftp://wb.example.com",
            "wb.example.com",
            "https://",
            "https://:8443",
            "https://wb.example.com/app",
            "https://wb.example.com//",
            "https://wb.example.com?x=1",
            "https://wb.example.com/?x=1",
            "https://wb.example.com#zz9fr",
            "https://user:pw@wb.example.com",
            "https://user@wb.example.com",
            "https://wb.example.com:",
            "https://wb.example.com:0",
            "https://wb.example.com:65536",
            "https://wb.example.com:+443",
            "https://wb.example.com:44a",
            "https://[::1]:8443",
            "https://wb example.com",
            "https://wb..example.com",
            "https://-wb.example.com",
            "https://wb.example.com\n",
            "https://wb.example.com\\app",
        ] {
            let e = with("WB_PUBLIC_URL", input).unwrap_err();
            assert_eq!(e.var, "WB_PUBLIC_URL", "{input}");
            // The error is a fixed text: it holds no part of the value (user info, host or password).
            for part in ["pw", "evil", "wb.example.com", "10.0.0.5", "zz9fr"] {
                assert!(!e.to_string().contains(part), "{input}: {e}");
            }
        }
    }

    #[test]
    fn http_addr_must_parse() {
        for bad in ["", "8080", "localhost:8080", "0.0.0.0", "0.0.0.0:99999"] {
            assert_eq!(
                with("WB_HTTP_ADDR", bad).unwrap_err().var,
                "WB_HTTP_ADDR",
                "{bad:?}"
            );
        }
        assert_eq!(
            with("WB_HTTP_ADDR", "[::1]:8080").unwrap().http_addr,
            "[::1]:8080".parse().unwrap()
        );
    }

    #[test]
    fn integer_ranges() {
        for (var, min, max) in [
            ("WB_SESSION_ABSOLUTE_TTL_SECONDS", 1u64, 604_800u64),
            ("WB_SESSION_IDLE_TTL_SECONDS", 1, 86_400),
            ("WB_LOGIN_FAIL_LIMIT", 1, 1_000_000),
            ("WB_LOGIN_ADDR_PER_MINUTE", 1, 1_000_000),
        ] {
            let ok = |n: u64| {
                let mut m = base();
                // Keep idle at most absolute whatever pair is under test.
                m.insert("WB_SESSION_ABSOLUTE_TTL_SECONDS", "604800".into());
                m.insert("WB_SESSION_IDLE_TTL_SECONDS", "1".into());
                m.insert(var, n.to_string());
                load(&m)
            };
            assert!(ok(min).is_ok(), "{var} min");
            assert!(ok(max).is_ok(), "{var} max");
            assert_eq!(ok(min - 1).unwrap_err().var, var, "{var} below");
            assert_eq!(ok(max + 1).unwrap_err().var, var, "{var} above");
            for bad in [
                "",
                "-1",
                "+5",
                " 5",
                "5 ",
                "5.0",
                "abc",
                "99999999999999999999999",
            ] {
                assert_eq!(with(var, bad).unwrap_err().var, var, "{var} {bad:?}");
            }
        }
    }

    #[test]
    fn idle_ttl_must_not_exceed_absolute_ttl() {
        let mut m = base();
        m.insert("WB_SESSION_ABSOLUTE_TTL_SECONDS", "600".into());
        m.insert("WB_SESSION_IDLE_TTL_SECONDS", "601".into());
        assert_eq!(load(&m).unwrap_err().var, "WB_SESSION_IDLE_TTL_SECONDS");
        m.insert("WB_SESSION_IDLE_TTL_SECONDS", "600".into());
        assert!(load(&m).is_ok());
        // The default idle TTL (1800) is above a small absolute TTL set alone.
        let e = with("WB_SESSION_ABSOLUTE_TTL_SECONDS", "600").unwrap_err();
        assert_eq!(e.var, "WB_SESSION_IDLE_TTL_SECONDS");
    }

    #[test]
    fn booleans_are_exactly_true_or_false() {
        for var in [
            "WB_CLI_LOGIN_ENABLED",
            "WB_API_KEY_TO_PERSONAL_NODES",
            "WB_API_KEY_RELAY_VERIFIED",
        ] {
            for bad in ["", "TRUE", "1", "yes", "False"] {
                assert_eq!(with(var, bad).unwrap_err().var, var, "{var} {bad:?}");
            }
        }
    }

    #[test]
    fn log_level_and_format() {
        for (v, l) in [
            ("error", Level::ERROR),
            ("warn", Level::WARN),
            ("info", Level::INFO),
            ("debug", Level::DEBUG),
            ("trace", Level::TRACE),
        ] {
            assert_eq!(with("WB_LOG_LEVEL", v).unwrap().log_level, l);
        }
        for bad in ["", "INFO", "off", "3"] {
            assert_eq!(with("WB_LOG_LEVEL", bad).unwrap_err().var, "WB_LOG_LEVEL");
        }
        for bad in ["", "JSON", "xml"] {
            assert_eq!(with("WB_LOG_FORMAT", bad).unwrap_err().var, "WB_LOG_FORMAT");
        }
        // Needs none of the serve variables.
        let none = |_: &str| None;
        assert_eq!(log_settings(&none), Ok((LogFormat::Json, Level::INFO)));
    }

    #[test]
    fn no_error_text_or_debug_output_contains_a_value() {
        let secrets = [DB, "s3cret-db-pw", "metrics-bearer-secret-0123456789abcdef"];
        let mut m = base();
        m.insert("WB_METRICS_TOKEN", secrets[2].into());
        let c = load(&m).unwrap();
        let shown = format!("{c:?}");
        for s in secrets {
            assert!(!shown.contains(s), "Debug of Config shows {s}");
        }
        // Every refusal, with the secrets present in the same environment, stays value-free.
        for (var, bad) in [
            ("WB_HTTP_ADDR", "bad-addr-value"),
            ("WB_LOGIN_FAIL_LIMIT", "bad-int-value"),
            ("WB_LOG_LEVEL", "bad-level-value"),
            ("WB_CLI_LOGIN_ENABLED", "bad-bool-value"),
            ("WB_PUBLIC_URL", "http://bad-public-host.example"),
            ("WB_MIGRATION_DATABASE_URL", "bad-migration-value"),
            ("WB_METRICS_TOKEN", "bad-token"),
        ] {
            let mut m2 = m.clone();
            m2.insert(var, bad.to_owned());
            let text = load(&m2).unwrap_err().to_string();
            assert!(text.starts_with(var), "{text}");
            for s in secrets.iter().copied().chain(["bad-", "bad-public-host"]) {
                assert!(!text.contains(s), "{var}: {text}");
            }
        }
    }
}
