//! Execution policy snapshot (C4): the types of `docs/p0/08` section 3, strict parsing, canonical
//! JSON, the content hash and the tier merge of sections 3 and 4. Pure: no IO, no clock, no
//! randomness.
//!
//! Document form. A snapshot is a JSON object with the camelCase fields of 08 section 3 and
//! `schemaVersion = 1`. Every field is required, so a missing field is an error; the one
//! exception is `secretRef`, which may be absent and then reads as `null` (it is always written as
//! `null`). An unknown field at any level is an error, and so is a duplicate key.
//!
//! Hash. `canonical_json` is the hash input: RFC 8785 (JCS) of the document without its top-level
//! `hash` field. `compute_hash` is `"sha256:"` plus the lowercase hex SHA-256 of those bytes.
//! `to_json` is the full document with `hash` included (the form that is stored and sent); it
//! parses back with `from_json` to an equal value. `from_json` does not check the hash, so the
//! caller can tell "malformed" from "hash mismatch": call `hash_matches` after parsing.
//!
//! Numbers. C4 has no floating-point field. Every integer must be at most 2^53 - 1, where JCS
//! (which prints numbers as IEEE 754 doubles) and plain integers still agree; larger values are
//! rejected by `validate`.
//!
//! Timestamps. One fixed form: `YYYY-MM-DDTHH:MM:SS.ffffffZ` (UTC, exactly six fractional digits).
//! Parsing accepts only that exact text, so a value has one spelling and one hash.
use std::collections::BTreeSet;
use std::fmt::{self, Write as _};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use sha2::{Digest, Sha256};
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};
use uuid::Uuid;

use crate::ids::{AgentExecutionId, ExecutionPolicySnapshotId, SecretRefId, UserId};
use crate::values::{CredentialMode, IsolationProfile, str_enum};

pub const SCHEMA_VERSION: u32 = 1;
/// Largest integer that JCS and plain integer text agree on (2^53 - 1).
pub const MAX_SAFE_INT: u64 = (1 << 53) - 1;
/// Upper bound of a snapshot document accepted by `from_json`.
pub const MAX_SNAPSHOT_BYTES: usize = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyError {
    /// Malformed JSON, unknown or duplicate field, wrong type, non-empty `secrets`, bad timestamp.
    Json(String),
    TooLarge,
    UnsupportedSchemaVersion(u32),
    /// A well-typed value that breaks a rule of 08 section 3; names the field.
    Invalid(&'static str),
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(m) => write!(f, "invalid policy snapshot: {m}"),
            Self::TooLarge => f.write_str("policy snapshot too large"),
            Self::UnsupportedSchemaVersion(v) => write!(f, "unsupported schemaVersion {v}"),
            Self::Invalid(field) => write!(f, "invalid policy snapshot field {field}"),
        }
    }
}

impl std::error::Error for PolicyError {}

// ---- timestamp ----------------------------------------------------------------------------

/// UTC instant with microsecond precision (the precision of Postgres `timestamptz`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(OffsetDateTime);

impl Timestamp {
    /// Converts to UTC and truncates below the microsecond. Years outside 0..=9999 are rejected.
    pub fn new(t: OffsetDateTime) -> Result<Self, PolicyError> {
        let utc = t.to_offset(UtcOffset::UTC);
        if !(0..=9999).contains(&utc.year()) {
            return Err(PolicyError::Invalid("timestamp"));
        }
        utc.replace_nanosecond(utc.nanosecond() / 1000 * 1000)
            .map(Self)
            .map_err(|_| PolicyError::Invalid("timestamp"))
    }

    /// Only the fixed form of the module doc is accepted.
    pub fn parse(s: &str) -> Result<Self, PolicyError> {
        let t =
            OffsetDateTime::parse(s, &Rfc3339).map_err(|_| PolicyError::Invalid("timestamp"))?;
        let ts = Self::new(t)?;
        if ts.to_string() == s {
            Ok(ts)
        } else {
            Err(PolicyError::Invalid("timestamp"))
        }
    }

    pub fn as_offset_date_time(&self) -> OffsetDateTime {
        self.0
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let t = &self.0;
        write!(
            f,
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06}Z",
            t.year(),
            u8::from(t.month()),
            t.day(),
            t.hour(),
            t.minute(),
            t.second(),
            t.microsecond()
        )
    }
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(&s).map_err(serde::de::Error::custom)
    }
}

// ---- snapshot -----------------------------------------------------------------------------

str_enum! {
    pub enum PolicyScope {
        Org => "org",
        Workspace => "workspace",
        Project => "project",
        Agent => "agent",
        Task => "task",
    }
}

str_enum! {
    pub enum Provider {
        Anthropic => "anthropic",
        Openai => "openai",
    }
}

str_enum! {
    /// `filesystem.workspace`: always `rw` (08 section 3).
    pub enum WorkspaceAccess {
        Rw => "rw",
    }
}

str_enum! {
    pub enum RepoAgentConfig {
        Ignore => "ignore",
        Allow => "allow",
    }
}

str_enum! {
    pub enum ShellMode {
        Deny => "deny",
        Allowlist => "allowlist",
        Approval => "approval",
    }
}

/// `secrets` of P0: always the empty array (08 section 3, SR-04). A non-empty array does not parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NoSecrets;

impl Serialize for NoSecrets {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(std::iter::empty::<()>())
    }
}

