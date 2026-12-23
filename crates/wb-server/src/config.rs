//! Configuration from the environment (docs/specs/WB-003-tasks.md 2.3).
//!
//! The caller of `Config::from_env` passes the lookup (the process environment in `main`, a map in
//! tests). The one file it reads is `WB_DATABASE_URL_FILE`.
//! A `ConfigError` names the variable and a fixed reason; it never carries a value.

use std::fmt;
use std::io::Read;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use tracing::Level;
use zeroize::{Zeroize, Zeroizing};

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
    /// The variable the URL came from, `WB_DATABASE_URL` or `WB_DATABASE_URL_FILE`: every later
    /// database error names it.
    pub database_url_var: &'static str,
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
    /// The node channel (docs/specs/WB-008-tasks.md 2.1). `Some` after `from_env_for_serve`;
    /// `None` after `from_env` (`admin create`, which neither reads nor requires it).
    pub node: Option<NodeConfig>,
}

impl Config {
    /// Configuration of every command but `serve`'s node channel: `admin create`, and the unit
    /// tests of the HTTP layer. It neither reads nor requires the node variables (WB-008 2.1), so
    /// `node` is `None`. `migrate` reads its own variable in `main`.
    pub fn from_env(lookup: Lookup<'_>) -> Result<Config, ConfigError> {
        if lookup("WB_MIGRATION_DATABASE_URL").is_some() {
            return Err(err(
                "WB_MIGRATION_DATABASE_URL",
                "must not be set for this command (owner role is for `migrate` only)",
            ));
        }
        let (database_url, database_url_var) = database_url(lookup)?;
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
            database_url,
            database_url_var,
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
            node: None,
        })
    }

    /// Configuration of `serve`: `from_env`, plus the node channel (docs/specs/WB-008-tasks.md 2.1).
    /// The node variables are checked after the others, and before any bind.
    pub fn from_env_for_serve(lookup: Lookup<'_>) -> Result<Config, ConfigError> {
        let mut config = Config::from_env(lookup)?;
        config.node = Some(NodeConfig::from_env(lookup)?);
        Ok(config)
    }
}

/// `WB_NODE_GATEWAY_URL`, parsed: `https://host[:port]` and nothing else. The host is lower-cased;
/// `url` is the text the enrollment token carries (docs/specs/WB-008-tasks.md 2.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayUrl {
    pub url: String,
    pub host: String,
    pub port: Option<u16>,
}

impl GatewayUrl {
    /// The host is an IP address, so the listener certificate carries it as an IP SAN, not a DNS SAN.
    pub fn host_is_ip(&self) -> bool {
        self.host.parse::<std::net::Ipv4Addr>().is_ok()
    }
}

/// The 32 bytes of `WB_MASTER_KEY_FILE`. It never prints (`Debug` hides it) and is wiped on drop.
#[derive(Clone, PartialEq, Eq)]
pub struct MasterKey([u8; 32]);

impl MasterKey {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl Drop for MasterKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MasterKey(<redacted>)")
    }
}

/// What `load_master_key` found besides the key.
#[derive(Debug)]
pub struct LoadedMasterKey {
    pub key: MasterKey,
    /// The file is readable by others: `serve` logs one warning (8A-33).
    pub readable_by_others: bool,
}

/// The node channel (docs/specs/WB-008-tasks.md 2.1). `serve` only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeConfig {
    pub gateway_url: GatewayUrl,
    /// The path only. The file is read by `load_master_key` (the check of the mode rule).
    pub master_key_file: PathBuf,
    /// Set by `serve` after `load_master_key` succeeds; `None` before.
    pub master_key: Option<MasterKey>,
    pub grpc_addr: SocketAddr,
    pub heartbeat_ms: u64,
    pub lease_heartbeats: u64,
    pub reconnect_backoff_max_ms: u64,
    pub event_ack_timeout_ms: u64,
    pub max_inflight_events: u64,
    /// Open connections of the node listener from one address (/64 for IPv6).
    pub connections_per_address: u64,
}

