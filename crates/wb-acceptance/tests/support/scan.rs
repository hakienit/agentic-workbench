//! Seed scan and JSON-line check (task Q-02; criteria 3A-32 and 3C-06).
//!
//! Everything here is pure or touches only files and `pg_dump`: no server is needed to test it.
//! A failure message names a file and a line, or a table, and the label of the seed. It never
//! holds the seed value, a log line or a table row, because a failing run prints it.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// A seed shorter than this matches ordinary text, so a hit would prove nothing.
pub const MIN_SEED_LEN: usize = 8;

/// A seed of at least this many chars (a token, a cookie, a long password) is also found by its
/// first `PREFIX_LEN` chars: a log that cuts the value short still leaks it.
pub const PREFIX_MIN_LEN: usize = 24;
pub const PREFIX_LEN: usize = 16;

struct Seed {
    label: String,
    value: String,
}

/// The secret values of one test: test passwords, cookie values, the metrics token, the database
/// passwords. Cloning shares the list, so the `Server` and every `Client` of a test fill one list.
#[derive(Clone, Default)]
pub struct Seeds(Arc<Mutex<Vec<Seed>>>);

impl std::fmt::Debug for Seeds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Seeds({} registered)", self.len())
    }
}

impl Seeds {
    pub fn new() -> Seeds {
        Seeds::default()
    }

    /// Registers a seed. An empty or short value panics: the scan would match everything (or
    /// nothing useful), and a silent skip would hide the gap in the evidence.
    pub fn add(&self, label: &str, value: &str) {
        assert!(
            value.len() >= MIN_SEED_LEN,
            "seed `{label}` has {} bytes: a seed needs at least {MIN_SEED_LEN} bytes to be scanned without false hits",
            value.len()
        );
        let mut seeds = self.0.lock().unwrap();
        if !seeds.iter().any(|s| s.value == value) {
            seeds.push(Seed {
                label: label.to_string(),
                value: value.to_string(),
            });
        }
    }

    /// Like `add`, for values the harness did not choose (a cookie the server sent): a value that
    /// is too short to scan is not registered.
    pub fn add_if_scannable(&self, label: &str, value: &str) {
        if value.len() >= MIN_SEED_LEN {
            self.add(label, value);
        }
    }

    pub fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }

    /// Every byte form under which a seed may appear: as is, JSON-escaped (a password with a quote
    /// or a backslash in a log line), the `COPY` text (a `pg_dump` row) of both, base64 (standard
    /// and URL-safe alphabet, no padding, at the three byte offsets a seed can have inside a longer
    /// base64 text such as a `Basic` header), percent-encoded (upper and lower case hex, `+` for a
    /// space), and the first `PREFIX_LEN` chars of a long seed.
    fn needles(&self) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        for seed in self.0.lock().unwrap().iter() {
            let json = serde_json::to_string(&seed.value).unwrap();
            let json = json[1..json.len() - 1].to_string();
            let mut forms: BTreeSet<String> = [
                copy_escape(&seed.value),
                copy_escape(&json),
                seed.value.clone(),
                json.clone(),
            ]
            .into_iter()
            .collect();
            forms.extend(base64_forms(&seed.value));
            forms.extend(percent_forms(&seed.value));
            if seed.value.chars().count() >= PREFIX_MIN_LEN {
                forms.extend([&seed.value, &json].map(|f| f.chars().take(PREFIX_LEN).collect()));
            }
            out.extend(
                forms
                    .into_iter()
                    .map(|f| (seed.label.clone(), f.into_bytes())),
            );
        }
        out
    }
}

/// The parts of the base64 text of `value` that do not depend on the bytes around it. The text of
/// `value` after `k` bytes of anything starts in the middle of a 3-byte group for `k % 3 != 0`, so
/// the first chars of that group (2 after one byte, 3 after two) and the last char of an incomplete
/// last group depend on the neighbours: they are cut. Both alphabets, no padding.
fn base64_forms(value: &str) -> BTreeSet<String> {
    use base64::Engine as _;
    let bytes = value.as_bytes();
    let mut out = BTreeSet::new();
    for offset in 0..3 {
        let mut buf = vec![0u8; offset];
        buf.extend_from_slice(bytes);
        let text = base64::engine::general_purpose::STANDARD_NO_PAD.encode(&buf);
        let start = [0, 2, 3][offset];
        let end = text.len() - usize::from(!(offset + bytes.len()).is_multiple_of(3));
        if end > start {
            let stable = &text[start..end];
            out.insert(stable.to_string());
            out.insert(stable.replace('+', "-").replace('/', "_"));
        }
    }
    out
}

/// `value` percent-encoded: every byte but `A-Za-z0-9-._~` as `%XX`, in upper and in lower case
/// hex, and with a space as `+` (a form body).
fn percent_forms(value: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (lower, plus) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut text = String::new();
        for b in value.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                    text.push(b as char)
                }
                b' ' if plus => text.push('+'),
                _ if lower => text.push_str(&format!("%{b:02x}")),
                _ => text.push_str(&format!("%{b:02X}")),
            }
        }
        out.insert(text);
    }
    out
}