impl<'de> Deserialize<'de> for NoSecrets {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let items = Vec::<serde::de::IgnoredAny>::deserialize(deserializer)?;
        if items.is_empty() {
            Ok(Self)
        } else {
            Err(serde::de::Error::custom("secrets must be empty in P0"))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicySource {
    pub scope: PolicyScope,
    /// Id of a row of the scope's table; the table depends on `scope`, so the type is a plain UUID.
    pub id: Uuid,
    pub version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Credential {
    pub mode: CredentialMode,
    pub provider: Provider,
    /// Only with `api-key`.
    pub secret_ref: Option<SecretRefId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Filesystem {
    pub workspace: WorkspaceAccess,
    pub read_only: Vec<String>,
    pub deny: Vec<String>,
    pub repo_agent_config: RepoAgentConfig,
}

/// `host` is an exact host name or `*.` plus a domain.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NetworkAllow {
    pub host: String,
    pub ports: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Network {
    pub allow: Vec<NetworkAllow>,
    pub allow_ip_literals: bool,
    pub allow_private_ranges: bool,
    pub allow_plain_http: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Shell {
    pub mode: ShellMode,
    /// Exact argv lists.
    pub allow: Vec<Vec<String>>,
    pub approval_timeout_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Tools {
    pub allow: Vec<String>,
    pub deny: Vec<String>,
    pub mcp_servers: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Subagents {
    pub allowed: bool,
    pub max_depth: u32,
}

/// Generates `Limits` (the snapshot, `u64` each), `LimitsLayer` (`Option<u64>` each) and the
/// checks and merge over them, from one field list.
macro_rules! limits {
    ($($field:ident),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        pub struct Limits { $(pub $field: u64),+ }

        /// A tier's numeric limits; `None` = the tier sets no limit. Also the merged result.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
        pub struct LimitsLayer { $(pub $field: Option<u64>),+ }

        impl Limits {
            fn check(&self) -> Result<(), PolicyError> {
                $( safe_int(self.$field, concat!("limits.", stringify!($field)))?; )+
                Ok(())
            }
        }

        fn merge_limits(layers: &[PolicyLayer]) -> LimitsLayer {
            LimitsLayer { $($field: min_of(layers.iter().map(|l| l.limits.$field))),+ }
        }
    };
}

limits!(
    wall_clock_seconds,
    tool_call_timeout_seconds,
    memory_mb,
    max_processes,
    cpu_cores,
    max_file_bytes,
    max_event_bytes,
    max_events,
    max_artifact_bytes,
    max_policy_denials,
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicySnapshot {
    pub schema_version: u32,
    pub id: ExecutionPolicySnapshotId,
    pub agent_execution_id: AgentExecutionId,
    pub created_at: Timestamp,
    /// `"sha256:"` + 64 lowercase hex; see `compute_hash`.
    pub hash: String,
    pub sources: Vec<PolicySource>,
    pub submitter_user_id: UserId,
    pub isolation: IsolationProfile,
    pub credential: Credential,
    pub filesystem: Filesystem,
    pub network: Network,
    pub shell: Shell,
    pub tools: Tools,
    pub secrets: NoSecrets,
    pub subagents: Subagents,
    pub limits: Limits,
}

impl PolicySnapshot {
    /// Strict parse plus `validate`. Does not check `hash` against the content.
    pub fn from_json(bytes: &[u8]) -> Result<Self, PolicyError> {
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(PolicyError::TooLarge);
        }
        let snapshot: Self =
            serde_json::from_slice(bytes).map_err(|e| PolicyError::Json(e.to_string()))?;
        snapshot.validate()?;
        Ok(snapshot)
    }

    /// Rules of 08 section 3 that the types alone do not state. Run by `from_json`, and again by
    /// `Command::new` for a snapshot that was built in code.
    pub fn validate(&self) -> Result<(), PolicyError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(PolicyError::UnsupportedSchemaVersion(self.schema_version));
        }
        let hex = self.hash.strip_prefix("sha256:").unwrap_or("");
        if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(PolicyError::Invalid("hash"));
        }
        let fs = &self.filesystem;
        if !fs.read_only.iter().all(|p| is_safe_abs_path(p)) {
            return Err(PolicyError::Invalid("filesystem.readOnly"));
        }
        if !fs.deny.iter().all(|p| is_safe_abs_path(p)) {
            return Err(PolicyError::Invalid("filesystem.deny"));
        }
        if !self.network.allow.iter().all(|a| {
            is_valid_host(&a.host) && !a.ports.is_empty() && a.ports.iter().all(|p| *p != 0)
        }) {
            return Err(PolicyError::Invalid("network.allow"));
        }
        if !self
            .shell
            .allow
            .iter()
            .all(|argv| !argv.is_empty() && argv.iter().all(|a| !a.is_empty()))
        {
            return Err(PolicyError::Invalid("shell.allow"));
        }
        safe_int(
            self.shell.approval_timeout_seconds,
            "shell.approvalTimeoutSeconds",
        )?;
        let t = &self.tools;
        if !t.allow.iter().all(|n| is_valid_tool_name(n)) {
            return Err(PolicyError::Invalid("tools.allow"));
        }
        if !t.deny.iter().all(|n| is_valid_tool_name(n)) {
            return Err(PolicyError::Invalid("tools.deny"));
        }
        if !t.mcp_servers.iter().all(|n| is_valid_tool_name(n)) {
            return Err(PolicyError::Invalid("tools.mcpServers"));
        }
        // `secretRef` is the settings key, and only for `api-key` (08 section 3).
        let has_ref = self.credential.secret_ref.is_some();
        if has_ref != (self.credential.mode == CredentialMode::ApiKey) {
            return Err(PolicyError::Invalid("credential.secretRef"));
        }
        // `repoAgentConfig = allow` forces `process` (08 section 4).
        if fs.repo_agent_config == RepoAgentConfig::Allow
            && self.isolation != IsolationProfile::Process
        {
            return Err(PolicyError::Invalid("filesystem.repoAgentConfig"));
        }
        self.limits.check()
    }

    /// RFC 8785 (JCS) of the document without its top-level `hash`. Keys are sorted here, by
    /// UTF-16 code units, and never rely on `serde_json::Map` order (`preserve_order`).
    pub fn canonical_json(&self) -> Vec<u8> {
        let mut value = self.to_value();
        if let Value::Object(map) = &mut value {
            map.remove("hash");
        }
        let mut out = String::new();
        write_canonical(&value, &mut out);
        out.into_bytes()
    }

    /// The full document, `hash` included, in canonical form.
    pub fn to_json(&self) -> Vec<u8> {
        let mut out = String::new();
        write_canonical(&self.to_value(), &mut out);
        out.into_bytes()
    }

    /// `"sha256:"` + lowercase hex of SHA-256(`canonical_json`).
    pub fn compute_hash(&self) -> String {
        let digest = Sha256::digest(self.canonical_json());
        let mut out = String::from("sha256:");
        for byte in digest.iter() {
            let _ = write!(out, "{byte:02x}");
        }
        out
    }

    /// True when the stored `hash` equals the hash of the content. The daemon checks this before
    /// it uses a snapshot (08 section 3).
    pub fn hash_matches(&self) -> bool {
        self.hash == self.compute_hash()
    }

    /// Replaces `hash` with `compute_hash()`.
    pub fn sealed(mut self) -> Self {
        self.hash = self.compute_hash();
        self
    }

    fn to_value(&self) -> Value {
        // Cannot fail: every key is a string and every value is plain data.
        serde_json::to_value(self).expect("policy snapshot serialises")
    }
}

fn safe_int(n: u64, field: &'static str) -> Result<(), PolicyError> {
    if n <= MAX_SAFE_INT {
        Ok(())
    } else {
        Err(PolicyError::Invalid(field))
    }
}

/// Absolute (`/`-rooted), no `..` segment, at most 4096 bytes, and none of: a control character
/// (U+0000 to U+001F, U+007F, U+0080 to U+009F), `"`, `\` (the SBPL string escape, 08 section 6.2),
/// or a bidi or direction mark (U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069). Also used for
/// `WorkspaceDescriptor.repoPath`.
/// ponytail: POSIX paths only; a Windows drive path is rejected. Widen when a Windows `process`
/// profile exists (08 section 6.3). A real directory named with `"` or `\` cannot be listed:
/// fail closed; loosening later is additive.
pub(crate) fn is_safe_abs_path(p: &str) -> bool {
    p.starts_with('/')
        && p.len() <= 4096
        && !p.split('/').any(|s| s == "..")
        && !p.chars().any(|c| {
            c.is_control()
                || matches!(c, '"' | '\\' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
}

/// `^[a-z][a-z0-9_-]*(\.[a-z0-9_-]+)*$`, at most 128 bytes (D28): the closed lowercase dotted
/// vocabulary of 03 section 3.3, for `tools.allow`, `tools.deny` and `tools.mcpServers`.
fn is_valid_tool_name(n: &str) -> bool {
    let mut segments = n.split('.');
    let first = segments.next().unwrap_or("");
    n.len() <= 128
        && first.starts_with(|c: char| c.is_ascii_lowercase())
        && std::iter::once(first).chain(segments).all(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
        })
}

/// A DNS name, optionally with a leading `*.`; lowercase letters, digits, hyphen, dots.
fn is_valid_host(host: &str) -> bool {
    let name = host.strip_prefix("*.").unwrap_or(host);
    name.len() <= 253
        && name.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        // C4 has integers only (see the module doc), so decimal text is the JCS form.
        Value::Number(n) => {
            let _ = write!(out, "{n}");
        }
        Value::String(s) => write_canonical_str(s, out),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical_str(key, out);
                out.push(':');
                write_canonical(&map[key.as_str()], out);
            }
            out.push('}');
        }
    }
}

/// JCS string: only `"`, `\` and control characters are escaped; everything else is literal UTF-8.
fn write_canonical_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

// ---- merge --------------------------------------------------------------------------------

/// The rule fields of one tier (organization, workspace, project, agent, task). `None` = this tier
/// does not constrain the field. The rule fields are those of 08 section 3 that the four merge
/// rules act on; `isolation` and `credential` are decided at freeze time (08 section 4), not merged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PolicyLayer {
    pub read_only: Option<Vec<String>>,
    pub deny_paths: Option<Vec<String>>,
    pub repo_agent_config: Option<RepoAgentConfig>,
    pub network_allow: Option<Vec<NetworkAllow>>,
    pub allow_ip_literals: Option<bool>,
    pub allow_private_ranges: Option<bool>,
    pub allow_plain_http: Option<bool>,
    pub shell_mode: Option<ShellMode>,
    pub shell_allow: Option<Vec<Vec<String>>>,
    pub approval_timeout_seconds: Option<u64>,
    pub tools_allow: Option<Vec<String>>,
    pub tools_deny: Option<Vec<String>>,
    pub mcp_servers: Option<Vec<String>>,
    pub subagents_allowed: Option<bool>,
    pub subagents_max_depth: Option<u32>,
    pub limits: LimitsLayer,
}

/// Result of `merge`. Lists are sorted sets, so the order of the layers never changes the output.
/// `None` = no tier set the field: the caller then applies the baseline default of 08 section 3,
/// and for an allow list that default is "nothing allowed", never "everything".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PolicyRules {
    pub read_only: Option<BTreeSet<String>>,
    pub deny_paths: BTreeSet<String>,
    pub repo_agent_config: Option<RepoAgentConfig>,
    pub network_allow: Option<BTreeSet<NetworkAllow>>,
    pub allow_ip_literals: Option<bool>,
    pub allow_private_ranges: Option<bool>,
    pub allow_plain_http: Option<bool>,
    pub shell_mode: Option<ShellMode>,
    pub shell_allow: Option<BTreeSet<Vec<String>>>,
    pub approval_timeout_seconds: Option<u64>,
    pub tools_allow: Option<BTreeSet<String>>,
    pub tools_deny: BTreeSet<String>,
    pub mcp_servers: Option<BTreeSet<String>>,
    pub subagents_allowed: Option<bool>,
    pub subagents_max_depth: Option<u32>,
    pub limits: LimitsLayer,
}

/// The rules of 08 sections 3 and 4:
/// - allow lists intersect over the tiers that set them (exact element match);
/// - deny lists union;
/// - numeric limits take the minimum;
/// - a boolean that loosens is `Some(true)` only when every tier that sets it says `true`.
///
/// Two fields have no stated rule and take the most restrictive value: `shell.mode` is
/// `deny` over `allowlist` over `approval` (an allowlist refuses what an approval would ask a human
/// about), and `repoAgentConfig` is `allow` only when every tier that sets it says `allow`.
///
/// ponytail: allow-list intersection is exact match, so `*.example.com` and `a.example.com` do not
/// intersect to `a.example.com`; the result is narrower, never wider. Add wildcard-aware narrowing
/// if a real tier layout needs it.
pub fn merge(layers: &[PolicyLayer]) -> PolicyRules {
    let normalised_network: Vec<_> = layers
        .iter()
        .map(|l| normalise_ports(&l.network_allow))
        .collect();
    PolicyRules {
        read_only: intersect(layers.iter().map(|l| &l.read_only)),
        deny_paths: union(layers.iter().map(|l| &l.deny_paths)),
        repo_agent_config: all_true(
            layers
                .iter()
                .map(|l| l.repo_agent_config.map(|c| c == RepoAgentConfig::Allow)),
        )
        .map(|allow| {
            if allow {
                RepoAgentConfig::Allow
            } else {
                RepoAgentConfig::Ignore
            }
        }),
        // D42: ports are a set, so `[443, 8443]` and `[8443, 443]` are the same entry.
        network_allow: intersect(normalised_network.iter()),
        allow_ip_literals: all_true(layers.iter().map(|l| l.allow_ip_literals)),
        allow_private_ranges: all_true(layers.iter().map(|l| l.allow_private_ranges)),
        allow_plain_http: all_true(layers.iter().map(|l| l.allow_plain_http)),
        shell_mode: layers
            .iter()
            .filter_map(|l| l.shell_mode)
            .max_by_key(|m| match m {
                ShellMode::Deny => 2,
                ShellMode::Allowlist => 1,
                ShellMode::Approval => 0,
            }),
        shell_allow: intersect(layers.iter().map(|l| &l.shell_allow)),
        approval_timeout_seconds: min_of(layers.iter().map(|l| l.approval_timeout_seconds)),
        tools_allow: intersect(layers.iter().map(|l| &l.tools_allow)),
        tools_deny: union(layers.iter().map(|l| &l.tools_deny)),
        mcp_servers: intersect(layers.iter().map(|l| &l.mcp_servers)),
        subagents_allowed: all_true(layers.iter().map(|l| l.subagents_allowed)),
        subagents_max_depth: min_of(layers.iter().map(|l| l.subagents_max_depth)),
        limits: merge_limits(layers),
    }
}

fn normalise_ports(list: &Option<Vec<NetworkAllow>>) -> Option<Vec<NetworkAllow>> {
    list.as_ref().map(|v| {
        v.iter()
            .map(|a| {
                let mut ports = a.ports.clone();
                ports.sort_unstable();
                ports.dedup();
                NetworkAllow {
                    host: a.host.clone(),
                    ports,
                }
            })
            .collect()
    })
}

/// Intersection of the lists that are set; `None` when no tier sets one.
fn intersect<'a, T: Ord + Clone + 'a>(
    lists: impl Iterator<Item = &'a Option<Vec<T>>>,
) -> Option<BTreeSet<T>> {
    lists.flatten().fold(None, |acc, list| {
        let set: BTreeSet<T> = list.iter().cloned().collect();
        Some(match acc {
            None => set,
            Some(prev) => prev.intersection(&set).cloned().collect(),
        })
    })
}

fn union<'a, T: Ord + Clone + 'a>(lists: impl Iterator<Item = &'a Option<Vec<T>>>) -> BTreeSet<T> {
    lists.flatten().flatten().cloned().collect()
}

fn min_of<T: Ord>(values: impl Iterator<Item = Option<T>>) -> Option<T> {
    values.flatten().min()
}

fn all_true(values: impl Iterator<Item = Option<bool>>) -> Option<bool> {
    values.flatten().reduce(|a, b| a && b)
}

#[cfg(test)]
pub(crate) mod fixtures {
    /// Sets every field of 08 section 3, keys deliberately out of canonical order, with a non-ASCII
    /// character in a path (D28 rejects a quote in a path; quote escaping is covered by
    /// `canonical_escapes_per_jcs`). `hash` is the one computed independently
    /// (Python `json.dumps(sort_keys=True, separators=(",", ":"), ensure_ascii=False)` of the
    /// document without `hash`, then SHA-256): it is the A-25 test vector.
    pub const SNAPSHOT_JSON: &str = r#"{
  "schemaVersion": 1,
  "id": "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a01",
  "agentExecutionId": "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a02",
  "createdAt": "2026-12-15T08:30:00.123456Z",
  "hash": "sha256:934abfce66eff7e32ef49c60ae4c108d0ce38c090b2c34f45d3ae551b66a0759",
  "sources": [
    {"scope": "org", "id": "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a03", "version": 3},
    {"scope": "project", "id": "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a04", "version": 1}
  ],
  "submitterUserId": "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a05",
  "isolation": "process",
  "credential": {"mode": "api-key", "provider": "anthropic", "secretRef": "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a06"},
  "filesystem": {"workspace": "rw", "readOnly": ["/usr/share/dict"], "deny": ["/home/u/.ssh", "/tmp/\u00fcq"], "repoAgentConfig": "allow"},
  "network": {
    "allow": [{"host": "api.anthropic.com", "ports": [443]}, {"host": "*.example.com", "ports": [443, 8443]}],
    "allowIpLiterals": false, "allowPrivateRanges": false, "allowPlainHttp": false
  },
  "shell": {"mode": "allowlist", "allow": [["git", "status"], ["ls", "-la"]], "approvalTimeoutSeconds": 900},
  "tools": {"allow": ["fs.read", "shell.exec"], "deny": ["agent.delegate"], "mcpServers": ["platform-docs"]},
  "secrets": [],
  "subagents": {"allowed": true, "maxDepth": 1},
  "limits": {
    "wallClockSeconds": 3600, "toolCallTimeoutSeconds": 300, "memoryMb": 4096, "maxProcesses": 256,
    "cpuCores": 2, "maxFileBytes": 1073741824, "maxEventBytes": 52428800, "maxEvents": 100000,
    "maxArtifactBytes": 1073741824, "maxPolicyDenials": 20
  }
}"#;

