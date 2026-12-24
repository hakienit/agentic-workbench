//! Helpers shared by the part A test files of WB-003 (task Q-03). A test file includes them with
//! `mod support; mod a_common;`. Nothing here changes `support/` (the harness of Q-02).
//!
//! How to run the part A tests by hand (the same binary `scripts/check.sh` builds, D-01):
//!
//! ```text
//! cargo build -p wb-server --features failpoints --target-dir target/wb-acceptance
//! export WB_SERVER_BIN="$PWD/target/wb-acceptance/debug/wb-server"
//! . "$(bash scripts/pg-test-cluster.sh env | sed 's/^source //')"
//! cargo test -p wb-acceptance --test a_startup --test a_http_edges --test a_accounts_cli \
//!     --test a_sessions --test a_throttle --test a_users --test a_audit --test a_logs_metrics
//! ```
//!
//! `a_postgres_down` starts and stops its own cluster on port 54331 (see that file), so it is not in
//! the list above; run it as `--test a_postgres_down` when that is wanted.
//!
//! The failpoint test of 3A-27 needs the `failpoints` build above: a default build ignores
//! `WB_FAILPOINTS`, and that test then fails with a message that says so.
#![allow(
    dead_code,
    unused_imports,
    reason = "every part A file includes this module and uses a subset of it"
)]

use std::future::Future;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::support::db::{Session, TestDb};
use crate::support::server::{
    admin_create, check_bin, migrate_env, resolve_bin, wait_or_kill, workspace_root,
};
use crate::support::{Client, Response, Server, ServerOpts};

pub const API: &str = "/api/v1";
pub const ADMIN_EMAIL: &str = "admin@example.test";
pub const ADMIN_PW: &str = "admin-correct-horse-1";
pub const USER_PW: &str = "user-correct-horse-22";
/// A `WB_METRICS_TOKEN` of exactly 40 characters (the shortest the server accepts is 32, contract
/// 2.3, R-h).
pub const METRICS_TOKEN: &str = "metrics-token-9f3c27a1-9f3c27a1-9f3c27a1";

/// `wb_auth_logins_total{outcome="<outcome>"}` read from `GET /metrics`; 0 when the line is absent.
/// The server must run with `METRICS_TOKEN` (`ServerOpts::metrics_token`). The counters are in
/// memory: read them before a restart.
pub async fn login_counter(server: &Server, outcome: &str) -> u64 {
    let r = server
        .client()
        .get("/metrics")
        .header("authorization", &format!("Bearer {METRICS_TOKEN}"))
        .send()
        .await;
    assert_eq!(r.status.as_u16(), 200, "GET /metrics: {}", r.text());
    let prefix = format!("wb_auth_logins_total{{outcome=\"{outcome}\"}} ");
    r.text()
        .lines()
        .find_map(|l| l.strip_prefix(&prefix))
        .map(|v| {
            v.trim()
                .parse()
                .unwrap_or_else(|_| panic!("counter value is not a number: {v}"))
        })
        .unwrap_or(0)
}

/// Registers a password or token for the seed scan when it is long enough to be scanned.
pub fn seed(server: &Server, label: &str, value: &str) {
    if value.len() >= crate::support::scan::MIN_SEED_LEN {
        server.seed(label, value);
    }
}