/// How `COPY ... TO` writes a text value: a backslash, tab, newline and carriage return escaped.
fn copy_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

/// The seeds of one test, keyed by the name of its database, so `admin_create` (which runs before
/// a `Server` exists) and the `Server` of the same test share one list.
pub fn seeds_for(key: &str) -> Seeds {
    static REGISTRY: OnceLock<Mutex<HashMap<String, Seeds>>> = OnceLock::new();
    REGISTRY
        .get_or_init(Mutex::default)
        .lock()
        .unwrap()
        .entry(key.to_string())
        .or_default()
        .clone()
}

/// One seed found in one place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// `<file>:<line>` or `table <schema.name>`.
    pub place: String,
    pub label: String,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "seed `{}` found at {}", self.label, self.place)
    }
}

/// The byte forms of all seeds, looked up by their first bytes, as many as the shortest form has.
/// One pass per line: an e2e run has thousands of forms, and one search per form took minutes.
struct Needles {
    all: Vec<(String, Vec<u8>)>,
    by_start: HashMap<Vec<u8>, Vec<usize>>,
    start_len: usize,
}

impl Needles {
    fn new(seeds: &Seeds) -> Needles {
        let mut all = seeds.needles();
        all.retain(|(_, needle)| !needle.is_empty());
        let start_len = all.iter().map(|(_, n)| n.len()).min().unwrap_or(1);
        let mut by_start: HashMap<Vec<u8>, Vec<usize>> = HashMap::new();
        for (i, (_, needle)) in all.iter().enumerate() {
            let start = needle[..start_len].to_vec();
            by_start.entry(start).or_default().push(i);
        }
        Needles {
            all,
            by_start,
            start_len,
        }
    }

    /// The label of every form in `line`, in the order of the seeds.
    fn labels_in(&self, line: &[u8]) -> Vec<&str> {
        let mut hits = BTreeSet::new();
        for (at, start) in line.windows(self.start_len).enumerate() {
            for &i in self.by_start.get(start).into_iter().flatten() {
                if line[at..].starts_with(&self.all[i].1) {
                    hits.insert(i);
                }
            }
        }
        hits.into_iter().map(|i| self.all[i].0.as_str()).collect()
    }
}

/// Scans raw bytes line by line (a log need not be UTF-8). `place` is the file name for messages.
pub fn scan_bytes(place: &str, data: &[u8], seeds: &Seeds) -> Vec<Finding> {
    let needles = Needles::new(seeds);
    let mut found = Vec::new();
    for (i, line) in data.split(|b| *b == b'\n').enumerate() {
        for label in needles.labels_in(line) {
            let finding = Finding {
                place: format!("{place}:{}", i + 1),
                label: label.to_string(),
            };
            if !found.contains(&finding) {
                found.push(finding);
            }
        }
    }
    found
}

/// Scans every file under `dir` (recursively, sorted). A missing directory is an error: scanning
/// nothing must not pass. A symlink is an error: the scan never follows one.
pub fn scan_dir(dir: &Path, seeds: &Seeds) -> Result<Vec<Finding>, String> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| format!("cannot read directory {}: {e}", dir.display()))?
            .collect::<Result<_, _>>()
            .map_err(|e| format!("cannot read directory {}: {e}", dir.display()))?;
        entries.sort_by_key(|e| e.path());
        for entry in entries {
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if kind.is_symlink() {
                return Err(format!(
                    "{} is a symlink: the scan never follows one",
                    entry.path().display()
                ));
            } else if kind.is_dir() {
                walk(&entry.path(), out)?;
            } else {
                out.push(entry.path());
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(dir, &mut files)?;
    let mut found = Vec::new();
    for file in files {
        let data =
            std::fs::read(&file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
        let name = file
            .strip_prefix(dir)
            .unwrap_or(&file)
            .display()
            .to_string();
        found.extend(scan_bytes(&name, &data, seeds));
    }
    Ok(found)
}

/// Scans the text of `pg_dump --data-only`. A hit inside a `COPY <table> ... FROM stdin;` block
/// names the table; a row is never printed.
pub fn scan_dump(dump: &str, seeds: &Seeds) -> Vec<Finding> {
    let needles = Needles::new(seeds);
    let mut table: Option<String> = None;
    let mut found = Vec::new();
    for line in dump.lines() {
        if let Some(rest) = line.strip_prefix("COPY ") {
            table = rest.split_whitespace().next().map(str::to_string);
            continue;
        }
        if line == "\\." {
            table = None;
            continue;
        }
        for label in needles.labels_in(line.as_bytes()) {
            let finding = Finding {
                place: match &table {
                    Some(t) => format!("table {t}"),
                    None => "the dump, outside any table".to_string(),
                },
                label: label.to_string(),
            };
            if !found.contains(&finding) {
                found.push(finding);
            }
        }
    }
    found
}

/// The eight keys of every log line (contract 2.16, `docs/p0/09` section 6).
const LOG_KEYS: [&str; 8] = [
    "ts",
    "level",
    "service",
    "version",
    "instance_id",
    "kind",
    "msg",
    "target",
];

/// `YYYY-MM-DDTHH:MM:SS.mmmZ`.
fn is_rfc3339_millis_utc(ts: &str) -> bool {
    let b = ts.as_bytes();
    b.len() == 24
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b'T',
            13 | 16 => *c == b':',
            19 => *c == b'.',
            23 => *c == b'Z',
            _ => c.is_ascii_digit(),
        })
}