impl NodeConfig {
    pub fn from_env(lookup: Lookup<'_>) -> Result<NodeConfig, ConfigError> {
        let gateway_url = parse_gateway_url(&required(lookup, "WB_NODE_GATEWAY_URL")?)?;
        let master_key_file = {
            let v = required(lookup, "WB_MASTER_KEY_FILE")?;
            if !Path::new(&v).is_absolute() {
                return Err(err("WB_MASTER_KEY_FILE", "must be an absolute path"));
            }
            PathBuf::from(v)
        };
        let grpc_addr = match lookup("WB_GRPC_ADDR") {
            // Loopback by default, as `WB_HTTP_ADDR`: a bare start does not listen on the network.
            None => SocketAddr::from(([127, 0, 0, 1], 8443)),
            Some(v) => v.parse().map_err(|_| {
                err(
                    "WB_GRPC_ADDR",
                    "must be a socket address such as 127.0.0.1:8443",
                )
            })?,
        };
        Ok(NodeConfig {
            gateway_url,
            master_key_file,
            master_key: None,
            grpc_addr,
            heartbeat_ms: integer(lookup, "WB_HEARTBEAT_MS", 15_000, 1_000, 60_000)?,
            lease_heartbeats: integer(lookup, "WB_LEASE_HEARTBEATS", 3, 2, 10)?,
            reconnect_backoff_max_ms: integer(
                lookup,
                "WB_RECONNECT_BACKOFF_MAX_MS",
                60_000,
                1_000,
                300_000,
            )?,
            event_ack_timeout_ms: integer(
                lookup,
                "WB_EVENT_ACK_TIMEOUT_MS",
                30_000,
                1_000,
                300_000,
            )?,
            max_inflight_events: integer(lookup, "WB_MAX_INFLIGHT_EVENTS", 5_000, 500, 50_000)?,
            // 256 is the cap of all connections, so it switches the address cap off.
            connections_per_address: integer(
                lookup,
                "WB_NODE_CONNECTIONS_PER_ADDRESS",
                32,
                1,
                256,
            )?,
        })
    }

    /// `heartbeat_ms * lease_heartbeats`.
    pub fn lease_ms(&self) -> u64 {
        self.heartbeat_ms * self.lease_heartbeats
    }

    /// `reconnect_backoff_max_ms + lease_ms` (ADR-0018 point 2).
    pub fn startup_grace_ms(&self) -> u64 {
        self.reconnect_backoff_max_ms + self.lease_ms()
    }

    /// Reads and checks `master_key_file` and keeps the key. Returns whether the file is readable by
    /// others, for the one warning. Called once by `serve`, before any listener binds.
    pub fn load_master_key(&mut self) -> Result<bool, ConfigError> {
        let loaded = load_master_key(&self.master_key_file)?;
        self.master_key = Some(loaded.key);
        Ok(loaded.readable_by_others)
    }
}

/// `https://host[:port]`: no path (not even `/`), query, fragment or user info. The host is a DNS
/// name or an IPv4 address. Hand-written like `parse_public_url`.
fn parse_gateway_url(value: &str) -> Result<GatewayUrl, ConfigError> {
    const VAR: &str = "WB_NODE_GATEWAY_URL";
    let bad = |reason| err(VAR, reason);
    let rest = match value.split_once("://") {
        Some((s, r)) if s.eq_ignore_ascii_case("https") => r,
        _ => return Err(bad("must start with https://")),
    };
    if rest.contains(['/', '?', '#', '@']) {
        return Err(bad("must have no path, query, fragment or user info"));
    }
    let (host, port) = host_and_port(VAR, rest)?;
    let host = host.to_ascii_lowercase();
    let mut url = format!("https://{host}");
    if let Some(p) = port {
        url.push_str(&format!(":{p}"));
    }
    Ok(GatewayUrl { url, host, port })
}

