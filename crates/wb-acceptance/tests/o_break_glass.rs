//! WB-009 part C, the break-glass command (task C-04): 9C-01 to 9C-06 and 9C-09 to 9C-13, against
//! the built `wb-server break-glass`. 9C-07 and 9C-08 are database rules (`wb-store/tests/
//! migration.rs`). The rows are seeded with INSERT, as the spec says: no code path stores such text.
//!
//! The "secrets" here are invented. A failure message never shows one.
//!
//! The prompt of `search` needs a terminal: `/usr/bin/script` gives one.
//!
//! ```text
//! cargo build -p wb-server -p wb-daemon --features failpoints --target-dir target/wb-acceptance
//! eval "$(scripts/pg-test-cluster.sh env)"
//! cargo test -p wb-acceptance --test o_break_glass
//! ```

mod a_common;
mod b_common;
mod n_common;
mod support;

use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use a_common::{
    AuditRow, audit_rows, is_tombstone, migrate_db, record_hash, repo_file, verify_chain,
};
use b_common::World;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use n_common::{ca_pem, enroll_raw, mint, org, world};
use serde_json::{Value, json};
use support::db::{APP_VAR, Session as Sql, TestDb, seed_org, seed_stream};
use support::node_client::{self as nc, Session, sha256_hex};
use support::server::{check_bin, resolve_bin, workspace_root};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::{Child, Command};
use uuid::Uuid;
use wb_proto::pb;
use wb_proto::pb::control_message::Body as Answer;
use wb_proto::pb::daemon_message::Body;

const URL_VAR: &str = "WB_MIGRATION_DATABASE_URL";
/// Longest wait for anything; above the lock limit of the command (30 s).
const SOON: Duration = Duration::from_secs(90);
/// The advisory key of the audit chain (`wb-store/src/audit.rs`, the bytes `wb_audit`).
const AUDIT_LOCK: i64 = 0x7762_5f61_7564_6974;
const PROMPT: &str = "Value to search for: ";
/// Characters that the URL form and the JSON text write differently from the plain value.
const SECRET: &str = "s3cr3t/zz9 \"q\"+ü>?~~";
/// The sessions of the command that wait for a lock.
const WAITING: &str = "SELECT count(DISTINCT l.pid) FROM pg_locks l JOIN pg_stat_activity a \
    ON a.pid = l.pid WHERE NOT l.granted AND a.datname = current_database() \
    AND a.usename = 'wb_owner'";

// ---------------------------------------------------------------------------------------------
// A database, its rows, and the command
// ---------------------------------------------------------------------------------------------

/// A migrated database with one organization and one run stream. No server runs.
struct Fix {
    db: TestDb,
    owner: Sql,
    org: Uuid,
    stream: Uuid,
}

async fn fix() -> Fix {
    let db = TestDb::create().await;
    migrate_db(&db).await;
    let owner = db.owner().await;
    let org = seed_org(&owner, "glass").await;
    let stream = seed_stream(&owner, org).await;
    Fix {
        db,
        owner,
        org,
        stream,
    }
}

impl Fix {
    /// One event of the run stream. The payload is a bound parameter: no seed in a statement.
    async fn event(&self, seq: i64, payload: &Value) {
        self.owner
            .execute(
                "INSERT INTO platform_event (stream_id, seq, event_id, event_type, schema_version,
                     organization_id, source_type, source_id, correlation_id, occurred_at, payload)
                 VALUES ($1, $2, gen_random_uuid(), 'EXECUTION_STARTED', 1, $3, 'platform', 'cp',
                     gen_random_uuid(), now(), $4::text::jsonb)",
                &[&self.stream, &seq, &self.org, &payload.to_string()],
            )
            .await
            .expect("an event");
    }

    /// One audit record that is a valid link of the chain: hashed here, then inserted.
    async fn record(&self, org: Option<Uuid>, details: Value) -> String {
        let rows = audit_rows(&self.owner).await;
        let mut row = AuditRow {
            id: Uuid::now_v7().to_string(),
            chain_seq: rows.last().map_or(1, |r| r.chain_seq + 1),
            organization_id: org.map(|o| o.to_string()),
            occurred_at: "2026-12-01T10:00:00.000000Z".into(),
            actor_type: "system".into(),
            actor_id: None,
            action: "test.action".into(),
            target_type: "installation".into(),
            target_id: None,
            outcome: "success".into(),
            correlation_id: None,
            details,
            client_ip: None,
            prev_hash: rows.last().map_or(vec![0; 32], |r| r.hash.clone()),
            hash: Vec::new(),
        };
        row.hash = record_hash(&row);
        self.owner
            .execute(
                "INSERT INTO audit_record (id, chain_seq, organization_id, occurred_at, actor_type,
                     action, target_type, outcome, details, prev_hash, hash)
                 VALUES ($1::text::uuid, $2, $3::text::uuid, $4::text::timestamptz, 'system',
                     'test.action', 'installation', 'success', $5::text::jsonb, $6, $7)",
                &[
                    &row.id,
                    &row.chain_seq,
                    &row.organization_id,
                    &row.occurred_at,
                    &row.details.to_string(),
                    &row.prev_hash,
                    &row.hash,
                ],
            )
            .await
            .expect("an audit record");
        row.id
    }

    fn event_target(&self, seq: i64) -> String {
        format!("{},{seq}", self.stream)
    }

    async fn texts(&self, sql: &str) -> Vec<String> {
        texts(&self.owner, sql).await
    }

    async fn payload(&self, seq: i64) -> Value {
        let stream = self.stream;
        let sql = format!(
            "SELECT payload::text FROM platform_event WHERE stream_id = '{stream}' AND seq = {seq}"
        );
        serde_json::from_str(&self.texts(&sql).await[0]).expect("payload is JSON")
    }

    async fn now(&self) -> String {
        let sql = r#"SELECT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"')"#;
        self.texts(sql).await.remove(0)
    }

    async fn redact(&self, flag: &str, target: &str) -> Run {
        run(&self.db.owner_url, &redact(flag, target), "", &[]).await
    }
}

async fn texts(c: &Sql, sql: &str) -> Vec<String> {
    support::db::text_rows(c, sql).await
}

/// Every row of every table with its `xmin`, which changes with any update, also one that writes
/// the same values.
async fn everything(c: &Sql) -> Vec<String> {
    let tables = texts(
        c,
        "SELECT tablename::text FROM pg_tables WHERE schemaname = 'public' ORDER BY 1",
    )
    .await;
    let mut all = Vec::new();
    for t in &tables {
        let sql = format!(
            "SELECT '{t} ' || xmin::text || ' ' || to_jsonb(t)::text FROM {t} t ORDER BY 1"
        );
        all.extend(texts(c, &sql).await);
    }
    assert!(
        all.iter().any(|r| r.starts_with("platform_event "))
            && all.iter().any(|r| r.starts_with("audit_record ")),
        "a snapshot without events and records proves nothing"
    );
    all
}