    pub const VECTOR_HASH: &str =
        "sha256:934abfce66eff7e32ef49c60ae4c108d0ce38c090b2c34f45d3ae551b66a0759";
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    fn fixture() -> PolicySnapshot {
        PolicySnapshot::from_json(SNAPSHOT_JSON.as_bytes()).unwrap()
    }

    /// The fixture as a JSON value, edited by `f`, then fed to `from_json`.
    fn parse_edited(f: impl FnOnce(&mut Value)) -> Result<PolicySnapshot, PolicyError> {
        let mut v: Value = serde_json::from_str(SNAPSHOT_JSON).unwrap();
        f(&mut v);
        PolicySnapshot::from_json(v.to_string().as_bytes())
    }

    // ---- A-24: round trip

    #[test]
    fn fixture_round_trips_through_the_stored_form() {
        let s = fixture();
        assert_eq!(PolicySnapshot::from_json(&s.to_json()).unwrap(), s);
        // the canonical form has no `hash`, so it is not a complete document
        assert!(PolicySnapshot::from_json(&s.canonical_json()).is_err());
        assert!(
            !String::from_utf8(s.canonical_json())
                .unwrap()
                .contains("\"hash\"")
        );
        assert!(String::from_utf8(s.to_json()).unwrap().contains("\"hash\""));
    }