/// Exactly 64 lower-case hex characters and at most one final LF, in a regular file that group and
/// others cannot write. A reason names the variable and the rule, never the path or the content.
pub fn load_master_key(path: &Path) -> Result<LoadedMasterKey, ConfigError> {
    const VAR: &str = "WB_MASTER_KEY_FILE";
    // 64 characters and one LF.
    let (text, mode) = read_secret_file(VAR, path, 65)?;
    let hex = match text.as_slice() {
        [h @ .., b'\n'] if h.len() == 64 => h,
        h if h.len() == 64 => h,
        _ => return Err(err(VAR, "must hold exactly 64 lower-case hex characters")),
    };
    // The bytes live in the wiping type from the first write: `Drop` covers every path, the error
    // returns included. No plain `[u8; 32]` copy exists.
    let mut key = MasterKey([0u8; 32]);
    let (pairs, _) = hex.as_chunks::<2>();
    for (byte, pair) in key.0.iter_mut().zip(pairs) {
        let digit = |c: u8| match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            _ => None,
        };
        match (digit(pair[0]), digit(pair[1])) {
            (Some(hi), Some(lo)) => *byte = hi << 4 | lo,
            _ => {
                return Err(err(VAR, "must hold exactly 64 lower-case hex characters"));
            }
        }
    }
    Ok(LoadedMasterKey {
        key,
        readable_by_others: mode & 0o004 != 0,
    })
}

/// The rules of a file that holds a secret: a regular file that group and others cannot write, read
/// up to one byte over `max` so that the caller sees that there is too much. Returns the bytes, which
/// are wiped on drop, and the mode. A reason names the variable and the rule, never the path.
fn read_secret_file(
    var: &'static str,
    path: &Path,
    max: usize,
) -> Result<(Zeroizing<Vec<u8>>, u32), ConfigError> {
    use std::os::unix::fs::MetadataExt;
    let unusable = || err(var, "must be a readable regular file");
    // `metadata` first: opening a FIFO or a device for reading can block.
    if !std::fs::metadata(path).map_err(|_| unusable())?.is_file() {
        return Err(unusable());
    }
    let file = std::fs::File::open(path).map_err(|_| unusable())?;
    // The checks use the opened handle, so the file that is read is the file that was checked.
    let meta = file.metadata().map_err(|_| unusable())?;
    if !meta.is_file() {
        return Err(unusable());
    }
    let mode = meta.mode();
    if mode & 0o022 != 0 {
        return Err(err(var, "must not be writable by group or others"));
    }
    // Sized once: a reallocation would leave a copy of the secret behind.
    let mut text = Zeroizing::new(Vec::with_capacity(max + 1));
    file.take(max as u64 + 1)
        .read_to_end(&mut text)
        .map_err(|_| unusable())?;
    Ok((text, mode))
}

/// Largest `WB_DATABASE_URL_FILE`.
const MAX_URL_FILE_BYTES: usize = 4096;

/// The database URL and the variable it came from: exactly one of `WB_DATABASE_URL` and
/// `WB_DATABASE_URL_FILE` (WB-008 2.1). A variable that is present counts as set, also when empty.
/// The URL itself is checked by `Db::connect`, the same for both.
fn database_url(lookup: Lookup<'_>) -> Result<(Secret, &'static str), ConfigError> {
    const URL: &str = "WB_DATABASE_URL";
    const FILE: &str = "WB_DATABASE_URL_FILE";
    match (lookup(URL), lookup(FILE)) {
        (None, None) => Err(err(URL, "is required (or WB_DATABASE_URL_FILE)")),
        (Some(_), Some(_)) => Err(err(FILE, "must not be set together with WB_DATABASE_URL")),
        (Some(url), None) if !url.is_empty() => Ok((Secret(url), URL)),
        (Some(_), None) => Err(err(URL, "is required")),
        (None, Some(path)) if !path.is_empty() => Ok((read_url_file(FILE, &path)?, FILE)),
        (None, Some(_)) => Err(err(FILE, "is required")),
    }
}

