//! WB-009 part B, time limits on database work (task B-02): 9B-03, 9B-04, 9B-05, 9B-08 and the
//! `db_limit_off` line, against the real `wb-server serve`. 9B-01, 02, 06 and 07 are proven by
//! `wb-store/tests/store_limits.rs` and unit tests.
//!
//! The database that does not answer is a lock the owner holds, or the TCP relay between the server
//! and Postgres, which holds bytes. The limits are the ones of the product (15 s, 20 s), so each
//! test waits for one of them; they run side by side.
//!
//! ```text
//! cargo build -p wb-server --features failpoints --target-dir target/wb-acceptance
//! eval "$(scripts/pg-test-cluster.sh env)"
//! cargo test -p wb-acceptance --test o_limits
//! ```

mod a_common;
mod b_common;
mod n_common;
mod support;

use std::time::{Duration, Instant};

use b_common::*;
use n_common::*;
use serde_json::{Value, json};
use support::db::{APP_VAR, Session as Sql};
use support::node_client::{self as nc, ClientId, Session};
use support::relay::Relay;
use wb_proto::pb;
use wb_proto::pb::control_message::Body as Answer;
use wb_proto::pb::daemon_message::Body;

/// Longest wait for anything: above the sweeper limit of 20 s, with room for a slow runner.
const SOON: Duration = Duration::from_secs(45);

/// Above `statement_timeout` (15 s), below the request limit of the server (30 s).
const ANSWER: Duration = Duration::from_secs(27);

/// The advisory key of the audit chain (`wb-store/src/audit.rs`, the bytes of `wb_audit`).
const AUDIT_LOCK: i64 = 0x7762_5f61_7564_6974;

/// The statements of the server that wait for a lock in the database of this test.
const WAITING: &str = "SELECT count(DISTINCT l.pid) FROM pg_locks l JOIN pg_stat_activity a \
    ON a.pid = l.pid WHERE NOT l.granted AND a.datname = current_database() \
    AND a.usename = 'wb_app'";

/// An owner session that holds what `lock` takes, until `ROLLBACK`.
async fn holding(w: &World, lock: &str) -> Sql {
    let sql = w.db.owner().await;
    sql.batch_execute(&format!("BEGIN; {lock}"))
        .await
        .unwrap_or_else(|e| panic!("cannot run {lock}: {e}"));
    sql
}

async fn release(lock: Sql) {
    lock.batch_execute("ROLLBACK").await.expect("unlock");
}

async fn waiting(w: &World, statements: i64) {
    poll(
        &format!("{statements} statements of the server to wait for a lock"),
        SOON,
        || async { w.count(WAITING).await == statements },
    )
    .await;
}

/// The log lines of one `kind` the server wrote so far.
fn logged(w: &World, kind: &str) -> Vec<Value> {
    let mut lines = Vec::new();
    for file in std::fs::read_dir(w.server.log_dir()).expect("log directory") {
        let path = file.expect("a log file").path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with("server-") && name.ends_with(".stdout.log") {
            let text = std::fs::read_to_string(&path).expect("stdout is UTF-8");
            lines.extend(
                text.lines()
                    .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                    .filter(|v| v["kind"] == kind),
            );
        }
    }
    lines
}

/// A node of the test with an open session: its id, its boot id (the stream it may write) and the
/// session.
async fn node(w: &World, org: &str) -> (String, String, Session) {
    let token = mint(w, &w.admin, "personal", org).await;
    let (id, identity): (String, ClientId) = enroll_raw(w, &token, "machine").await;
    let channel = nc::channel(w.server.node_port(), &ca_pem(w).await, Some(&identity))
        .await
        .expect("an issued certificate");
    let boot = uuid::Uuid::now_v7().to_string();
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

/// 9B-03: a statement that waits for a row lock is ended by Postgres, while the lock is still held.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t9b03_postgres_ends_a_statement_that_waits_too_long() {
    let w = b_common::world().await;
    let (user, _) = w.user("held").await;
    let lock = holding(
        &w,
        &format!("SELECT 1 FROM app_user WHERE id = '{user}' FOR UPDATE"),
    )
    .await;
    let asked = Instant::now();
    let path = format!("{API}/users/{user}/disable");
    let request = w.admin.post(&path).timeout(ANSWER).send();
    let watch = async {
        waiting(&w, 1).await;
        waiting(&w, 0).await;
        asked.elapsed()
    };
    let (answered, gone) = tokio::join!(request, watch);
    assert!(
        gone >= Duration::from_secs(14),
        "ended after {gone:?}, not by the limit of 15 s"
    );
    assert_eq!(status(&answered), 500, "{}", answered.text());
    release(lock).await;
    let stored = texts(
        &w.owner,
        &format!("SELECT status FROM app_user WHERE id = '{user}'"),
    )
    .await;
    assert_eq!(stored, ["active"], "the change was stored");
    assert!(logged(&w, "db_limit_off").is_empty());
    w.server.finish().await;
}