    // ---- A-25: vector, and the hash input

    #[test]
    fn hash_equals_the_independent_vector() {
        let s = fixture();
        assert_eq!(s.compute_hash(), VECTOR_HASH);
        assert!(s.hash_matches());
    }

    #[test]
    fn canonical_json_is_sorted_compact_and_literal_utf8() {
        let text = String::from_utf8(fixture().canonical_json()).unwrap();
        assert!(text.starts_with(r#"{"agentExecutionId":"#));
        assert!(text.contains(r#""deny":["/home/u/.ssh","/tmp/üq"]"#));
        assert!(text.contains(r#""secrets":[]"#));
        assert!(!text.contains(' ') && !text.contains('\n'));
    }

    #[test]
    fn changing_any_field_but_hash_changes_the_hash() {
        let base = fixture();
        let hash = base.compute_hash();
        let mut cases: Vec<(&str, PolicySnapshot)> = Vec::new();
        macro_rules! case {
            ($name:literal, |$s:ident| $edit:expr) => {{
                let mut $s = base.clone();
                $edit;
                cases.push(($name, $s));
            }};
        }
        case!("id", |s| s.id =
            ExecutionPolicySnapshotId::from_uuid(Uuid::from_u128(9)));
        case!("agentExecutionId", |s| s.agent_execution_id =
            AgentExecutionId::from_uuid(Uuid::from_u128(9)));
        case!("createdAt", |s| s.created_at =
            Timestamp::parse("2026-12-15T08:30:00.123457Z").unwrap());
        case!("sources", |s| s.sources[0].version += 1);
        case!("submitter", |s| s.submitter_user_id =
            UserId::from_uuid(Uuid::from_u128(9)));
        case!("isolation", |s| {
            s.isolation = IsolationProfile::Container;
            s.filesystem.repo_agent_config = RepoAgentConfig::Ignore;
        });
        case!("credential.provider", |s| s.credential.provider =
            Provider::Openai);
        case!("credential.secretRef", |s| s.credential.secret_ref =
            Some(SecretRefId::from_uuid(Uuid::from_u128(9))));
        case!("filesystem.readOnly", |s| s
            .filesystem
            .read_only
            .push("/x".into()));
        case!("filesystem.deny", |s| s.filesystem.deny.push("/x".into()));
        case!("filesystem.repoAgentConfig", |s| s
            .filesystem
            .repo_agent_config =
            RepoAgentConfig::Ignore);
        case!("network.allow", |s| s.network.allow[0].ports.push(80));
        case!("network.allowIpLiterals", |s| s.network.allow_ip_literals =
            true);
        case!("network.allowPrivateRanges", |s| s
            .network
            .allow_private_ranges =
            true);
        case!("network.allowPlainHttp", |s| s.network.allow_plain_http =
            true);
        case!("shell.mode", |s| s.shell.mode = ShellMode::Deny);
        case!("shell.allow", |s| s.shell.allow.push(vec!["pwd".into()]));
        case!("shell.approvalTimeoutSeconds", |s| s
            .shell
            .approval_timeout_seconds +=
            1);
        case!("tools.allow", |s| s.tools.allow.push("fs.write".into()));
        case!("tools.deny", |s| s.tools.deny.push("fs.write".into()));
        case!("tools.mcpServers", |s| s.tools.mcp_servers.clear());
        case!("subagents.allowed", |s| s.subagents.allowed = false);
        case!("subagents.maxDepth", |s| s.subagents.max_depth += 1);
        case!("limits.wallClockSeconds", |s| s
            .limits
            .wall_clock_seconds += 1);
        case!("limits.toolCallTimeoutSeconds", |s| s
            .limits
            .tool_call_timeout_seconds +=
            1);
        case!("limits.memoryMb", |s| s.limits.memory_mb += 1);
        case!("limits.maxProcesses", |s| s.limits.max_processes += 1);
        case!("limits.cpuCores", |s| s.limits.cpu_cores += 1);
        case!("limits.maxFileBytes", |s| s.limits.max_file_bytes += 1);
        case!("limits.maxEventBytes", |s| s.limits.max_event_bytes += 1);
        case!("limits.maxEvents", |s| s.limits.max_events += 1);
        case!("limits.maxArtifactBytes", |s| s
            .limits
            .max_artifact_bytes += 1);
        case!("limits.maxPolicyDenials", |s| s
            .limits
            .max_policy_denials += 1);
        for (name, changed) in cases {
            assert_ne!(changed.compute_hash(), hash, "{name}");
            assert!(!changed.hash_matches(), "{name}: stale hash must not match");
        }
    }

    #[test]
    fn hash_field_is_excluded_from_the_hash_input() {
        let mut s = fixture();
        s.hash = format!("sha256:{}", "0".repeat(64));
        assert_eq!(s.compute_hash(), VECTOR_HASH);
        assert!(!s.hash_matches());
        assert!(s.sealed().hash_matches());
    }

    #[test]
    fn hash_ignores_input_key_order_and_whitespace() {
        let a = fixture();
        let reordered =
            serde_json::to_string(&serde_json::from_str::<Value>(SNAPSHOT_JSON).unwrap()).unwrap();
        assert_eq!(
            PolicySnapshot::from_json(reordered.as_bytes())
                .unwrap()
                .compute_hash(),
            a.compute_hash()
        );
    }

    // ---- canonical writer

    #[test]
    fn canonical_sorts_keys_by_utf16_code_units() {
        // U+10000 is the surrogate pair D800 DC00 in UTF-16, so it sorts before U+E000 even though
        // its code point is larger.
        let v: Value =
            serde_json::from_str("{\"\u{e000}\":1,\"\u{10000}\":2,\"b\":3,\"B\":4}").unwrap();
        let mut out = String::new();
        write_canonical(&v, &mut out);
        assert_eq!(out, "{\"B\":4,\"b\":3,\"\u{10000}\":2,\"\u{e000}\":1}");
    }

    #[test]
    fn canonical_escapes_per_jcs() {
        let mut out = String::new();
        write_canonical_str(
            "a\"b\\c\u{8}\t\n\u{c}\r\u{1}\u{1f}/\u{7f}é\u{10000}",
            &mut out,
        );
        assert_eq!(
            out,
            "\"a\\\"b\\\\c\\b\\t\\n\\f\\r\\u0001\\u001f/\u{7f}é\u{10000}\""
        );
    }

    // ---- from_json refusals

    #[test]
    fn refuses_unknown_fields_at_every_level() {
        for path in [
            "",
            "/credential",
            "/filesystem",
            "/network",
            "/network/allow/0",
            "/shell",
            "/tools",
            "/subagents",
            "/limits",
            "/sources/0",
        ] {
            let r = parse_edited(|v| {
                let target = if path.is_empty() {
                    &mut *v
                } else {
                    v.pointer_mut(path).unwrap()
                };
                target
                    .as_object_mut()
                    .unwrap()
                    .insert("extra".into(), Value::Bool(true));
            });
            assert!(matches!(r, Err(PolicyError::Json(_))), "{path:?}: {r:?}");
        }
    }

    #[test]
    fn refuses_a_missing_field_and_a_missing_hash() {
        for key in ["hash", "limits", "secrets", "isolation", "createdAt"] {
            let r = parse_edited(|v| {
                v.as_object_mut().unwrap().remove(key);
            });
            assert!(matches!(r, Err(PolicyError::Json(_))), "{key}: {r:?}");
        }
        let r = parse_edited(|v| {
            v.pointer_mut("/limits")
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove("maxEvents");
        });
        assert!(r.is_err());
    }

    #[test]
    fn secret_ref_may_be_absent_and_reads_as_null() {
        let r = parse_edited(|v| {
            v["credential"] = serde_json::json!({"mode": "cli-login", "provider": "anthropic"});
        })
        .unwrap();
        assert_eq!(r.credential.secret_ref, None);
        assert!(
            String::from_utf8(r.canonical_json())
                .unwrap()
                .contains(r#""secretRef":null"#)
        );
    }

    #[test]
    fn refuses_non_empty_secrets_and_other_shapes() {
        for bad in [
            serde_json::json!([{"ref": "x"}]),
            serde_json::json!([1]),
            serde_json::json!(null),
            serde_json::json!({}),
        ] {
            let r = parse_edited(|v| v["secrets"] = bad.clone());
            assert!(matches!(r, Err(PolicyError::Json(_))), "{bad}");
        }
    }

    #[test]
    fn refuses_duplicate_keys() {
        let dup = SNAPSHOT_JSON.replacen(
            "\"schemaVersion\": 1,",
            "\"schemaVersion\": 1, \"schemaVersion\": 1,",
            1,
        );
        assert!(matches!(
            PolicySnapshot::from_json(dup.as_bytes()),
            Err(PolicyError::Json(_))
        ));
    }

    #[test]
    fn refuses_trailing_bytes_garbage_and_oversize() {
        assert!(PolicySnapshot::from_json(format!("{SNAPSHOT_JSON} x").as_bytes()).is_err());
        assert!(PolicySnapshot::from_json(b"").is_err());
        assert!(PolicySnapshot::from_json(b"[]").is_err());
        let big = vec![b' '; MAX_SNAPSHOT_BYTES + 1];
        assert_eq!(PolicySnapshot::from_json(&big), Err(PolicyError::TooLarge));
    }

    #[test]
    fn refuses_other_schema_versions() {
        for n in [0, 2] {
            let r = parse_edited(|v| v["schemaVersion"] = n.into());
            assert_eq!(r, Err(PolicyError::UnsupportedSchemaVersion(n)));
        }
    }

    #[test]
    fn refuses_bad_enum_values_and_workspace() {
        for (ptr, val) in [
            ("/isolation", "vm"),
            ("/credential/mode", "token"),
            ("/credential/provider", "google"),
            ("/filesystem/workspace", "ro"),
            ("/filesystem/repoAgentConfig", "merge"),
            ("/shell/mode", "any"),
            ("/sources/0/scope", "team"),
        ] {
            assert!(
                parse_edited(|v| *v.pointer_mut(ptr).unwrap() = val.into()).is_err(),
                "{ptr}"
            );
        }
    }

    #[test]
    fn refuses_malformed_hash() {
        for bad in [
            "",
            "sha256:",
            "sha256:ABCDEF",
            "md5:fb8f8899f336446110c450da15b92170453f88156447717e5884c9e43158ff56",
            // uppercase
            "sha256:FB8F8899F336446110C450DA15B92170453F88156447717E5884C9E43158FF56",
            // 63 characters
            "sha256:b8f8899f336446110c450da15b92170453f88156447717e5884c9e43158ff56",
        ] {
            let r = parse_edited(|v| v["hash"] = bad.into());
            assert_eq!(r, Err(PolicyError::Invalid("hash")), "{bad:?}");
        }
    }

    #[test]
    fn a_wrong_but_well_formed_hash_parses_and_is_caught_by_hash_matches() {
        let s = parse_edited(|v| v["hash"] = format!("sha256:{}", "a".repeat(64)).into()).unwrap();
        assert!(!s.hash_matches());
    }

    #[test]
    fn refuses_unsafe_paths() {
        for bad in ["relative/x", "", "/a/../b", "/a/..", "/a\u{0}b", "C:\\x"] {
            for field in ["readOnly", "deny"] {
                let r = parse_edited(|v| v["filesystem"][field] = serde_json::json!([bad]));
                assert!(matches!(r, Err(PolicyError::Invalid(_))), "{field} {bad:?}");
            }
        }
        // a dot-dot inside a name is not a segment
        assert!(
            parse_edited(|v| v["filesystem"]["deny"] = serde_json::json!(["/a/..b", "/"])).is_ok()
        );
    }

    /// Like `parse_edited`, but first replaces the A-25 deny path (`/tmp/ü"q`, which D28 now
    /// refuses; Q-11 rewrites the fixture) so that only the edit under test can fail.
    fn parse_edited_clean(f: impl FnOnce(&mut Value)) -> Result<PolicySnapshot, PolicyError> {
        parse_edited(|v| {
            v["filesystem"]["deny"][1] = "/tmp/x".into();
            f(v)
        })
    }

    #[test]
    fn d28_refuses_unsafe_path_characters() {
        let bad = [
            "/x\"",
            "/x\\y",
            "/x\ny",
            "/x\ry",
            "/x\u{1}y",
            "/x\u{1f}y",
            "/x\u{7f}y",
            "/x\u{80}y",
            "/x\u{9f}y",
            "/x\u{200e}y",
            "/x\u{200f}y",
            "/x\u{202a}y",
            "/x\u{202e}y",
            "/x\u{2066}y",
            "/x\u{2069}y",
            "/x\")\n(allow file-write* (subpath \"/",
        ];
        for p in bad {
            assert!(!is_safe_abs_path(p), "{p:?}");
            for field in ["readOnly", "deny"] {
                let r = parse_edited_clean(|v| v["filesystem"][field] = serde_json::json!([p]));
                assert_eq!(
                    r,
                    Err(PolicyError::Invalid(if field == "readOnly" {
                        "filesystem.readOnly"
                    } else {
                        "filesystem.deny"
                    })),
                    "{field} {p:?}"
                );
            }
        }
        // neighbours of the rejected ranges, and plain non-ASCII, stay accepted
        for ok in [
            "/tmp/\u{fc}q",
            "/x\u{a0}y",
            "/x\u{200d}y",
            "/x\u{202f}y",
            "/x\u{2065}y",
            "/x\u{206a}y",
            "/a b/(c)",
        ] {
            assert!(is_safe_abs_path(ok), "{ok:?}");
        }
    }

    #[test]
    fn d28_refuses_malformed_tool_and_mcp_names() {
        for bad in [
            "",
            "Fs.read",
            "1fs",
            "-fs",
            "_fs",
            ".fs",
            "fs.",
            "fs..read",
            "fs read",
            "fs\nread",
            "fs.read\u{202e}",
            "fs/read",
            "fs.Read",
            "\u{fc}fs",
        ] {
            assert!(!is_valid_tool_name(bad), "{bad:?}");
        }
        assert!(!is_valid_tool_name(&"a".repeat(129)));
        assert!(is_valid_tool_name(&"a".repeat(128)));
        for ok in [
            "fs.read",
            "platform.my-tool_2",
            "platform-docs",
            "a",
            "fs.0x",
        ] {
            assert!(is_valid_tool_name(ok), "{ok:?}");
        }
        for (key, field) in [
            ("allow", "tools.allow"),
            ("deny", "tools.deny"),
            ("mcpServers", "tools.mcpServers"),
        ] {
            for bad in ["", "Fs.read", "fs\nread", "fs.read\u{202e}"] {
                let r = parse_edited_clean(|v| v["tools"][key] = serde_json::json!([bad]));
                assert_eq!(r, Err(PolicyError::Invalid(field)), "{key} {bad:?}");
            }
            assert!(
                parse_edited_clean(|v| v["tools"][key] = serde_json::json!(["fs.read", "a-b.c_d"]))
                    .is_ok()
            );
        }
    }

    #[test]
    fn d42_merge_treats_port_order_and_duplicates_as_one_entry() {
        let layer = |ports: Vec<u16>| PolicyLayer {
            network_allow: Some(vec![NetworkAllow {
                host: "api.anthropic.com".into(),
                ports,
            }]),
            ..Default::default()
        };
        let a = layer(vec![443, 8443]);
        let b = layer(vec![8443, 443, 443]);
        let m = merge(&[a.clone(), b.clone()]);
        assert_eq!(
            m.network_allow,
            Some(set(&[NetworkAllow {
                host: "api.anthropic.com".into(),
                ports: vec![443, 8443]
            }]))
        );
        assert_eq!(merge(&[b, a]), m);
        // different port sets still do not intersect (exact entry match, narrower never wider)
        assert_eq!(
            merge(&[layer(vec![443]), layer(vec![443, 8443])]).network_allow,
            Some(BTreeSet::new())
        );
    }

    #[test]
    fn refuses_bad_network_entries() {
        for bad in [
            serde_json::json!([{"host": "", "ports": [443]}]),
            serde_json::json!([{"host": "Api.example.com", "ports": [443]}]),
            serde_json::json!([{"host": "a..b", "ports": [443]}]),
            serde_json::json!([{"host": "-a.com", "ports": [443]}]),
            serde_json::json!([{"host": "*.", "ports": [443]}]),
            serde_json::json!([{"host": "a.com/x", "ports": [443]}]),
            serde_json::json!([{"host": "a.com", "ports": []}]),
            serde_json::json!([{"host": "a.com", "ports": [0]}]),
            serde_json::json!([{"host": "a.com", "ports": [65536]}]),
        ] {
            assert!(
                parse_edited(|v| v["network"]["allow"] = bad.clone()).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn refuses_empty_argv_and_empty_tool_names() {
        assert!(parse_edited(|v| v["shell"]["allow"] = serde_json::json!([[]])).is_err());
        assert!(parse_edited(|v| v["shell"]["allow"] = serde_json::json!([["git", ""]])).is_err());
        assert!(parse_edited(|v| v["tools"]["deny"] = serde_json::json!([""])).is_err());
    }

    #[test]
    fn refuses_integers_above_two_to_the_53() {
        let over = MAX_SAFE_INT + 1;
        assert!(parse_edited(|v| v["limits"]["maxEvents"] = MAX_SAFE_INT.into()).is_ok());
        assert_eq!(
            parse_edited(|v| v["limits"]["maxEvents"] = over.into()),
            Err(PolicyError::Invalid("limits.max_events"))
        );
        assert!(parse_edited(|v| v["shell"]["approvalTimeoutSeconds"] = over.into()).is_err());
        // a float, even a whole one, is not an integer field
        assert!(parse_edited(|v| v["limits"]["maxEvents"] = serde_json::json!(1.0)).is_err());
        assert!(parse_edited(|v| v["limits"]["maxEvents"] = serde_json::json!(-1)).is_err());
    }

    #[test]
    fn refuses_secret_ref_that_disagrees_with_the_mode() {
        let api_key_without_ref = parse_edited(|v| v["credential"]["secretRef"] = Value::Null);
        assert_eq!(
            api_key_without_ref,
            Err(PolicyError::Invalid("credential.secretRef"))
        );
        let cli_login_with_ref = parse_edited(|v| v["credential"]["mode"] = "cli-login".into());
        assert_eq!(
            cli_login_with_ref,
            Err(PolicyError::Invalid("credential.secretRef"))
        );
    }

    #[test]
    fn repo_agent_config_allow_requires_process() {
        let r = parse_edited(|v| v["isolation"] = "container".into());
        assert_eq!(r, Err(PolicyError::Invalid("filesystem.repoAgentConfig")));
        assert!(
            parse_edited(|v| {
                v["isolation"] = "container".into();
                v["filesystem"]["repoAgentConfig"] = "ignore".into();
            })
            .is_ok()
        );
    }

    // ---- timestamp

    #[test]
    fn timestamp_has_one_spelling() {
        let ts = Timestamp::parse("2026-12-15T08:30:00.000000Z").unwrap();
        assert_eq!(ts.to_string(), "2026-12-15T08:30:00.000000Z");
        for bad in [
            "2026-12-15T08:30:00Z",
            "2026-12-15T08:30:00.123Z",
            "2026-12-15T08:30:00.1234567Z",
            "2026-12-15T15:30:00.000000+07:00",
            "2026-12-15T08:30:00.000000z",
            "2026-12-15 08:30:00.000000Z",
            "",
            "x",
        ] {
            assert!(Timestamp::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn timestamp_new_normalises_to_utc_microseconds() {
        let t = OffsetDateTime::parse("2026-12-15T15:30:00.123456789+07:00", &Rfc3339).unwrap();
        assert_eq!(
            Timestamp::new(t).unwrap().to_string(),
            "2026-12-15T08:30:00.123456Z"
        );
        let early = OffsetDateTime::parse("0001-01-01T00:00:00.000001Z", &Rfc3339).unwrap();
        assert_eq!(
            Timestamp::new(early).unwrap().to_string(),
            "0001-01-01T00:00:00.000001Z"
        );
        assert_eq!(
            Timestamp::parse("0001-01-01T00:00:00.000001Z").unwrap(),
            Timestamp::new(early).unwrap()
        );
    }

    // ---- A-26: merge

    fn set<T: Ord + Clone>(items: &[T]) -> BTreeSet<T> {
        items.iter().cloned().collect()
    }

    fn strs(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn merge_of_nothing_sets_nothing() {
        assert_eq!(merge(&[]), PolicyRules::default());
        assert_eq!(
            merge(&[PolicyLayer::default(), PolicyLayer::default()]),
            PolicyRules::default()
        );
    }

    #[test]
    fn merge_intersects_allow_lists() {
        let a = PolicyLayer {
            tools_allow: Some(strs(&["fs.read", "fs.write", "shell.exec"])),
            read_only: Some(strs(&["/a", "/b"])),
            mcp_servers: Some(strs(&["x", "y"])),
            shell_allow: Some(vec![strs(&["git", "status"]), strs(&["ls"])]),
            network_allow: Some(vec![
                NetworkAllow {
                    host: "a.com".into(),
                    ports: vec![443],
                },
                NetworkAllow {
                    host: "b.com".into(),
                    ports: vec![443],
                },
            ]),
            ..Default::default()
        };
        let b = PolicyLayer {
            tools_allow: Some(strs(&["shell.exec", "fs.read", "fs.read"])),
            read_only: Some(strs(&["/b"])),
            mcp_servers: Some(strs(&["y", "z"])),
            shell_allow: Some(vec![strs(&["git", "status"])]),
            network_allow: Some(vec![NetworkAllow {
                host: "a.com".into(),
                ports: vec![443],
            }]),
            ..Default::default()
        };
        let silent = PolicyLayer::default();
        let m = merge(&[a.clone(), silent.clone(), b.clone()]);
        assert_eq!(m.tools_allow, Some(set(&strs(&["fs.read", "shell.exec"]))));
        assert_eq!(m.read_only, Some(set(&strs(&["/b"]))));
        assert_eq!(m.mcp_servers, Some(set(&strs(&["y"]))));
        assert_eq!(m.shell_allow, Some(set(&[strs(&["git", "status"])])));
        assert_eq!(
            m.network_allow,
            Some(set(&[NetworkAllow {
                host: "a.com".into(),
                ports: vec![443]
            }]))
        );
        // the order of the layers does not matter
        assert_eq!(merge(&[b, silent, a]), m);
    }

    #[test]
    fn merge_keeps_an_empty_allow_list_empty_not_unset() {
        let none_allowed = PolicyLayer {
            tools_allow: Some(vec![]),
            ..Default::default()
        };
        let some = PolicyLayer {
            tools_allow: Some(strs(&["fs.read"])),
            ..Default::default()
        };
        assert_eq!(
            merge(std::slice::from_ref(&none_allowed)).tools_allow,
            Some(BTreeSet::new())
        );
        assert_eq!(
            merge(&[some, none_allowed]).tools_allow,
            Some(BTreeSet::new())
        );
    }

    #[test]
    fn merge_unions_deny_lists() {
        let a = PolicyLayer {
            tools_deny: Some(strs(&["a", "b"])),
            deny_paths: Some(strs(&["/x"])),
            ..Default::default()
        };
        let b = PolicyLayer {
            tools_deny: Some(strs(&["b", "c"])),
            deny_paths: Some(strs(&["/y"])),
            ..Default::default()
        };
        let m = merge(&[a, PolicyLayer::default(), b]);
        assert_eq!(m.tools_deny, set(&strs(&["a", "b", "c"])));
        assert_eq!(m.deny_paths, set(&strs(&["/x", "/y"])));
    }

    #[test]
    fn merge_takes_the_minimum_of_numbers() {
        let l = |wall, depth, timeout| PolicyLayer {
            approval_timeout_seconds: timeout,
            subagents_max_depth: depth,
            limits: LimitsLayer {
                wall_clock_seconds: wall,
                ..Default::default()
            },
            ..Default::default()
        };
        let m = merge(&[
            l(Some(3600), Some(2), None),
            l(Some(600), None, Some(900)),
            l(None, Some(1), Some(300)),
            l(Some(7200), None, None),
        ]);
        assert_eq!(m.limits.wall_clock_seconds, Some(600));
        assert_eq!(m.subagents_max_depth, Some(1));
        assert_eq!(m.approval_timeout_seconds, Some(300));
        assert_eq!(m.limits.max_events, None);
        // every limit field is merged, not only the first
        let all = |n| PolicyLayer {
            limits: LimitsLayer {
                wall_clock_seconds: Some(n),
                tool_call_timeout_seconds: Some(n),
                memory_mb: Some(n),
                max_processes: Some(n),
                cpu_cores: Some(n),
                max_file_bytes: Some(n),
                max_event_bytes: Some(n),
                max_events: Some(n),
                max_artifact_bytes: Some(n),
                max_policy_denials: Some(n),
            },
            ..Default::default()
        };
        let m = merge(&[all(9), all(4), all(7)]);
        assert_eq!(m.limits, all(4).limits);
    }

    #[test]
    fn merge_loosens_a_boolean_only_when_every_tier_that_sets_it_says_true() {
        fn flags(a: Option<bool>) -> PolicyLayer {
            PolicyLayer {
                allow_ip_literals: a,
                allow_private_ranges: a,
                allow_plain_http: a,
                subagents_allowed: a,
                ..Default::default()
            }
        }
        let get = |m: &PolicyRules| {
            [
                m.allow_ip_literals,
                m.allow_private_ranges,
                m.allow_plain_http,
                m.subagents_allowed,
            ]
        };
        assert_eq!(
            get(&merge(&[flags(Some(true)), flags(Some(true))])),
            [Some(true); 4]
        );
        assert_eq!(
            get(&merge(&[flags(Some(true)), flags(None), flags(Some(true))])),
            [Some(true); 4]
        );
        assert_eq!(
            get(&merge(&[flags(Some(true)), flags(Some(false))])),
            [Some(false); 4]
        );
        assert_eq!(
            get(&merge(&[flags(Some(false)), flags(Some(true))])),
            [Some(false); 4]
        );
        assert_eq!(get(&merge(&[flags(None)])), [None; 4]);
        // one field at a time: a single `false` tier narrows only its own field
        let mixed = merge(&[
            PolicyLayer {
                allow_plain_http: Some(true),
                ..Default::default()
            },
            PolicyLayer {
                allow_ip_literals: Some(false),
                ..Default::default()
            },
        ]);
        assert_eq!(
            (mixed.allow_plain_http, mixed.allow_ip_literals),
            (Some(true), Some(false))
        );
    }

    #[test]
    fn merge_picks_the_most_restrictive_shell_mode_and_repo_agent_config() {
        let mode = |m| PolicyLayer {
            shell_mode: Some(m),
            ..Default::default()
        };
        use ShellMode::*;
        assert_eq!(
            merge(&[mode(Approval), mode(Allowlist)]).shell_mode,
            Some(Allowlist)
        );
        assert_eq!(
            merge(&[mode(Allowlist), mode(Deny), mode(Approval)]).shell_mode,
            Some(Deny)
        );
        assert_eq!(merge(&[mode(Approval)]).shell_mode, Some(Approval));
        assert_eq!(merge(&[PolicyLayer::default()]).shell_mode, None);
        let cfg = |c| PolicyLayer {
            repo_agent_config: Some(c),
            ..Default::default()
        };
        use RepoAgentConfig::*;
        assert_eq!(
            merge(&[cfg(Allow), cfg(Allow)]).repo_agent_config,
            Some(Allow)
        );
        assert_eq!(
            merge(&[cfg(Allow), cfg(Ignore)]).repo_agent_config,
            Some(Ignore)
        );
        assert_eq!(
            merge(&[cfg(Ignore), PolicyLayer::default()]).repo_agent_config,
            Some(Ignore)
        );
    }
}