/// One line of UTF-8 with at most one final LF, not empty, in a file of at most 4096 bytes.
fn read_url_file(var: &'static str, path: &str) -> Result<Secret, ConfigError> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err(err(var, "must be an absolute path"));
    }
    let (bytes, _) = read_secret_file(var, path, MAX_URL_FILE_BYTES)?;
    if bytes.len() > MAX_URL_FILE_BYTES {
        return Err(err(var, "must be at most 4096 bytes"));
    }
    let line = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
    let url = std::str::from_utf8(line)
        .ok()
        .filter(|url| !url.contains(['\n', '\r']))
        .ok_or_else(|| {
            err(
                var,
                "must hold one line of UTF-8 text, with at most one final LF",
            )
        })?;
    if url.is_empty() {
        return Err(err(var, "must not be an empty file"));
    }
    Ok(Secret(url.to_owned()))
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
    let (host, port) = host_and_port(VAR, authority)?;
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

/// `host[:port]` of an authority: a DNS name or IPv4 address, and an optional port of 1 to 65535.
/// The host is returned as written.
fn host_and_port<'a>(
    var: &'static str,
    authority: &'a str,
) -> Result<(&'a str, Option<u16>), ConfigError> {
    let bad = |reason| err(var, reason);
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
    Ok((host, port))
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

    /// The `admin create` path: no node variables are read.
    fn load(map: &HashMap<&'static str, String>) -> Result<Config, ConfigError> {
        Config::from_env(&|k| map.get(k).cloned())
    }

    /// The `serve` path.
    fn load_serve(map: &HashMap<&'static str, String>) -> Result<Config, ConfigError> {
        Config::from_env_for_serve(&|k| map.get(k).cloned())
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
        assert_eq!(c.node, None);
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
    // ---- the node channel (docs/specs/WB-008-tasks.md 2.1) ----

    const GATEWAY: &str = "https://wb.example.com:8443";
    const KEY_HEX: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    fn node_base() -> HashMap<&'static str, String> {
        let mut m = base();
        m.insert("WB_NODE_GATEWAY_URL", GATEWAY.to_owned());
        m.insert(
            "WB_MASTER_KEY_FILE",
            "/run/secrets/wb_master_key".to_owned(),
        );
        m
    }

    fn node_with(var: &'static str, value: &str) -> Result<NodeConfig, ConfigError> {
        let mut m = node_base();
        m.insert(var, value.to_owned());
        load_serve(&m).map(|c| c.node.clone().unwrap())
    }

    /// A scratch directory under the system temp dir, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Scratch {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "wb-config-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }

        /// Writes `content` to a new file of the given mode (set after the write, so the umask of
        /// the test runner does not matter).
        fn file(&self, name: &str, content: &[u8], mode: u32) -> PathBuf {
            use std::os::unix::fs::PermissionsExt;
            let path = self.0.join(name);
            std::fs::write(&path, content).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn node_defaults_apply_when_only_the_two_required_variables_are_set() {
        let n = load_serve(&node_base()).unwrap().node.clone().unwrap();
        assert_eq!(n.gateway_url.url, GATEWAY);
        assert_eq!(n.gateway_url.host, "wb.example.com");
        assert_eq!(n.gateway_url.port, Some(8443));
        assert_eq!(
            n.master_key_file,
            PathBuf::from("/run/secrets/wb_master_key")
        );
        assert_eq!(n.master_key, None);
        assert_eq!(n.grpc_addr, "127.0.0.1:8443".parse().unwrap());
        assert_eq!(n.heartbeat_ms, 15_000);
        assert_eq!(n.lease_heartbeats, 3);
        assert_eq!(n.reconnect_backoff_max_ms, 60_000);
        assert_eq!(n.event_ack_timeout_ms, 30_000);
        assert_eq!(n.max_inflight_events, 5_000);
        assert_eq!(n.connections_per_address, 32);
        assert_eq!(n.lease_ms(), 45_000);
        assert_eq!(n.startup_grace_ms(), 105_000);
    }

    #[test]
    fn every_node_variable_is_read() {
        let mut m = node_base();
        for (k, v) in [
            ("WB_GRPC_ADDR", "0.0.0.0:9443"),
            ("WB_HEARTBEAT_MS", "1000"),
            ("WB_LEASE_HEARTBEATS", "4"),
            ("WB_RECONNECT_BACKOFF_MAX_MS", "4000"),
            ("WB_EVENT_ACK_TIMEOUT_MS", "2000"),
            ("WB_MAX_INFLIGHT_EVENTS", "500"),
            ("WB_NODE_CONNECTIONS_PER_ADDRESS", "256"),
        ] {
            m.insert(k, v.to_owned());
        }
        let n = load_serve(&m).unwrap().node.clone().unwrap();
        assert_eq!(n.grpc_addr, "0.0.0.0:9443".parse().unwrap());
        assert_eq!(
            (
                n.heartbeat_ms,
                n.lease_heartbeats,
                n.reconnect_backoff_max_ms
            ),
            (1_000, 4, 4_000)
        );
        assert_eq!(
            (n.event_ack_timeout_ms, n.max_inflight_events),
            (2_000, 500)
        );
        assert_eq!((n.lease_ms(), n.startup_grace_ms()), (4_000, 8_000));
        assert_eq!(n.connections_per_address, 256);
    }

    /// 8A-01 (configuration half) and the serve-only rule of 2.1.
    #[test]
    fn the_two_node_variables_are_required_by_serve_and_by_nothing_else() {
        for var in ["WB_NODE_GATEWAY_URL", "WB_MASTER_KEY_FILE"] {
            let mut m = node_base();
            m.remove(var);
            assert_eq!(load_serve(&m).unwrap_err().var, var);
            assert!(load(&m).is_ok(), "{var}: admin create does not need it");
            m.insert(var, String::new());
            assert_eq!(load_serve(&m).unwrap_err().var, var);
            assert!(load(&m).is_ok());
        }
        // Not read at all: a bad value of every node variable passes the other path.
        let mut m = base();
        for var in [
            "WB_NODE_GATEWAY_URL",
            "WB_MASTER_KEY_FILE",
            "WB_GRPC_ADDR",
            "WB_HEARTBEAT_MS",
            "WB_LEASE_HEARTBEATS",
            "WB_RECONNECT_BACKOFF_MAX_MS",
            "WB_EVENT_ACK_TIMEOUT_MS",
            "WB_MAX_INFLIGHT_EVENTS",
        ] {
            m.insert(var, "bad value".to_owned());
        }
        assert_eq!(load(&m).unwrap().node, None);
        assert_eq!(load_serve(&m).unwrap_err().var, "WB_NODE_GATEWAY_URL");
    }

    #[test]
    fn gateway_url_accepts_https_host_and_optional_port_only() {
        for (input, url, host, port) in [
            (
                "https://wb.example.com",
                "https://wb.example.com",
                "wb.example.com",
                None,
            ),
            (
                "HTTPS://WB.Example.COM:8443",
                "https://wb.example.com:8443",
                "wb.example.com",
                Some(8443),
            ),
            (
                "https://127.0.0.1:18443",
                "https://127.0.0.1:18443",
                "127.0.0.1",
                Some(18443),
            ),
            (
                "https://localhost:8443",
                "https://localhost:8443",
                "localhost",
                Some(8443),
            ),
            ("https://10.0.0.5", "https://10.0.0.5", "10.0.0.5", None),
        ] {
            let g = parse_gateway_url(input).unwrap_or_else(|e| panic!("{input}: {e}"));
            assert_eq!(
                (g.url.as_str(), g.host.as_str(), g.port),
                (url, host, port),
                "{input}"
            );
        }
        assert!(parse_gateway_url("https://10.0.0.5").unwrap().host_is_ip());
        assert!(
            !parse_gateway_url("https://wb.example.com")
                .unwrap()
                .host_is_ip()
        );
    }

    #[test]
    fn gateway_url_refuses_everything_else_and_names_only_the_variable() {
        for input in [
            "http://wb.example.com",
            "http://127.0.0.1:8443",
            "wb.example.com:8443",
            "ftp://wb.example.com",
            "https://",
            "https://:8443",
            "https://wb.example.com/",
            "https://wb.example.com/app",
            "https://wb.example.com?x=1",
            "https://wb.example.com#zz9fr",
            "https://user:pw@wb.example.com",
            "https://user@wb.example.com",
            "https://wb.example.com:",
            "https://wb.example.com:0",
            "https://wb.example.com:65536",
            "https://wb.example.com:+443",
            "https://[::1]:8443",
            "https://wb example.com",
            "https://wb..example.com",
            "https://-wb.example.com",
            "https://wb.example.com\n",
            "https://wb.example.com\\app",
            "https://wb.example.com\"",
        ] {
            let e = node_with("WB_NODE_GATEWAY_URL", input).unwrap_err();
            assert_eq!(e.var, "WB_NODE_GATEWAY_URL", "{input:?}");
            for part in ["pw", "user:", "@", "wb.example.com", "zz9fr"] {
                assert!(!e.to_string().contains(part), "{input:?}: {e}");
            }
        }
    }

    #[test]
    fn grpc_addr_defaults_to_loopback_and_must_parse() {
        assert_eq!(
            node_with("WB_GRPC_ADDR", "[::1]:8443").unwrap().grpc_addr,
            "[::1]:8443".parse().unwrap()
        );
        for bad in ["", "8443", "localhost:8443", "0.0.0.0", "0.0.0.0:99999"] {
            assert_eq!(
                node_with("WB_GRPC_ADDR", bad).unwrap_err().var,
                "WB_GRPC_ADDR",
                "{bad:?}"
            );
        }
    }

    #[test]
    fn master_key_file_must_be_an_absolute_path() {
        for bad in ["wb_master_key", "./key", "../key", "~/key"] {
            let e = node_with("WB_MASTER_KEY_FILE", bad).unwrap_err();
            assert_eq!(e.var, "WB_MASTER_KEY_FILE", "{bad}");
            assert!(!e.to_string().contains(bad), "{bad}: {e}");
        }
    }

    #[test]
    fn node_integer_ranges() {
        for (var, min, max) in [
            ("WB_HEARTBEAT_MS", 1_000u64, 60_000u64),
            ("WB_LEASE_HEARTBEATS", 2, 10),
            ("WB_RECONNECT_BACKOFF_MAX_MS", 1_000, 300_000),
            ("WB_EVENT_ACK_TIMEOUT_MS", 1_000, 300_000),
            ("WB_MAX_INFLIGHT_EVENTS", 500, 50_000),
            ("WB_NODE_CONNECTIONS_PER_ADDRESS", 1, 256),
        ] {
            let ok = |n: u64| node_with(var, &n.to_string());
            assert!(ok(min).is_ok(), "{var} min");
            assert!(ok(max).is_ok(), "{var} max");
            assert_eq!(ok(min - 1).unwrap_err().var, var, "{var} below");
            assert_eq!(ok(max + 1).unwrap_err().var, var, "{var} above");
            for bad in ["", "-1", "+5", " 5", "5 ", "5.0", "abc"] {
                assert_eq!(node_with(var, bad).unwrap_err().var, var, "{var} {bad:?}");
            }
        }
    }

    #[test]
    fn no_node_error_text_contains_a_value() {
        for (var, bad) in [
            ("WB_NODE_GATEWAY_URL", "http://bad-gateway-value.example"),
            ("WB_MASTER_KEY_FILE", "bad-key-path-value"),
            ("WB_GRPC_ADDR", "bad-grpc-value"),
            ("WB_HEARTBEAT_MS", "bad-heartbeat-value"),
        ] {
            let text = node_with(var, bad).unwrap_err().to_string();
            assert!(text.starts_with(var), "{text}");
            assert!(!text.contains("bad-"), "{var}: {text}");
        }
    }

    fn url_env(url: Option<&str>, file: Option<&str>) -> Result<Config, ConfigError> {
        let mut m = base();
        m.remove("WB_DATABASE_URL");
        if let Some(v) = url {
            m.insert("WB_DATABASE_URL", v.to_owned());
        }
        if let Some(v) = file {
            m.insert("WB_DATABASE_URL_FILE", v.to_owned());
        }
        load(&m)
    }

    /// 8A-37: exactly one of the two variables; a present one counts, also empty.
    #[test]
    fn the_database_url_comes_from_exactly_one_variable() {
        let dir = Scratch::new();
        let path = dir.file("url", format!("{DB}\n").as_bytes(), 0o644);
        let path = path.to_str().unwrap();
        let from_file = url_env(None, Some(path)).unwrap();
        assert_eq!(from_file.database_url.expose(), DB);
        assert_eq!(from_file.database_url_var, "WB_DATABASE_URL_FILE");
        let from_env = url_env(Some(DB), None).unwrap();
        assert_eq!(from_env.database_url_var, "WB_DATABASE_URL");
        for (url, file, want) in [
            (
                None,
                None,
                "WB_DATABASE_URL: is required (or WB_DATABASE_URL_FILE)",
            ),
            (
                Some(DB),
                Some(path),
                "WB_DATABASE_URL_FILE: must not be set together with WB_DATABASE_URL",
            ),
            (
                Some(""),
                Some(""),
                "WB_DATABASE_URL_FILE: must not be set together with WB_DATABASE_URL",
            ),
            (Some(""), None, "WB_DATABASE_URL: is required"),
            (None, Some(""), "WB_DATABASE_URL_FILE: is required"),
        ] {
            let why = url_env(url, file).unwrap_err().to_string();
            assert_eq!(why, want, "{url:?} {}", file.is_some());
        }
    }

    /// 8A-37: each file rule, and no path or content in the error.
    #[test]
    fn a_database_url_file_that_breaks_a_rule_is_refused_without_its_path_or_content() {
        let dir = Scratch::new();
        let refused = |path: &Path, rule: &str| {
            let why = url_env(None, path.to_str()).unwrap_err().to_string();
            assert_eq!(why, format!("WB_DATABASE_URL_FILE: {rule}"));
            assert!(!why.contains("zz9") && !why.contains("s3cret"), "{why}");
        };
        const NOT_A_FILE: &str = "must be a readable regular file";
        const ONE_LINE: &str = "must hold one line of UTF-8 text, with at most one final LF";
        refused(&dir.0.join("no-such-file-zz9"), NOT_A_FILE);
        refused(&dir.0, NOT_A_FILE);
        refused(Path::new("relative-zz9"), "must be an absolute path");
        for mode in [0o620, 0o602, 0o666] {
            refused(
                &dir.file(&format!("zz9-{mode:o}"), DB.as_bytes(), mode),
                "must not be writable by group or others",
            );
        }
        for (name, content, rule) in [
            ("zz9-empty", &b""[..], "must not be an empty file"),
            ("zz9-lf", b"\n", "must not be an empty file"),
            ("zz9-2lf", b"postgres://s3cret\n\n", ONE_LINE),
            ("zz9-crlf", b"postgres://s3cret\r\n", ONE_LINE),
            ("zz9-lines", b"postgres://s3cret\nx", ONE_LINE),
            ("zz9-utf8", b"postgres://s3cret\xff", ONE_LINE),
        ] {
            refused(&dir.file(name, content, 0o600), rule);
        }
        let at_most = "p".repeat(4096);
        let path = dir.file("max", at_most.as_bytes(), 0o400);
        assert_eq!(
            url_env(None, path.to_str()).unwrap().database_url.expose(),
            at_most
        );
        let over = "p".repeat(4097);
        refused(
            &dir.file("zz9-over", over.as_bytes(), 0o600),
            "must be at most 4096 bytes",
        );
    }

    /// 8A-33: the mode rule, case by case.
    #[test]
    fn master_key_file_writable_by_group_or_others_is_refused() {
        let dir = Scratch::new();
        for mode in [0o620, 0o602, 0o660, 0o666, 0o772] {
            let path = dir.file(&format!("k{mode:o}"), KEY_HEX.as_bytes(), mode);
            let e = load_master_key(&path).unwrap_err();
            assert_eq!(e.var, "WB_MASTER_KEY_FILE", "{mode:o}");
            assert_eq!(
                e.to_string(),
                "WB_MASTER_KEY_FILE: must not be writable by group or others",
                "{mode:o}"
            );
            let text = e.to_string();
            assert!(!text.contains(KEY_HEX) && !text.contains(&*path.to_string_lossy()));
        }
    }

    #[test]
    fn master_key_file_readable_by_others_loads_and_reports_it_once() {
        let dir = Scratch::new();
        for (mode, others) in [
            (0o644, true),
            (0o664 & !0o020, true),
            (0o604, true),
            (0o600, false),
            (0o400, false),
            (0o640, false),
            (0o440, false),
        ] {
            let path = dir.file(&format!("k{mode:o}"), KEY_HEX.as_bytes(), mode);
            let loaded = load_master_key(&path).unwrap_or_else(|e| panic!("{mode:o}: {e}"));
            assert_eq!(loaded.readable_by_others, others, "{mode:o}");
            assert_eq!(loaded.key.as_bytes()[0], 0x00);
            assert_eq!(loaded.key.as_bytes()[31], 0xff);
        }
    }

    #[test]
    fn master_key_file_holds_64_lower_case_hex_characters_and_at_most_one_final_lf() {
        let dir = Scratch::new();
        let load = |name: &str, content: &[u8]| load_master_key(&dir.file(name, content, 0o600));
        let with_lf = format!("{KEY_HEX}\n");
        let a = load("a", KEY_HEX.as_bytes()).unwrap();
        let b = load("b", with_lf.as_bytes()).unwrap();
        assert_eq!(a.key, b.key);
        assert_eq!(
            a.key.as_bytes()[..4],
            [0x00, 0x11, 0x22, 0x33],
            "big-endian hex"
        );
        let upper = KEY_HEX.to_uppercase();
        let non_hex = format!("{}g", &KEY_HEX[..63]);
        let crlf = format!("{KEY_HEX}\r\n");
        let two_lf = format!("{KEY_HEX}\n\n");
        let leading_lf = format!("\n{KEY_HEX}");
        let spaced = format!("{KEY_HEX} ");
        let long = format!("{KEY_HEX}00");
        let tail = "x".repeat(10_000);
        let long_file = format!("{KEY_HEX}{tail}");
        for (name, content) in [
            ("empty", String::new()),
            ("short", KEY_HEX[..63].to_owned()),
            ("long", long),
            ("upper", upper),
            ("nonhex", non_hex),
            ("crlf", crlf),
            ("twolf", two_lf),
            ("leadlf", leading_lf),
            ("space", spaced),
            ("huge", long_file),
        ] {
            let e = load(name, content.as_bytes()).unwrap_err();
            assert_eq!(
                e.to_string(),
                "WB_MASTER_KEY_FILE: must hold exactly 64 lower-case hex characters",
                "{name}"
            );
        }
    }

    #[test]
    fn master_key_file_that_is_missing_or_not_a_regular_file_is_refused_without_its_path() {
        let dir = Scratch::new();
        let missing = dir.0.join("no-such-file-zz9");
        for path in [missing, dir.0.clone()] {
            let e = load_master_key(&path).unwrap_err();
            assert_eq!(
                e.to_string(),
                "WB_MASTER_KEY_FILE: must be a readable regular file"
            );
            assert!(!e.to_string().contains("zz9"));
        }
    }

    #[test]
    fn the_master_key_never_prints() {
        let dir = Scratch::new();
        let path = dir.file("k", KEY_HEX.as_bytes(), 0o600);
        let mut n = load_serve(&node_base()).unwrap().node.clone().unwrap();
        n.master_key_file = path;
        assert_eq!(n.load_master_key(), Ok(false));
        for shown in [
            format!("{n:?}"),
            format!("{n:#?}"),
            format!("{:?}", n.master_key),
        ] {
            assert!(shown.contains("redacted"), "{shown}");
            assert!(!shown.contains(KEY_HEX), "{shown}");
            assert!(
                !shown.contains("0x00") && !shown.contains("[0, 17, 34"),
                "{shown}"
            );
        }
    }
}