/// 9B-04: four batches wait for a lock; after their limit nothing of them is stored, also once the
/// lock is free.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t9b04_batches_that_pass_their_limit_store_nothing() {
    let w = n_common::world().await;
    let org = org(&w, "b04").await;
    let mut nodes = Vec::new();
    for _ in 0..4 {
        nodes.push(node(&w, &org).await);
    }
    let lock = holding(&w, "LOCK TABLE platform_event IN EXCLUSIVE MODE").await;
    let mut streams = Vec::new();
    for (id, stream, session) in &mut nodes {
        let events = (1..=3)
            .map(|seq| nc::event(id, stream, seq, "an invented error"))
            .collect();
        assert!(
            session
                .send(Body::EventBatch(pb::EventBatch { events }))
                .await,
            "the stream has ended"
        );
        streams.push(format!("'{stream}'"));
    }
    waiting(&w, 4).await;
    // The lock stays: only a limit ends the four statements.
    waiting(&w, 0).await;
    release(lock).await;
    for (_, _, session) in &mut nodes {
        match session.next().await {
            Err(_) => {}
            Ok(other) => panic!("no acknowledgement may come, got {other:?}"),
        }
    }
    let streams = streams.join(",");
    for table in ["platform_event", "event_stream"] {
        let sql = format!("SELECT count(*) FROM {table} WHERE stream_id IN ({streams})");
        assert_eq!(w.count(&sql).await, 0, "rows in {table}");
    }
    w.server.finish().await;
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

/// 9B-05: a sweeper tick that gets no answer ends at its limit, while the database is still silent,
/// and a later tick marks the silent node.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t9b05_the_sweeper_goes_on_after_a_silent_database() {
    let postgres = postgres_port();
    let relay = Relay::start(postgres).await;
    let through = relay.port();
    let w = b_common::world_with(|o| {
        let url = o
            .app_url
            .replacen(&format!(":{postgres}/"), &format!(":{through}/"), 1);
        assert_ne!(url, o.app_url, "the URL does not go through the relay");
        o.env("WB_DATABASE_URL", &url)
            .env("WB_LEASE_HEARTBEATS", "5")
    })
    .await;
    let org = org(&w, "b05").await;
    let (id, _, session) = node(&w, &org).await;
    drop(session);
    let state = format!("SELECT status FROM execution_node WHERE id = '{id}'");
    assert_eq!(texts(&w.owner, &state).await, ["online"]);

    // The only work on the table now is the sweeper: hold its statement, silence the connection,
    // then let Postgres answer into the silence.
    let lock = holding(&w, "LOCK TABLE execution_node IN ACCESS EXCLUSIVE MODE").await;
    waiting(&w, 1).await;
    relay.silence();
    release(lock).await;
    poll("the tick to end at its limit", SOON, || async {
        logged(&w, "node_sweep_failed")
            .iter()
            .any(|line| line["error"] == "no answer within the time limit")
    })
    .await;
    assert_eq!(texts(&w.owner, &state).await, ["online"]);

    relay.restore();
    poll("the silent node to be `unreachable`", SOON, || async {
        texts(&w.owner, &state).await == ["unreachable"]
    })
    .await;
    w.server.finish().await;
}

/// 9B-08: with the audit lock held, a state change answers 500 and stores nothing, and the record
/// of a refusal that is lost leaves an `audit_failed` line.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t9b08_a_held_audit_lock_fails_the_change_and_logs_the_lost_record() {
    let w = b_common::world().await;
    // Two users: a second refusal of the same one is not audited for a while.
    let (first, control) = w.user("control").await;
    let (_, refused) = w.user("refused").await;
    let r = create_org(&control, "b08-control").await;
    assert_eq!(status(&r), 403, "{}", r.text());
    let action = texts(
        &w.owner,
        &format!(
            "SELECT action FROM audit_record WHERE actor_id = '{first}' AND outcome = 'denied'"
        ),
    )
    .await;
    assert_eq!(action.len(), 1, "the control refusal is audited");
    let records = audit_total(&w.owner).await;

    let lock = holding(&w, &format!("SELECT pg_advisory_xact_lock({AUDIT_LOCK})")).await;
    let create = |slug: &str| json!({"slug": slug, "name": slug});
    let path = format!("{API}/organizations");
    let (change, denial) = tokio::join!(
        w.admin
            .post(&path)
            .json(&create("b08-change"))
            .timeout(ANSWER)
            .send(),
        refused
            .post(&path)
            .json(&create("b08-refused"))
            .timeout(ANSWER)
            .send(),
    );
    assert_eq!(status(&change), 500, "{}", change.text());
    assert_eq!(status(&denial), 500, "{}", denial.text());
    release(lock).await;

    let orgs = "SELECT count(*) FROM organization WHERE slug LIKE 'b08-%'";
    assert_eq!(w.count(orgs).await, 0, "the change was stored");
    assert_eq!(audit_total(&w.owner).await, records, "a record was written");
    let lines = logged(&w, "audit_failed");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["action"], action[0].as_str());
    assert_eq!(lines[0]["level"], "error");

    // With the lock free the same change goes through.
    let r = create_org(&w.admin, "b08-change").await;
    assert_eq!(status(&r), 201, "{}", r.text());
    w.server.finish().await;
}

/// 2.4: a URL may turn a limit off, and the start says which one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_url_that_turns_a_limit_off_is_warned_about_at_start() {
    let w = b_common::world_with(|o| {
        let separator = if o.app_url.contains('?') { '&' } else { '?' };
        let url = format!("{}{separator}options=-c%20statement_timeout%3D0", o.app_url);
        o.env("WB_DATABASE_URL", &url)
    })
    .await;
    let lines = logged(&w, "db_limit_off");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["name"], "statement_timeout");
    assert_eq!(lines[0]["level"], "warn");
    w.server.finish().await;
}