/// Every line of `stdout` must be one JSON object with the eight keys of 2.16 as strings. Returns
/// the number of lines. The error names the line number and the rule, never the line (3A-32).
pub fn check_json_lines(stdout: &[u8]) -> Result<usize, String> {
    let mut lines: Vec<&[u8]> = stdout.split(|b| *b == b'\n').collect();
    if lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop(); // the newline that ends the last line
    }
    for (i, raw) in lines.iter().enumerate() {
        let n = i + 1;
        let text = std::str::from_utf8(raw).map_err(|_| format!("line {n}: not UTF-8"))?;
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|e| format!("line {n}: not JSON ({e})"))?;
        let object = value
            .as_object()
            .ok_or_else(|| format!("line {n}: JSON, but not an object"))?;
        for key in LOG_KEYS {
            match object.get(key) {
                None => return Err(format!("line {n}: missing key `{key}`")),
                Some(v) if !v.is_string() => {
                    return Err(format!("line {n}: key `{key}` is not a string"));
                }
                Some(_) => {}
            }
        }
        let text_of = |k: &str| object[k].as_str().unwrap();
        if !is_rfc3339_millis_utc(text_of("ts")) {
            return Err(format!(
                "line {n}: `ts` is not RFC 3339 UTC with milliseconds and `Z`"
            ));
        }
        if !["error", "warn", "info", "debug", "trace"].contains(&text_of("level")) {
            return Err(format!(
                "line {n}: `level` is not one of error, warn, info, debug, trace"
            ));
        }
        if uuid::Uuid::parse_str(text_of("instance_id")).is_err() {
            return Err(format!("line {n}: `instance_id` is not a UUID"));
        }
    }
    Ok(lines.len())
}

/// Where the PostgreSQL client tools are: `WB_PG_BIN` when set, else the directory that
/// `scripts/pg-test-cluster.sh` uses by default (its env file does not export `WB_PG_BIN`).
pub fn pg_bin_dir(lookup: impl Fn(&str) -> Option<String>) -> PathBuf {
    PathBuf::from(
        lookup("WB_PG_BIN").unwrap_or_else(|| "/opt/homebrew/opt/postgresql@17/bin".to_string()),
    )
}

/// `pg_dump --data-only` of the database behind `owner_url`. The URL is parsed, and the parts go
/// to the child in its environment, so no password is on a command line.
pub async fn pg_dump_data(owner_url: &str) -> Result<String, String> {
    let config: tokio_postgres::Config = owner_url
        .parse()
        .map_err(|_| "pg_dump: cannot parse the owner URL".to_string())?;
    let host = match config.get_hosts().first() {
        Some(tokio_postgres::config::Host::Tcp(h)) => h.clone(),
        _ => return Err("pg_dump: the owner URL needs a TCP host".to_string()),
    };
    let port = config.get_ports().first().copied().unwrap_or(5432);
    let pg_dump = pg_bin_dir(|k| std::env::var(k).ok()).join("pg_dump");
    if !pg_dump.is_file() {
        return Err(format!(
            "pg_dump not found at {}: set WB_PG_BIN to the directory of the PostgreSQL client tools",
            pg_dump.display()
        ));
    }
    let mut cmd = std::process::Command::new(&pg_dump);
    cmd.env_clear()
        .args([
            "--data-only",
            "--no-owner",
            "--no-privileges",
            "--no-password",
        ])
        .env("PGHOST", host)
        .env("PGPORT", port.to_string())
        .env("PGUSER", config.get_user().unwrap_or("wb_owner"))
        .env("PGDATABASE", config.get_dbname().unwrap_or("postgres"))
        .env("PGSSLMODE", "disable");
    if let Some(password) = config.get_password() {
        cmd.env("PGPASSWORD", String::from_utf8_lossy(password).as_ref());
    }
    let output = tokio::task::spawn_blocking(move || cmd.output())
        .await
        .map_err(|e| format!("pg_dump task failed: {e}"))?
        .map_err(|e| format!("cannot run pg_dump: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "pg_dump failed ({}): {}",
            output.status,
            stderr.trim()
        ));
    }
    String::from_utf8(output.stdout).map_err(|_| "pg_dump output is not UTF-8".to_string())
}