/// A valid `redact` command line.
fn redact<'a>(flag: &'a str, target: &'a str) -> Vec<&'a str> {
    vec![
        "redact",
        flag,
        target,
        "--reason",
        "secret_leaked",
        "--ticket",
        "INC-7",
        "--operator",
        "Ada O'Neil",
        "--confirm",
    ]
}

fn server_bin() -> std::path::PathBuf {
    let bin = resolve_bin(|k| std::env::var(k).ok(), &workspace_root());
    check_bin(&bin).unwrap_or_else(|why| panic!("{why}"));
    bin
}

struct Run {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Run {
    /// Everything it printed, without the invented secret: for a failure message.
    fn shown(&self) -> String {
        format!(
            "exit {:?}\n--- out\n{}--- err\n{}",
            self.code, self.out, self.err
        )
        .replace("s3cr3t", "<seed>")
        .replace("wbseed", "<seed>")
    }
}

/// `wb-server break-glass <words>` with an environment of the owner URL and `envs` only.
fn spawn(url: &str, words: &[&str], envs: &[(&str, &str)]) -> Child {
    Command::new(server_bin())
        .arg("break-glass")
        .args(words)
        .env_clear()
        .env(URL_VAR, url)
        .envs(envs.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("wb-server starts")
}

async fn finish(child: Child) -> Run {
    let out = tokio::time::timeout(SOON, child.wait_with_output())
        .await
        .expect("the command ends in time")
        .expect("wait");
    Run {
        code: out.status.code(),
        out: String::from_utf8(out.stdout).expect("stdout is UTF-8"),
        err: String::from_utf8(out.stderr).expect("stderr is UTF-8"),
    }
}

/// Writes `stdin` to the command and closes it.
async fn feed(child: &mut Child, stdin: &str) {
    let mut pipe = child.stdin.take().expect("stdin");
    // A command that refuses before it reads may be gone already.
    let _ = pipe.write_all(stdin.as_bytes()).await;
}

async fn run(url: &str, words: &[&str], stdin: &str, envs: &[(&str, &str)]) -> Run {
    let mut child = spawn(url, words, envs);
    feed(&mut child, stdin).await;
    finish(child).await
}

async fn search(url: &str, value: &str) -> Run {
    run(url, &["search"], &format!("{value}\n"), &[]).await
}

/// The lines of a search that name a place.
fn places(output: &str) -> Vec<String> {
    output
        .lines()
        .filter(|l| l.starts_with("event ") || l.starts_with("audit "))
        .map(str::to_owned)
        .collect()
}

/// Opens a transaction that runs `lock` and keeps what it took until the caller ends it.
async fn hold(db: &TestDb, lock: &str) -> Sql {
    let sql = db.owner().await;
    sql.batch_execute(&format!("BEGIN; {lock}"))
        .await
        .unwrap_or_else(|e| panic!("cannot take the lock `{lock}`: {e}"));
    sql
}

async fn release(lock: Sql) {
    lock.batch_execute("ROLLBACK").await.expect("unlock");
}

async fn wait_for_lock_waiters(c: &Sql, n: i64) {
    a_common::poll("sessions of the command wait for a lock", SOON, || async {
        c.query_one(WAITING, &[])
            .await
            .expect("pg_locks")
            .get::<_, i64>(0)
            == n
    })
    .await;
}

fn holds_bytes(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

// ---------------------------------------------------------------------------------------------
// 9C-01 to 9C-04
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn t9c01_an_event_is_redacted_to_a_tombstone_and_no_other_column_changes() {
    let f = fix().await;
    f.event(1, &json!({ "note": SECRET, "n": 1 })).await;
    f.event(2, &json!({ "note": SECRET, "n": 2 })).await;
    let columns = "SELECT (to_jsonb(t) - 'payload')::text FROM platform_event t ORDER BY seq";
    let before = f.texts(columns).await;
    let neighbour = f.payload(2).await;

    let from = f.now().await;
    let done = f.redact("--event", &f.event_target(1)).await;
    let to = f.now().await;
    assert_eq!(done.code, Some(0), "{}", done.shown());

    let stored = f.payload(1).await;
    assert!(is_tombstone(&stored), "not an exact tombstone: {stored}");
    assert_eq!(stored["reason"], "secret_leaked");
    let at = stored["at"].as_str().expect("at");
    assert!(
        from.as_str() <= at && at <= to.as_str(),
        "at {at} is not between {from} and {to}"
    );
    assert_eq!(f.texts(columns).await, before, "another column changed");
    assert!(f.payload(2).await == neighbour, "another event changed");
}

#[tokio::test(flavor = "multi_thread")]
async fn t9c02_audit_details_are_redacted_and_no_other_column_changes() {
    let f = fix().await;
    let target = f.record(Some(f.org), json!({ "msg": SECRET })).await;
    f.record(Some(f.org), json!({ "msg": SECRET })).await;
    let columns = "SELECT (to_jsonb(t) - 'details')::text FROM audit_record t \
                   WHERE action = 'test.action' ORDER BY chain_seq";
    let before = f.texts(columns).await;
    let neighbour = audit_rows(&f.owner).await[1].details.clone();

    let words = [
        "redact",
        "--audit",
        &target,
        "--reason",
        "secret_suspected",
        "--ticket",
        "a._/#-9",
        "--operator",
        "Ada",
        "--confirm",
    ];
    let done = run(&f.db.owner_url, &words, "", &[]).await;
    assert_eq!(done.code, Some(0), "{}", done.shown());

    let rows = audit_rows(&f.owner).await;
    assert!(is_tombstone(&rows[0].details), "not an exact tombstone");
    assert_eq!(rows[0].details["reason"], "secret_suspected");
    assert_eq!(
        f.texts(columns).await,
        before,
        "another column, `hash` or `prev_hash` changed"
    );
    assert!(rows[1].details == neighbour, "another record changed");
}

#[tokio::test(flavor = "multi_thread")]
async fn t9c03_each_redaction_writes_one_data_break_glass_record_of_the_target() {
    let f = fix().await;
    f.event(1, &json!({ "note": SECRET })).await;
    let of_org = f.record(Some(f.org), json!({ "msg": SECRET })).await;
    let of_installation = f.record(None, json!({ "msg": SECRET })).await;
    let org = f.org.to_string();
    let event = f.event_target(1);

    let cases = [
        (
            "--event",
            "platform_event",
            event.as_str(),
            Some(org.as_str()),
        ),
        (
            "--audit",
            "audit_record",
            of_org.as_str(),
            Some(org.as_str()),
        ),
        ("--audit", "audit_record", of_installation.as_str(), None),
    ];
    for (flag, target_type, target, organization) in cases {
        let before = audit_rows(&f.owner).await.len();
        let done = f.redact(flag, target).await;
        assert_eq!(done.code, Some(0), "{target_type}: {}", done.shown());
        let rows = audit_rows(&f.owner).await;
        assert_eq!(rows.len(), before + 1, "{target_type}: one new record");
        let new = rows.last().expect("a record");
        assert_eq!(new.action, "data.break_glass");
        assert_eq!(new.organization_id.as_deref(), organization);
        assert_eq!((new.actor_type.as_str(), &new.actor_id), ("system", &None));
        assert_eq!(new.target_type, target_type);
        assert_eq!(new.target_id.as_deref(), Some(target));
        assert_eq!(new.outcome, "success");
        assert_eq!(new.client_ip, None);
        let content = if flag == "--event" {
            let at = f.payload(1).await["at"].as_str().expect("at").to_owned();
            format!(r#"{{"at":"{at}","reason":"secret_leaked","redacted_by_break_glass":true}}"#)
                .into_bytes()
        } else {
            let redacted = rows.iter().find(|r| r.id == target).expect("the target");
            a_common::canonical_json(redacted)
        };
        assert_eq!(
            new.details,
            json!({
                "reason": "secret_leaked",
                "ticket": "INC-7",
                "operator": "Ada O'Neil",
                "newContentSha256": sha256_hex(&content),
            }),
            "{target_type}"
        );
    }
    verify_chain(&audit_rows(&f.owner).await).expect("the chain after three redactions");
}

#[tokio::test(flavor = "multi_thread")]
async fn t9c04_a_failed_audit_write_leaves_the_target_unchanged() {
    let f = fix().await;
    f.event(1, &json!({ "note": SECRET })).await;
    let record = f.record(Some(f.org), json!({ "msg": SECRET })).await;
    for (flag, target) in [("--event", f.event_target(1)), ("--audit", record)] {
        let before = everything(&f.owner).await;
        let words = redact(flag, &target);
        let failpoint = [("WB_FAILPOINTS", "store.audit_fail")];
        let failed = run(&f.db.owner_url, &words, "", &failpoint).await;
        assert_eq!(failed.code, Some(1), "{flag}: {}", failed.shown());
        assert!(
            failed.out.is_empty() && failed.err.contains("store.audit_fail"),
            "{flag}: the failpoint did not end it (build with `--features failpoints`): {}",
            failed.shown()
        );
        assert!(
            everything(&f.owner).await == before,
            "{flag}: something changed although the audit write failed"
        );
        // The same command without the failpoint succeeds: nothing else made it fail.
        let done = f.redact(flag, &target).await;
        assert_eq!(done.code, Some(0), "{flag}: {}", done.shown());
    }
}

// ---------------------------------------------------------------------------------------------
// 9C-05
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn t9c05_a_redacted_record_passes_the_chain_check_only_with_its_one_intact_record() {
    let f = fix().await;
    let target = f.record(Some(f.org), json!({ "msg": SECRET })).await;
    f.record(Some(f.org), json!({ "msg": "kept" })).await;
    let old = audit_rows(&f.owner).await;
    verify_chain(&old).expect("the seeded chain");
    let done = f.redact("--audit", &target).await;
    assert_eq!(done.code, Some(0), "{}", done.shown());

    let good = audit_rows(&f.owner).await;
    assert_eq!(good.len(), 3);
    assert!(good[0].hash != record_hash(&good[0]), "nothing to except");
    verify_chain(&good).expect("one later, intact data.break_glass record");

    let refused = |name: &str, why: &str, rows: &[AuditRow]| {
        let got = verify_chain(rows).expect_err(name);
        assert!(got.contains(why), "{name}: wanted `{why}`, got: {got}");
    };
    // The record of the redaction is the last row, so a change of it breaks no link.
    let last = |change: &dyn Fn(&mut AuditRow)| {
        let mut rows = good.clone();
        change(&mut rows[2]);
        rows[2].hash = record_hash(&rows[2]);
        rows
    };
    refused("none", "found 0", &good[..2]);
    let mut two = good.clone();
    let mut second = good[2].clone();
    second.id = Uuid::now_v7().to_string();
    second.chain_seq = 4;
    second.prev_hash = good[2].hash.clone();
    second.hash = record_hash(&second);
    two.push(second);
    refused("two", "found 2", &two);
    let mut broken = good.clone();
    broken[2].hash[0] ^= 1;
    refused("own hash", "does not match its own hash", &broken);
    let altered = last(&|r| r.details["newContentSha256"] = json!("0".repeat(64)));
    refused("other content hash", "newContentSha256", &altered);
    refused(
        "a failed redaction",
        "outcome failure",
        &last(&|r| r.outcome = "failure".into()),
    );
    let mut other_column = good.clone();
    other_column[0].action = "test.other".into();
    refused("another column", "newContentSha256", &other_column);
    let mut extra_key = good.clone();
    extra_key[0].details["note"] = json!("x");
    refused("not an exact tombstone", "no tombstone", &extra_key);
    // The old content back: its `hash` matches again, but a record names it.
    let mut restored = good.clone();
    restored[0].details = old[0].details.clone();
    assert!(restored[0].hash == record_hash(&restored[0]));
    refused("old content back", "no tombstone", &restored);
    // The record of the redaction stands before the record it names.
    let mut by = good[2].clone();
    let mut named = good[0].clone();
    (by.chain_seq, by.prev_hash, named.chain_seq) = (1, vec![0; 32], 2);
    by.details["newContentSha256"] = json!(sha256_hex(&a_common::canonical_json(&named)));
    by.hash = record_hash(&by);
    named.prev_hash = by.hash.clone();
    named.hash = good[0].hash.clone();
    // `newContentSha256` covers `chainSeq`, not `prevHash`: only the order is wrong here.
    refused("earlier record", "does not come later", &[by, named]);
}

// ---------------------------------------------------------------------------------------------
// 9C-06
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn t9c06_every_refused_command_exits_non_zero_and_changes_nothing() {
    let f = fix().await;
    f.event(1, &json!({ "note": SECRET })).await;
    f.event(3, &json!({ "note": SECRET })).await;
    let placeholder = f.event_target(2);
    f.owner
        .execute(
            "INSERT INTO platform_event (stream_id, seq, event_id, event_type, schema_version,
                 organization_id, source_type, source_id, correlation_id, occurred_at, payload,
                 disposition)
             VALUES ($1, 2, gen_random_uuid(), 'EXECUTION_STARTED', 1, $2, 'daemon', 'n',
                 gen_random_uuid(), now(), '{}', 'quarantined')",
            &[&f.stream, &f.org],
        )
        .await
        .expect("a placeholder");
    let record = f.record(Some(f.org), json!({ "msg": SECRET })).await;
    let twice = f.record(Some(f.org), json!({ "msg": SECRET })).await;
    let done_event = f.event_target(3);
    // Two redactions, to have targets that are redacted already.
    let mut of = Vec::new();
    for (flag, target) in [
        ("--event", done_event.as_str()),
        ("--audit", twice.as_str()),
    ] {
        let done = f.redact(flag, target).await;
        assert_eq!(done.code, Some(0), "{}", done.shown());
        let new = audit_rows(&f.owner).await.pop().expect("a record");
        let hash: String = new.hash.iter().map(|b| format!("{b:02x}")).collect();
        of.push((new.id, format!("chain_seq {} hash {hash}", new.chain_seq)));
    }
    let own = of[0].0.clone();
    let good = f.event_target(1);
    let missing = f.event_target(9);
    let unknown = Uuid::now_v7().to_string();
    let before = everything(&f.owner).await;

    // Wrong command lines: the valid one with one change. Exit 2, nothing echoed.
    let valid = redact("--audit", &record);
    let with = |at: usize, word: &'static str| {
        let mut words = valid.clone();
        words[at] = word;
        words
    };
    let without = |from: usize, to: usize| {
        let mut words = valid.clone();
        words.drain(from..to);
        words
    };
    let long_ticket = "t".repeat(33);
    let long_word = format!("Ada {}", "a".repeat(41));
    let mut ticket = valid.clone();
    ticket[6] = &long_ticket;
    let mut operator = valid.clone();
    operator[8] = &long_word;
    let usage: Vec<(&str, Vec<&str>)> = vec![
        ("no reason", without(3, 5)),
        ("unknown reason", with(4, "personal_data")),
        ("no ticket", without(5, 7)),
        ("ticket with a space", with(6, "two words")),
        ("ticket too long", ticket),
        ("no operator", without(7, 9)),
        ("empty operator", with(8, "")),
        ("no confirmation", without(9, 10)),
        ("a key as ticket", with(6, "sk-live-abc123")),
        ("a key id as ticket", with(6, "AKIAABCDEFGH1234")),
        ("a token as operator", with(8, "ghp_abcdef123456")),
        ("a token in the operator", with(8, "Ada github_pat_abc123")),
        ("a long word as operator", operator),
    ];
    for (name, words) in &usage {
        let r = run(&f.db.owner_url, words, "", &[]).await;
        assert_eq!(r.code, Some(2), "{name}: {}", r.shown());
        assert!(r.out.is_empty(), "{name}: {}", r.shown());
        for part in ["sk-live", "AKIAABC", "ghp_abc", "github_pat_abc"] {
            assert!(!r.err.contains(part), "{name}: the value is echoed");
        }
        assert!(
            everything(&f.owner).await == before,
            "{name}: something changed"
        );
    }

    // Refused: exit 1.
    let owner = f.db.owner_url.as_str();
    let app = f.db.app_url.as_str();
    let refused: Vec<(&str, &str, Vec<&str>, &str)> = vec![
        ("app role", app, redact("--event", &good), "does not own"),
        (
            "unknown event",
            owner,
            redact("--event", &missing),
            "no such target",
        ),
        (
            "unknown record",
            owner,
            redact("--audit", &unknown),
            "no such target",
        ),
        (
            "redacted event",
            owner,
            redact("--event", &done_event),
            "redacted already",
        ),
        (
            "redacted record",
            owner,
            redact("--audit", &twice),
            "redacted already",
        ),
        (
            "break-glass record",
            owner,
            redact("--audit", &own),
            "data.break_glass record cannot",
        ),
        (
            "placeholder",
            owner,
            redact("--event", &placeholder),
            "quarantine placeholder",
        ),
        ("short value", owner, vec!["search"], "at least 8"),
    ];
    for (name, url, words, why) in &refused {
        // The line on stdin is for `search`; `redact` reads none.
        let r = run(url, words, "1234567\n", &[]).await;
        assert_eq!(r.code, Some(1), "{name}: {}", r.shown());
        assert!(r.out.is_empty(), "{name}: {}", r.shown());
        assert!(
            r.err.starts_with("wb-server break-glass: ") && r.err.contains(why),
            "{name}: wanted `{why}`: {}",
            r.shown()
        );
        assert!(
            !r.err.contains("s3cr3t") && !r.err.contains("1234567"),
            "{name}: content or the value in the error: {}",
            r.shown()
        );
        // A repeated redaction names the record of the first one, for the operator who lost it.
        let first = match *name {
            "redacted event" => Some(&of[0].1),
            "redacted record" => Some(&of[1].1),
            _ => None,
        };
        if let Some(line) = first {
            assert!(
                r.err.contains(line.as_str()),
                "{name}: no `{line}`: {}",
                r.shown()
            );
        }
        assert!(
            everything(&f.owner).await == before,
            "{name}: something changed"
        );
    }
    // The valid line does succeed: each case above failed for its own change.
    let done = f.redact("--audit", &record).await;
    assert_eq!(done.code, Some(0), "{}", done.shown());
}

// ---------------------------------------------------------------------------------------------
// 9C-09
// ---------------------------------------------------------------------------------------------

/// A node of the test with an open session: its id, its boot id (the stream it may write) and the
/// session.
async fn node(w: &World, org: &str) -> (String, String, Session) {
    let token = mint(w, &w.admin, "personal", org).await;
    let (id, identity) = enroll_raw(w, &token, "machine").await;
    let channel = nc::channel(w.server.node_port(), &ca_pem(w).await, Some(&identity))
        .await
        .expect("an issued certificate");
    let boot = Uuid::now_v7().to_string();
    let hello = Body::Hello(pb::Hello {
        protocol_version: 1,
        binary_version: env!("CARGO_PKG_VERSION").to_string(),
        boot_id: boot.clone(),
        capacity: Some(pb::Capacity {
            max_workers: 1,
            ..Default::default()
        }),
        ..Default::default()
    });
    let mut session = Session::open(&channel, vec![hello]).await.expect("Connect");
    match session.next().await {
        Ok(Some(pb::ControlMessage {
            body: Some(Answer::Welcome(_)),
        })) => (id, boot, session),
        other => panic!("a Welcome was expected, got {other:?}"),
    }
}

async fn send(session: &Session, event: &pb::PlatformEvent) {
    let events = vec![event.clone()];
    assert!(
        session
            .send(Body::EventBatch(pb::EventBatch { events }))
            .await,
        "the stream has ended"
    );
}

fn assert_ack(answer: Result<Option<pb::ControlMessage>, tonic::Status>, stream: &str, seq: u64) {
    match answer {
        Ok(Some(pb::ControlMessage {
            body: Some(Answer::EventAck(ack)),
        })) => assert_eq!((ack.stream_id.as_str(), ack.acked_seq), (stream, seq)),
        other => panic!("an EventAck was expected, got {other:?}"),
    }
}

/// The stored form of an event that the daemon sent. Ingest stores a placeholder for an execution
/// that was never dispatched, which cannot be redacted, so the row is seeded.
async fn seed_sent(w: &World, org: &str, node: &str, stream: &str, event: &pb::PlatformEvent) {
    let seq = i64::try_from(event.sequence).expect("sequence");
    w.owner
        .execute(
            "INSERT INTO event_stream (stream_id, kind, organization_id, node_id, last_seq)
             VALUES ($1::text::uuid, 'daemon', $2::text::uuid, $3::text::uuid, $4)
             ON CONFLICT (stream_id) DO UPDATE SET last_seq = $4",
            &[&stream, &org, &node, &seq],
        )
        .await
        .expect("the daemon stream");
    let payload = json!({ "errorInfo": { "message": SECRET } }).to_string();
    w.owner
        .execute(
            "INSERT INTO platform_event (stream_id, seq, event_id, event_type, schema_version,
                 organization_id, node_id, source_type, source_id, correlation_id, occurred_at,
                 payload)
             VALUES ($1::text::uuid, $2, $3::text::uuid, 'EXECUTION_FAILED', 1, $4::text::uuid,
                 $5::text::uuid, 'daemon', $5, gen_random_uuid(), now(), $6::text::jsonb)",
            &[&stream, &seq, &event.event_id, &org, &node, &payload],
        )
        .await
        .expect("the stored event");
}

/// One row per seq, each payload a tombstone, and the server saw a duplicate, not another event.
async fn assert_still_tombstones(w: &World, stream: &str, rows: usize) {
    let sql =
        format!("SELECT payload::text FROM platform_event WHERE stream_id = '{stream}' ORDER BY 1");
    let stored = texts(&w.owner, &sql).await;
    assert_eq!(stored.len(), rows, "rows of the stream");
    for payload in stored {
        let payload: Value = serde_json::from_str(&payload).expect("JSON");
        assert!(is_tombstone(&payload), "the replay brought content back");
    }
    let integrity = "SELECT count(*) FROM audit_record WHERE action LIKE 'event.%'";
    assert_eq!(w.count(integrity).await, 0, "not taken as a duplicate");
}

#[tokio::test(flavor = "multi_thread")]
async fn t9c09_a_replay_of_a_redacted_event_keeps_the_tombstone() {
    let w = world().await;
    let org = org(&w, "replay").await;
    let (node_id, stream, mut session) = node(&w, &org).await;

    // After the redaction.
    let first = nc::event(&node_id, &stream, 1, SECRET);
    seed_sent(&w, &org, &node_id, &stream, &first).await;
    let target = format!("{stream},1");
    let done = run(&w.db.owner_url, &redact("--event", &target), "", &[]).await;
    assert_eq!(done.code, Some(0), "{}", done.shown());
    send(&session, &first).await;
    assert_ack(session.next().await, &stream, 1);
    assert_still_tombstones(&w, &stream, 1).await;

    // While the redaction holds the row and waits for the audit lock.
    let second = nc::event(&node_id, &stream, 2, SECRET);
    seed_sent(&w, &org, &node_id, &stream, &second).await;
    let lock = hold(
        &w.db,
        &format!("SELECT pg_advisory_xact_lock({AUDIT_LOCK})"),
    )
    .await;
    let target = format!("{stream},2");
    let child = spawn(&w.db.owner_url, &redact("--event", &target), &[]);
    wait_for_lock_waiters(&w.owner, 1).await;
    send(&session, &second).await;
    let early = tokio::time::timeout(Duration::from_secs(3), session.next()).await;
    release(lock).await;
    let done = finish(child).await;
    assert_eq!(done.code, Some(0), "{}", done.shown());
    let answer = match early {
        Ok(answer) => answer,
        Err(_) => session.next().await,
    };
    assert_ack(answer, &stream, 2);
    assert_still_tombstones(&w, &stream, 2).await;
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 9C-10: what leaves the process
// ---------------------------------------------------------------------------------------------

/// A TCP proxy before Postgres that keeps the bytes of each direction. The test cluster has no TLS.
struct Tap {
    url: String,
    sent: Arc<Mutex<Vec<u8>>>,
    received: Arc<Mutex<Vec<u8>>>,
    accept: tokio::task::JoinHandle<()>,
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

async fn copy_and_keep(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    kept: Arc<Mutex<Vec<u8>>>,
) {
    let mut buf = vec![0u8; 16 * 1024];
    while let Ok(n @ 1..) = from.read(&mut buf).await {
        kept.lock().unwrap().extend_from_slice(&buf[..n]);
        if to.write_all(&buf[..n]).await.is_err() {
            break;
        }
    }
    let _ = to.shutdown().await;
}

async fn tap(owner_url: &str) -> Tap {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("a proxy port");
    let port = listener.local_addr().expect("an address").port();
    let upstream = postgres_port();
    let url = owner_url.replace(
        &format!("@127.0.0.1:{upstream}"),
        &format!("@127.0.0.1:{port}"),
    );
    assert!(url != owner_url, "{APP_VAR} does not name 127.0.0.1");
    let (sent, received) = (Arc::<Mutex<Vec<u8>>>::default(), Arc::default());
    let (up, down) = (sent.clone(), Arc::clone(&received));
    let accept = tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let server = tokio::net::TcpStream::connect(("127.0.0.1", upstream))
                .await
                .expect("Postgres");
            let (client_read, client_write) = client.into_split();
            let (server_read, server_write) = server.into_split();
            tokio::spawn(copy_and_keep(client_read, server_write, up.clone()));
            tokio::spawn(copy_and_keep(server_read, client_write, Arc::clone(&down)));
        }
    });
    Tap {
        url,
        sent,
        received,
        accept,
    }
}