/// A fresh database with one installation admin (`ADMIN_EMAIL`, created through the command) and a
/// server on it. `tweak` changes the options (failpoints, limits, public URL). Bind the pair as
/// `let (db, server) = ...`: the server then drops first.
pub async fn admin_server(tweak: impl FnOnce(ServerOpts) -> ServerOpts) -> (TestDb, Server) {
    let db = TestDb::create().await;
    migrate_db(&db).await;
    let out = admin_create(&db, ADMIN_EMAIL, ADMIN_PW).await;
    assert!(
        out.status.success(),
        "admin create failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let server = Server::start(tweak(ServerOpts::for_db(&db))).await;
    (db, server)
}

/// `POST /auth/login`. The password is registered as a seed first (when long enough).
pub async fn login(server: &Server, c: &Client, email: &str, password: &str) -> Response {
    seed(server, "login password", password);
    c.post(&format!("{API}/auth/login"))
        .json(&serde_json::json!({"email": email, "password": password}))
        .send()
        .await
}

/// A new client that is signed in: asserts 200.
pub async fn signed_in(server: &Server, email: &str, password: &str) -> Client {
    let c = server.client();
    let r = login(server, &c, email, password).await;
    assert_eq!(r.status.as_u16(), 200, "login of {email}: {}", r.text());
    c
}

pub async fn admin_client(server: &Server) -> Client {
    signed_in(server, ADMIN_EMAIL, ADMIN_PW).await
}

/// `POST /users` as `admin`; asserts 201 and returns the new user id.
pub async fn create_user(server: &Server, admin: &Client, email: &str, password: &str) -> String {
    seed(server, "user password", password);
    let r = admin
        .post(&format!("{API}/users"))
        .json(
            &serde_json::json!({"email": email, "displayName": "Test User", "password": password}),
        )
        .send()
        .await;
    assert_eq!(r.status.as_u16(), 201, "POST /users {email}: {}", r.text());
    r.json()["id"]
        .as_str()
        .expect("UserDto.id is a string")
        .to_string()
}

/// One integer from a `SELECT count(*)` style query.
pub async fn count(owner: &Session, sql: &str) -> i64 {
    owner
        .query_one(sql, &[])
        .await
        .unwrap_or_else(|e| panic!("query failed: {e}: {sql}"))
        .get(0)
}

pub async fn texts(owner: &Session, sql: &str) -> Vec<String> {
    owner
        .query(sql, &[])
        .await
        .unwrap_or_else(|e| panic!("query failed: {e}: {sql}"))
        .iter()
        .map(|r| r.get::<_, String>(0))
        .collect()
}

/// Waits until `cond` is true. A bounded poll on an observable condition, never a fixed sleep.
pub async fn poll<F, Fut>(what: &str, limit: Duration, mut cond: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = Instant::now() + limit;
    while !cond().await {
        assert!(
            Instant::now() < deadline,
            "gave up after {} s waiting for: {what}",
            limit.as_secs()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The error body of C5: `{"error":{"code","message","field"?}}`. Returns `(code, field)`.
pub fn error_of(r: &Response) -> (String, Option<String>) {
    let v = r.json();
    let e = &v["error"];
    assert!(
        e.is_object(),
        "status {}: body has no `error` object: {}",
        r.status.as_u16(),
        r.text()
    );
    (
        e["code"]
            .as_str()
            .unwrap_or_else(|| panic!("error.code is not a string: {}", r.text()))
            .to_string(),
        e["field"].as_str().map(str::to_string),
    )
}

pub fn lower_hex_sha256(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Everything a process printed, for "its error names ..." checks.
pub fn output_text(out: &std::process::Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// True when some line of `text` is a `kind: startup` log line: the server has bound its listener.
pub fn has_startup_line(text: &str) -> bool {
    text.lines().any(|l| {
        serde_json::from_str::<Value>(l)
            .ok()
            .and_then(|v| v["kind"].as_str().map(|k| k == "startup"))
            .unwrap_or(false)
    })
}

/// The decimal numbers in `text`, to check "names the versions" without tying a test to a wording.
pub fn numbers_in(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Audit chain, recomputed independently of the product (ADR-0020, contract 2.5)
// ---------------------------------------------------------------------------------------------

#[derive(Clone)]
pub struct AuditRow {
    pub id: String,
    pub chain_seq: i64,
    pub organization_id: Option<String>,
    pub occurred_at: String,
    pub actor_type: String,
    pub actor_id: Option<String>,
    pub action: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub outcome: String,
    pub correlation_id: Option<String>,
    pub details: Value,
    pub client_ip: Option<String>,
    pub prev_hash: Vec<u8>,
    pub hash: Vec<u8>,
}

/// Every audit record in `chain_seq` order. The text forms come from SQL: `occurred_at` in UTC with
/// exactly six fractional digits, `host()` for the address (a plain `::text` adds `/32`).
pub async fn audit_rows(owner: &Session) -> Vec<AuditRow> {
    let rows = owner
        .query(
            "SELECT id::text, chain_seq, organization_id::text,
                    to_char(occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'),
                    actor_type, actor_id::text, action, target_type, target_id, outcome,
                    correlation_id::text, details::text, host(client_ip), prev_hash, hash
             FROM audit_record ORDER BY chain_seq",
            &[],
        )
        .await
        .unwrap_or_else(|e| panic!("cannot read audit_record: {e}"));
    rows.iter()
        .map(|r| AuditRow {
            id: r.get(0),
            chain_seq: r.get(1),
            organization_id: r.get(2),
            occurred_at: r.get(3),
            actor_type: r.get(4),
            actor_id: r.get(5),
            action: r.get(6),
            target_type: r.get(7),
            target_id: r.get(8),
            outcome: r.get(9),
            correlation_id: r.get(10),
            details: serde_json::from_str(&r.get::<_, String>(11)).expect("details is JSON"),
            client_ip: r.get(12),
            prev_hash: r.get(13),
            hash: r.get(14),
        })
        .collect()
}

fn write_canonical(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            assert!(
                n.is_i64() || n.is_u64(),
                "a float in an audit record: {n} (contract 2.5 allows integers only)"
            );
            out.push_str(&n.to_string());
        }
        Value::String(s) => out.push_str(&serde_json::to_string(s).unwrap()),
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
            // Sorted by byte value at every level, whatever order the JSON library keeps.
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
            out.push('{');
            for (i, key) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key.as_str()).unwrap());
                out.push(':');
                write_canonical(&map[key.as_str()], out);
            }
            out.push('}');
        }
    }
}

/// The canonical JSON of a record: contract 2.5 and ADR-0020.
pub fn canonical_json(r: &AuditRow) -> Vec<u8> {
    let opt = |v: &Option<String>| v.clone().map_or(Value::Null, Value::String);
    let record = serde_json::json!({
        "actorId": opt(&r.actor_id),
        "actorType": r.actor_type,
        "action": r.action,
        "chainSeq": r.chain_seq,
        "clientIp": opt(&r.client_ip),
        "correlationId": opt(&r.correlation_id),
        "details": r.details,
        "id": r.id,
        "occurredAt": r.occurred_at,
        "organizationId": opt(&r.organization_id),
        "outcome": r.outcome,
        "targetId": opt(&r.target_id),
        "targetType": r.target_type,
    });
    let mut text = String::new();
    write_canonical(&record, &mut text);
    text.into_bytes()
}

/// An exact tombstone of break-glass (WB-009 2.6): these three keys and nothing else.
pub fn is_tombstone(v: &Value) -> bool {
    let Some(map) = v.as_object() else {
        return false;
    };
    let at_form = b"0000-00-00T00:00:00.000000Z";
    map.len() == 3
        && map.get("redacted_by_break_glass") == Some(&Value::Bool(true))
        && matches!(
            map.get("reason").and_then(Value::as_str),
            Some("secret_leaked" | "secret_suspected")
        )
        && map.get("at").and_then(Value::as_str).is_some_and(|at| {
            at.len() == at_form.len()
                && at.bytes().zip(at_form).all(|(b, &form)| match form {
                    b'0' => b.is_ascii_digit(),
                    _ => b == form,
                })
        })
}

/// `SHA-256(prev_hash || canonical_json(record))`.
pub fn record_hash(r: &AuditRow) -> Vec<u8> {
    let mut hasher = Sha256::new();
    hasher.update(&r.prev_hash);
    hasher.update(canonical_json(r));
    hasher.finalize().to_vec()
}

/// Checks the whole chain: `chain_seq` is 1, 2, 3 ... with no gap and no duplicate, the first
/// `prev_hash` is 32 zero bytes, each later `prev_hash` is the `hash` before it, and every `hash`
/// is `SHA-256(prev_hash || canonical_json(record))`. Returns the first problem.
///
/// The one exception is a record that break-glass redacted (WB-009 2.6, ADR-0028): its details are
/// an exact tombstone, and exactly one later, successful and intact `data.break_glass` record names
/// it with the SHA-256 of the record as stored now. A named record must be a tombstone.
pub fn verify_chain(rows: &[AuditRow]) -> Result<(), String> {
    let mut previous: Vec<u8> = vec![0; 32];
    for (i, r) in rows.iter().enumerate() {
        let seq = r.chain_seq;
        let expected_seq = i as i64 + 1;
        if seq != expected_seq {
            return Err(format!(
                "row {i}: chain_seq is {seq}, expected {expected_seq} (gap or duplicate)"
            ));
        }
        if r.prev_hash != previous {
            return Err(format!(
                "chain_seq {seq}: prev_hash is not the hash of the previous record"
            ));
        }
        previous = r.hash.clone();
        let named: Vec<&AuditRow> = rows
            .iter()
            .filter(|b| {
                b.action == "data.break_glass"
                    && b.target_type == "audit_record"
                    && b.target_id.as_deref() == Some(r.id.as_str())
            })
            .collect();
        if !named.is_empty() && !is_tombstone(&r.details) {
            return Err(format!(
                "chain_seq {seq}: a data.break_glass record names it, but it is no tombstone"
            ));
        }
        if r.hash == record_hash(r) {
            continue;
        }
        if !is_tombstone(&r.details) {
            return Err(format!(
                "chain_seq {seq}: hash is not SHA-256(prev_hash || canonical JSON); canonical JSON was {}",
                String::from_utf8_lossy(&canonical_json(r))
            ));
        }
        let &[by] = named.as_slice() else {
            return Err(format!(
                "chain_seq {seq}: a redacted record needs one data.break_glass record, found {}",
                named.len()
            ));
        };
        if by.chain_seq <= seq {
            return Err(format!(
                "chain_seq {seq}: its data.break_glass record does not come later"
            ));
        }
        if by.outcome != "success" {
            return Err(format!(
                "chain_seq {seq}: its data.break_glass record has outcome {}",
                by.outcome
            ));
        }
        if by.hash != record_hash(by) {
            return Err(format!(
                "chain_seq {seq}: its data.break_glass record does not match its own hash"
            ));
        }
        let now: String = Sha256::digest(canonical_json(r))
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if by.details["newContentSha256"] != Value::String(now) {
            return Err(format!(
                "chain_seq {seq}: the record is not the one newContentSha256 was made of"
            ));
        }
    }
    Ok(())
}

/// The path of a file of the repository.
pub fn repo_file(relative: &str) -> std::path::PathBuf {
    workspace_root().join(relative)
}

/// Runs `wb-server migrate` for `opts` (owner URL only) and returns its output. The harness only
/// migrates inside `Server::start`, so the exit code of `migrate` itself is read here.
pub async fn run_migrate(opts: &ServerOpts) -> Output {
    let bin = resolve_bin(|k| std::env::var(k).ok(), &workspace_root());
    check_bin(&bin).unwrap_or_else(|why| panic!("{why}"));
    let mut child = Command::new(&bin)
        .arg("migrate")
        .env_clear()
        .envs(migrate_env(opts))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("cannot run {}: {e}", bin.display()));
    let status = wait_or_kill(
        "wb-server migrate",
        &mut child,
        std::time::Duration::from_secs(60),
    )
    .await
    .unwrap_or_else(|why| panic!("{why}"));
    let read = |pipe: Option<&mut dyn std::io::Read>| {
        let mut buf = Vec::new();
        if let Some(p) = pipe {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    };
    let stdout = read(child.stdout.as_mut().map(|p| p as &mut dyn std::io::Read));
    let stderr = read(child.stderr.as_mut().map(|p| p as &mut dyn std::io::Read));
    Output {
        status,
        stdout,
        stderr,
    }
}

/// Migrates the database of `db` with `wb-server migrate`, as the owner. `admin create` needs the
/// schema, and the harness only migrates inside `Server::start`.
pub async fn migrate_db(db: &TestDb) {
    let out = run_migrate(&ServerOpts::for_db(db)).await;
    assert!(
        out.status.success(),
        "wb-server migrate failed: {}",
        output_text(&out)
    );
}