/// The port of the test cluster, from the URL of `wb_app`.
fn postgres_port() -> u16 {
    let url = std::env::var(APP_VAR).expect(APP_VAR);
    let host = url.split('@').nth(1).expect("a URL with a user");
    let authority = host.split(['/', '?']).next().unwrap_or_default();
    authority
        .rsplit(':')
        .next()
        .and_then(|p| p.parse().ok())
        .expect("a URL with a port")
}

/// The log of the test cluster (`scripts/pg-test-cluster.sh` names the directory).
fn postgres_log() -> String {
    let dir = std::env::var("WB_PG_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join(format!("wb-pg-test-{}", postgres_port())));
    String::from_utf8_lossy(&std::fs::read(dir.join("server.log")).expect("server.log"))
        .into_owned()
}

/// The arguments of a running process.
fn arguments(pid: u32) -> String {
    if cfg!(target_os = "linux") {
        let line = std::fs::read(format!("/proc/{pid}/cmdline")).expect("cmdline");
        String::from_utf8_lossy(&line).replace('\0', " ")
    } else {
        let out = std::process::Command::new("/bin/ps")
            .args(["-o", "command=", "-p", &pid.to_string()])
            .output()
            .expect("ps");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn t9c10_content_and_searched_value_reach_no_output_log_argument_or_statement() {
    // Unique, so that the log of the whole cluster can be searched for it. Every plain,
    // JSON-escaped and URL-encoded form of a seed holds its marker.
    let marker = format!("wbseed{}", Uuid::now_v7().simple());
    let seed = format!("{marker} \"q\"/ü");
    let absent_marker = format!("wbseed{}", Uuid::now_v7().simple());
    let encoded = STANDARD_NO_PAD.encode(&seed.as_bytes()[..30]);
    let forbidden = [marker.as_str(), absent_marker.as_str(), encoded.as_str()];

    let mut f = fix().await;
    f.event(1, &json!({ "note": seed })).await;
    f.event(2, &json!({ "note": seed })).await;
    let record = f.record(Some(f.org), json!({ "msg": seed })).await;
    f.record(Some(f.org), json!({ "msg": "kept" })).await;
    let found = [f.event_target(1), f.event_target(2)];
    // From here on the cluster logs every statement of a new session of this database. The log is
    // of the whole cluster and outlives a run: the proof that it logs looks only at what follows.
    let logged_before = postgres_log().len();
    let superuser = f.db.superuser().await;
    superuser
        .batch_execute(&format!(
            "ALTER DATABASE {} SET log_statement = 'all'",
            f.db.name
        ))
        .await
        .expect("log every statement");
    let database = f.db.name.clone();
    f.db.super_cleanup(&format!("ALTER DATABASE {database} RESET log_statement"));

    let logging = [
        ("WB_LOG", "trace"),
        ("WB_LOG_LEVEL", "trace"),
        ("RUST_LOG", "trace"),
        ("WB_LOG_FORMAT", "json"),
    ];
    let clean = |name: &str, r: &Run| {
        for bad in forbidden {
            assert!(
                !r.out.contains(bad) && !r.err.contains(bad),
                "{name}: the value is in the output"
            );
        }
        for line in r.out.lines().chain(r.err.lines()) {
            assert!(
                !line.trim_start().starts_with('{'),
                "{name}: a log line: {}",
                r.shown()
            );
        }
    };
    let clean_bytes = |name: &str, what: &str, bytes: &[u8]| {
        for bad in forbidden {
            assert!(
                !holds_bytes(bytes, bad),
                "{name}: the value is in the {what}"
            );
        }
    };
    let waiting_is_clean = async |name: &str, pid: u32| {
        let args = arguments(pid);
        assert!(args.contains("break-glass"), "{name}: not the command");
        clean_bytes(name, "process arguments", args.as_bytes());
        let sql = "SELECT query FROM pg_stat_activity WHERE datname = current_database() \
                   AND usename = 'wb_owner' AND pid <> pg_backend_pid()";
        let queries = texts(&f.owner, sql).await;
        assert!(!queries.is_empty(), "{name}: no statement to look at");
        clean_bytes(name, "pg_stat_activity", queries.join("\n").as_bytes());
    };

    // Redactions: of an event, and of a record that waits for the audit lock while looked at.
    let proxy = tap(&f.db.owner_url).await;
    let target = f.event_target(1);
    let done = run(&proxy.url, &redact("--audit", &record), "", &logging).await;
    assert_eq!(done.code, Some(0), "{}", done.shown());
    assert!(done.err.is_empty(), "stderr of a success: {}", done.shown());
    clean("redact a record", &done);

    let lock = hold(
        &f.db,
        &format!("SELECT pg_advisory_xact_lock({AUDIT_LOCK})"),
    )
    .await;
    let child = spawn(&proxy.url, &redact("--event", &target), &logging);
    wait_for_lock_waiters(&f.owner, 1).await;
    waiting_is_clean("redact", child.id().expect("running")).await;
    release(lock).await;
    let done = finish(child).await;
    assert_eq!(done.code, Some(0), "{}", done.shown());
    assert!(done.err.is_empty(), "stderr of a success: {}", done.shown());
    clean("redact an event", &done);

    // A refused redaction, and one whose audit write the database refuses.
    let again = run(&proxy.url, &redact("--event", &target), "", &logging).await;
    assert_eq!(again.code, Some(1), "{}", again.shown());
    clean("redacted already", &again);
    f.owner
        .batch_execute(
            "CREATE FUNCTION no_audit() RETURNS trigger LANGUAGE plpgsql AS
             $$ BEGIN RAISE EXCEPTION 'no'; END $$;
             CREATE TRIGGER no_audit BEFORE INSERT ON audit_record
             FOR EACH ROW EXECUTE FUNCTION no_audit()",
        )
        .await
        .expect("a trigger that refuses");
    let second = f.event_target(2);
    let failed = run(&proxy.url, &redact("--event", &second), "", &logging).await;
    assert_eq!(failed.code, Some(1), "{}", failed.shown());
    clean("failed redaction", &failed);
    f.owner
        .batch_execute("DROP TRIGGER no_audit ON audit_record")
        .await
        .expect("drop");

    // What a redaction sends, and what it reads: the old content is not even selected.
    clean_bytes("redact", "bytes sent", &proxy.sent.lock().unwrap());
    clean_bytes("redact", "bytes read", &proxy.received.lock().unwrap());
    assert!(
        holds_bytes(&proxy.sent.lock().unwrap(), "wb.break_glass"),
        "the proxy saw no redaction"
    );
    drop(proxy);

    // Searches: one that finds (watched while it waits), one that finds nothing.
    let proxy = tap(&f.db.owner_url).await;
    let lock = hold(&f.db, "LOCK TABLE audit_record IN ACCESS EXCLUSIVE MODE").await;
    let mut child = spawn(&proxy.url, &["search"], &logging);
    feed(&mut child, &format!("{seed}\n")).await;
    wait_for_lock_waiters(&f.owner, 1).await;
    waiting_is_clean("search", child.id().expect("running")).await;
    release(lock).await;
    let hit = finish(child).await;
    assert_eq!(hit.code, Some(0), "{}", hit.shown());
    assert!(hit.err.is_empty(), "stderr of a success: {}", hit.shown());
    clean("search", &hit);
    assert_eq!(
        places(&hit.out),
        [format!("event {}", found[1])],
        "{}",
        hit.shown()
    );
    let miss = run(
        &proxy.url,
        &["search"],
        &format!("{absent_marker}\n"),
        &logging,
    )
    .await;
    assert_eq!(miss.code, Some(0), "{}", miss.shown());
    clean("search without a hit", &miss);
    clean_bytes("search", "bytes sent", &proxy.sent.lock().unwrap());
    // The rows the search reads hold the seed: the proxy does see such bytes.
    assert!(
        holds_bytes(&proxy.received.lock().unwrap(), &marker),
        "the proxy cannot see the seed at all"
    );

    let log = postgres_log();
    assert!(
        log.get(logged_before..)
            .is_some_and(|new| new.contains("wb.break_glass")),
        "the server log holds no statement of the command"
    );
    clean_bytes("all runs", "server log of Postgres", log.as_bytes());
}

// ---------------------------------------------------------------------------------------------
// 9C-11
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn t9c11_a_redaction_prints_the_new_record_the_rotation_and_what_it_left() {
    let f = fix().await;
    f.event(1, &json!({ "note": SECRET })).await;
    let record = f.record(Some(f.org), json!({ "msg": SECRET })).await;
    for (flag, target, shown) in [
        ("--event", f.event_target(1), "event"),
        ("--audit", record, "audit"),
    ] {
        let done = f.redact(flag, &target).await;
        assert_eq!(done.code, Some(0), "{}", done.shown());
        let new = audit_rows(&f.owner).await.pop().expect("a record");
        let hash: String = new.hash.iter().map(|b| format!("{b:02x}")).collect();
        let lines: Vec<&str> = done.out.lines().collect();
        for want in [
            format!("redacted {shown} {target}"),
            format!(
                "audit record of it: chain_seq {} hash {hash}",
                new.chain_seq
            ),
            "Keep these two values outside the database.".into(),
            "Not changed by this command:".into(),
        ] {
            assert!(
                lines.contains(&want.as_str()),
                "no `{want}`: {}",
                done.shown()
            );
        }
        assert!(
            lines.iter().any(|l| l.starts_with("Rotate the secret now")),
            "{}",
            done.shown()
        );
        let left: Vec<&str> = lines
            .iter()
            .copied()
            .filter(|l| l.starts_with("- "))
            .collect();
        assert_eq!(left.len(), 8, "{}", done.shown());
        // "What break-glass removes and what it cannot" of the spec.
        for copy in [
            "policy snapshots",
            "other tables",
            "quarantine",
            "split",
            "spool",
            "logs",
            "exports",
            "backups",
            "WAL",
            "read already",
        ] {
            assert!(
                left.iter().any(|l| l.contains(copy)),
                "the list does not name `{copy}`: {}",
                done.shown()
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// 9C-12 and 9C-13
// ---------------------------------------------------------------------------------------------

/// `search` at a terminal: waits for the prompt and for echo to be off, types `value`, and returns
/// the exit code and everything the terminal showed.
async fn search_at_a_terminal(url: &str, value: &str) -> (Option<i32>, String) {
    let dir = repo_file("target/o_break_glass").join(Uuid::now_v7().to_string());
    std::fs::create_dir_all(&dir).expect("a directory");
    let tty_file = dir.join("tty");
    let before = dir.join("stty");
    let shell = r#"stty -a > "$STTY_BEFORE"; tty > "$TTY_FILE"; exec "$WB_BIN" break-glass search"#;
    let mut command = Command::new("/usr/bin/script");
    if cfg!(target_os = "linux") {
        command.args(["-qec", shell, "/dev/null"]);
    } else {
        command.args(["-q", "/dev/null", "/bin/sh", "-c", shell]);
    }
    let mut child = command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("SHELL", "/bin/sh")
        .env("TTY_FILE", &tty_file)
        .env("STTY_BEFORE", &before)
        .env("WB_BIN", server_bin())
        .env(URL_VAR, url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("/usr/bin/script");
    let mut keyboard = child.stdin.take().expect("stdin");
    let mut screen = child.stdout.take().expect("stdout");
    let mut shown = Vec::new();
    tokio::time::timeout(SOON, async {
        let mut buf = [0u8; 4096];
        while !holds_bytes(&shown, PROMPT) {
            let n = screen.read(&mut buf).await.expect("the terminal");
            assert!(n > 0, "the command ended without a prompt");
            shown.extend_from_slice(&buf[..n]);
        }
    })
    .await
    .expect("the prompt in time");
    // This terminal echoes until the command turns it off; else the proof below is empty.
    let before = std::fs::read_to_string(&before).expect("the first terminal settings");
    assert!(
        before.split_whitespace().any(|w| w == "echo"),
        "the terminal does not echo to begin with"
    );
    // Typed before the echo is off, the terminal would show it: wait, do not guess.
    let tty = std::fs::read_to_string(&tty_file).expect("the terminal name");
    a_common::poll("the terminal stops echoing", SOON, || async {
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", r#"stty -a < "$1""#, "sh", tty.trim()])
            .output()
            .expect("stty");
        String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .any(|w| w == "-echo")
    })
    .await;
    keyboard
        .write_all(format!("{value}\n").as_bytes())
        .await
        .expect("type the value");
    tokio::time::timeout(SOON, screen.read_to_end(&mut shown))
        .await
        .expect("the search ends in time")
        .expect("the terminal");
    let status = tokio::time::timeout(SOON, child.wait())
        .await
        .expect("script ends")
        .expect("wait");
    drop(keyboard);
    let _ = std::fs::remove_dir_all(&dir);
    (
        status.code(),
        String::from_utf8_lossy(&shown).replace('\r', ""),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn t9c12_search_lists_exactly_the_places_that_hold_the_value_or_a_form_of_it() {
    let f = fix().await;
    let once = |s: &str| {
        let quoted = Value::from(s).to_string();
        quoted[1..quoted.len() - 1].to_owned()
    };
    let url: String = SECRET
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    let lower_url = url
        .split('%')
        .enumerate()
        .map(|(i, part)| {
            if i == 0 {
                part.to_owned()
            } else {
                format!("{}{}", part[..2].to_lowercase(), &part[2..])
            }
        })
        .collect::<Vec<_>>()
        .join("%");
    assert!(url != lower_url && url.contains('%'));
    let found = [
        json!({ "a": [1, { "b": format!("x {SECRET} y") }] }),
        json!({ SECRET: 1 }),
        json!({ "b64": STANDARD_NO_PAD.encode(format!("x{SECRET}tail")) }),
        json!({ "b64url": URL_SAFE_NO_PAD.encode(format!("xy{SECRET}tail")) }),
        json!({ "url": format!("https://h/?q={url}") }),
        json!({ "url": lower_url }),
        // JSON inside a string: the value escaped once, and twice.
        json!({ "arguments": json!({ "token": SECRET }).to_string() }),
        json!({ "arguments": json!({ "raw": json!({ "token": SECRET }).to_string() }).to_string() }),
    ];
    // What must not be listed: a part, two halves, another case.
    let others = [
        json!({ "a": "s3cr3t/zz9" }),
        json!({ "a": "s3cr3t/zz9 \"q\"", "b": "+ü>?~~" }),
        json!({ "a": SECRET.to_uppercase() }),
    ];
    assert!(once(SECRET) != SECRET && once(&once(SECRET)) != once(SECRET));
    let mut expected = Vec::new();
    let mut seq = 0;
    for payload in &found {
        seq += 1;
        f.event(seq, payload).await;
        expected.push(format!("event {}", f.event_target(seq)));
    }
    for payload in &others {
        seq += 1;
        f.event(seq, payload).await;
    }
    // More than one page of events between, and a hit in the last row.
    f.owner
        .execute(
            "INSERT INTO platform_event (stream_id, seq, event_id, event_type, schema_version,
                 organization_id, source_type, source_id, correlation_id, occurred_at, payload)
             SELECT $1, n, gen_random_uuid(), 'EXECUTION_STARTED', 1, $2, 'platform', 'cp',
                 gen_random_uuid(), now(), '{}' FROM generate_series(100, 700) n",
            &[&f.stream, &f.org],
        )
        .await
        .expect("filler events");
    f.event(701, &json!({ "last": SECRET })).await;
    expected.push(format!("event {}", f.event_target(701)));
    for details in [
        json!({ "msg": SECRET }),
        json!({ "msg": "s3cr3t" }),
        json!({ SECRET: null }),
        json!({ "msg": json!({ "v": SECRET }).to_string() }),
    ] {
        let held = details != json!({ "msg": "s3cr3t" });
        let id = f.record(Some(f.org), details).await;
        if held {
            expected.push(format!("audit {id}"));
        }
    }

    // From one line of standard input.
    let piped = search(&f.db.owner_url, SECRET).await;
    assert_eq!(piped.code, Some(0), "{}", piped.shown());
    assert!(piped.err.is_empty(), "{}", piped.shown());
    assert_eq!(places(&piped.out), expected, "{}", piped.shown());
    let after = &piped.out.lines().collect::<Vec<_>>()[expected.len()..];
    assert!(
        after[0].starts_with(&format!("{} found. ", expected.len())),
        "{}",
        piped.shown()
    );
    let note = after.join(" ");
    assert!(
        note.contains("split") && note.contains("not searched"),
        "{}",
        piped.shown()
    );
    assert!(
        !piped.out.contains("s3cr3t"),
        "the value or content is printed"
    );

    // Typed at the prompt: the same places, and the terminal never shows the value.
    let (code, screen) = search_at_a_terminal(&f.db.owner_url, SECRET).await;
    let hidden = screen.replace("s3cr3t", "<seed>");
    assert_eq!(code, Some(0), "{hidden}");
    assert!(screen.contains(PROMPT), "{hidden}");
    assert!(
        !screen.contains("s3cr3t"),
        "the terminal shows the typed value: {hidden}"
    );
    let shown: Vec<String> = places(&screen.replace(PROMPT, "\n"));
    assert_eq!(shown, expected, "{hidden}");
}

#[tokio::test(flavor = "multi_thread")]
async fn t9c13_a_search_changes_no_stored_row() {
    let f = fix().await;
    f.event(1, &json!({ "note": SECRET })).await;
    f.event(2, &json!({ "note": "other" })).await;
    f.record(Some(f.org), json!({ "msg": SECRET })).await;
    let before = everything(&f.owner).await;
    for (value, count) in [(SECRET, "2 found."), ("stored nowhere", "0 found.")] {
        let r = search(&f.db.owner_url, value).await;
        assert_eq!(r.code, Some(0), "{}", r.shown());
        assert!(r.out.contains(count), "the search searched: {}", r.shown());
        assert!(
            everything(&f.owner).await == before,
            "a stored row changed or was added"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Behaviour of the contract without an id of its own
// ---------------------------------------------------------------------------------------------

/// Contract 2.8 step 1: `lock_timeout` 30 s, for the row of the target and for the audit lock.
#[tokio::test(flavor = "multi_thread")]
async fn a_redaction_gives_up_on_a_held_lock_after_30_seconds_and_changes_nothing() {
    let f = fix().await;
    f.event(1, &json!({ "note": SECRET })).await;
    let record = f.record(Some(f.org), json!({ "msg": SECRET })).await;
    let before = everything(&f.owner).await;
    let stream = f.stream;
    let row = hold(
        &f.db,
        &format!("SELECT 1 FROM platform_event WHERE stream_id = '{stream}' FOR UPDATE"),
    )
    .await;
    let audit = hold(
        &f.db,
        &format!("SELECT pg_advisory_xact_lock({AUDIT_LOCK})"),
    )
    .await;
    let started = Instant::now();
    let target = f.event_target(1);
    let (event, other) = tokio::join!(f.redact("--event", &target), f.redact("--audit", &record));
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_secs(29),
        "ended after {waited:?}, the limit is 30 s"
    );
    for r in [event, other] {
        assert_eq!(r.code, Some(1), "{}", r.shown());
        assert!(r.out.is_empty() && r.err.contains("55P03"), "{}", r.shown());
    }
    release(row).await;
    release(audit).await;
    assert!(everything(&f.owner).await == before, "something changed");
}

/// Rows committed while a search runs do not make it miss or repeat a row that was there.
#[tokio::test(flavor = "multi_thread")]
async fn a_search_lists_the_old_places_once_when_rows_are_written_while_it_runs() {
    let f = fix().await;
    f.event(1, &json!({ "note": SECRET })).await;
    let record = f.record(Some(f.org), json!({ "msg": SECRET })).await;
    // Holds the search at its audit page, after the events.
    let lock = hold(&f.db, "LOCK TABLE audit_record IN ACCESS EXCLUSIVE MODE").await;
    let mut child = spawn(&f.db.owner_url, &["search"], &[]);
    feed(&mut child, &format!("{SECRET}\n")).await;
    wait_for_lock_waiters(&f.owner, 1).await;
    let waits = "SELECT query FROM pg_stat_activity WHERE datname = current_database() \
                 AND wait_event_type = 'Lock'";
    assert!(
        f.texts(waits).await[0].contains("FROM public.audit_record"),
        "the search waits somewhere else"
    );
    f.event(2, &json!({ "note": SECRET })).await;
    lock.batch_execute(
        "INSERT INTO audit_record (id, chain_seq, actor_type, action, target_type, outcome,
             prev_hash, hash)
         VALUES (gen_random_uuid(), 1000, 'system', 'test.action', 'test', 'success',
             decode(repeat('00', 32), 'hex'), decode(repeat('11', 32), 'hex'));
         COMMIT",
    )
    .await
    .expect("a row written during the search");
    let r = finish(child).await;
    assert_eq!(r.code, Some(0), "{}", r.shown());
    let listed = places(&r.out);
    for old in [
        format!("event {}", f.event_target(1)),
        format!("audit {record}"),
    ] {
        assert_eq!(
            listed.iter().filter(|p| **p == old).count(),
            1,
            "{old}: {}",
            r.shown()
        );
    }
    assert!(
        r.out.contains(&format!("{} found.", listed.len())),
        "{}",
        r.shown()
    );
}
