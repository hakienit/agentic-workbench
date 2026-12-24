//! Audit append (WB-003 task B-04): the hash chain under concurrency, rollback, listing, failpoint.
//!
//! Needs the throwaway cluster of `scripts/pg-test-cluster.sh` and FAILS without it. Each test has
//! its own database (`common::TestDb`), dropped by its `Drop`.

#[expect(
    dead_code,
    reason = "shared helper module; each test file uses a part of it"
)]
mod common;

use std::sync::Arc;
use std::time::Duration;

use common::TestDb;
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use wb_domain::entity::{ActorType, AuditOutcome};
use wb_store::audit::{self, AuditRow, NewAudit};
use wb_store::db::{begin, commit};
use wb_store::{Db, StoreError, break_glass, migrate};

// Every test is `multi_thread`: a dropped `Db` closes its connections on the runtime's workers, and
// `TestDb::drop` blocks the test thread, so on a current-thread runtime the `wb_app` sessions would
// outlive it and `DROP DATABASE` would fail.
async fn setup(pool: usize) -> (TestDb, Db) {
    let t = TestDb::create().await;
    migrate(&t.owner_url).await.expect("migrate");
    let db = Db::connect(&t.app_url, pool).await.expect("connect");
    (t, db)
}

/// A query that was dropped before its answer is not handed to the next caller.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_with_a_dropped_query_is_not_handed_out_again() {
    let (t, db) = setup(1).await;
    let owner = t.owner().await;
    owner
        .batch_execute("BEGIN; LOCK TABLE audit_record IN ACCESS EXCLUSIVE MODE")
        .await
        .expect("lock");
    let conn = db.client().await.expect("connection");
    let stuck = conn.query("SELECT 1 FROM audit_record", &[]);
    let waited = tokio::time::timeout(Duration::from_millis(500), stuck).await;
    assert!(waited.is_err(), "the query waits for the lock");
    drop(conn);
    // The lock is still held: only another connection answers.
    let next = tokio::time::timeout(Duration::from_secs(10), db.ping()).await;
    next.expect("not behind the dropped query").expect("ping");
    owner.batch_execute("ROLLBACK").await.expect("unlock");
}

fn rec(action: &str, details: serde_json::Value) -> NewAudit<'_> {
    NewAudit {
        organization_id: None,
        actor_type: ActorType::System,
        actor_id: None,
        action,
        target_type: "installation",
        target_id: None,
        outcome: AuditOutcome::Success,
        correlation_id: None,
        details,
        client_ip: None,
    }
}

/// The rule of ADR-0020 written out here, not taken from the store: SHA-256(prev_hash || canonical JSON).
fn hash_of(r: &AuditRow) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(&r.prev_hash);
    h.update(audit::canonical_json(r));
    h.finalize().to_vec()
}

fn content_sha256(r: &AuditRow) -> serde_json::Value {
    let digest = Sha256::digest(audit::canonical_json(r));
    json!(
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

/// Exactly the three keys of a tombstone (WB-009 2.6).
fn is_tombstone(v: &serde_json::Value) -> bool {
    let at_is_a_time = |at: &str| {
        let pattern = b"0000-00-00T00:00:00.000000Z";
        at.len() == pattern.len()
            && at.bytes().zip(pattern).all(|(c, p)| match p {
                b'0' => c.is_ascii_digit(),
                p => c == *p,
            })
    };
    v.as_object().is_some_and(|o| {
        o.len() == 3
            && o.get("redacted_by_break_glass") == Some(&json!(true))
            && o.get("at")
                .and_then(|at| at.as_str())
                .is_some_and(at_is_a_time)
            && matches!(
                o.get("reason").and_then(|r| r.as_str()),
                Some("secret_leaked" | "secret_suspected")
            )
    })
}

/// Every link of the chain, recomputed from the rows as the database holds them, with the rule of
/// ADR-0028 for a redacted record (WB-009 2.6).
fn check_chain(rows_ascending: &[AuditRow]) -> Result<(), String> {
    let mut prev = vec![0u8; 32];
    for (i, r) in rows_ascending.iter().enumerate() {
        let fail = |why: &str| Err(format!("record {}: {why}", r.chain_seq));
        if r.chain_seq != i as i64 + 1 {
            return fail("chain_seq has a gap");
        }
        if r.prev_hash != prev {
            return fail("does not link to the one before");
        }
        prev = r.hash.clone();
        let naming: Vec<&AuditRow> = rows_ascending
            .iter()
            .filter(|x| {
                x.action == "data.break_glass"
                    && x.target_type == "audit_record"
                    && x.target_id == Some(r.id.to_string())
            })
            .collect();
        if r.hash == hash_of(r) {
            // The reverse rule: a named record that is no tombstone got its old content back.
            if !naming.is_empty() && !is_tombstone(&r.details) {
                return fail("is named by a break-glass record and is no tombstone");
            }
            continue;
        }
        if !is_tombstone(&r.details) {
            return fail("hash does not recompute");
        }
        let [one] = naming.as_slice() else {
            return fail("not exactly one break-glass record names it");
        };
        if one.chain_seq <= r.chain_seq
            || one.outcome != AuditOutcome::Success
            || one.hash != hash_of(one)
        {
            return fail("the break-glass record is not a later, successful, intact one");
        }
        if one.details["newContentSha256"] != content_sha256(r) {
            return fail("is not the record that was stored by the redaction");
        }
    }
    Ok(())
}

fn assert_chain(rows_ascending: &[AuditRow]) {
    assert_eq!(check_chain(rows_ascending), Ok(()));
}

async fn all_ascending(db: &Db) -> Vec<AuditRow> {
    let conn = db.client().await.unwrap();
    let mut rows = audit::list_audit(&conn, None, 1000).await.unwrap();
    rows.reverse();
    rows
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn twenty_concurrent_appends_give_consecutive_seq_and_a_linked_chain() {
    let (_t, db) = setup(20).await;
    let db = Arc::new(db);
    let tasks: Vec<_> = (0..20)
        .map(|i| {
            let db = Arc::clone(&db);
            tokio::spawn(async move {
                let mut conn = db.client().await.unwrap();
                let tx = begin(&mut conn).await.unwrap();
                let row = audit::append(&tx, &rec("test.concurrent", json!({"i": i})))
                    .await
                    .unwrap();
                commit(tx).await.unwrap();
                row.chain_seq
            })
        })
        .collect();
    let mut seqs = Vec::new();
    for t in tasks {
        seqs.push(t.await.unwrap());
    }
    seqs.sort_unstable();
    assert_eq!(seqs, (1..=20).collect::<Vec<i64>>());
    let rows = all_ascending(&db).await;
    assert_eq!(rows.len(), 20);
    assert_chain(&rows);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rolled_back_append_consumes_no_chain_seq() {
    let (_t, db) = setup(4).await;
    let mut conn = db.client().await.unwrap();
    {
        let tx = begin(&mut conn).await.unwrap();
        let lost = audit::append(&tx, &rec("test.lost", json!({})))
            .await
            .unwrap();
        assert_eq!(lost.chain_seq, 1);
        // dropped without commit: rollback
    }
    let tx = begin(&mut conn).await.unwrap();
    let kept = audit::append(&tx, &rec("test.kept", json!({})))
        .await
        .unwrap();
    commit(tx).await.unwrap();
    assert_eq!(kept.chain_seq, 1, "the rolled-back record left no gap");
    assert_eq!(kept.prev_hash, vec![0u8; 32]);
    let rows = all_ascending(&db).await;
    assert_eq!(rows.len(), 1);
    assert_chain(&rows);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn appended_row_equals_the_stored_row_and_its_hash_recomputes() {
    let (_t, db) = setup(4).await;
    let mut conn = db.client().await.unwrap();
    let org = Uuid::now_v7();
    let actor = Uuid::now_v7();
    let corr = Uuid::now_v7();
    let tx = begin(&mut conn).await.unwrap();
    // No organization row is needed: `audit_record.organization_id` has no foreign key.
    let first = audit::append(&tx, &rec("test.first", json!({"n": 1})))
        .await
        .unwrap();
    let second = audit::append(
        &tx,
        &NewAudit {
            organization_id: Some(org),
            actor_type: ActorType::User,
            actor_id: Some(actor),
            target_type: "app_user",
            target_id: Some("t-1".into()),
            outcome: AuditOutcome::Denied,
            correlation_id: Some(corr),
            client_ip: Some("2001:db8::1".parse().unwrap()),
            ..rec(
                "test.second",
                json!({"s": "é\"", "b": true, "z": null, "l": [3, 1], "o": {"y": 2, "x": 1}}),
            )
        },
    )
    .await
    .unwrap();
    commit(tx).await.unwrap();

    assert_eq!((first.chain_seq, second.chain_seq), (1, 2));
    assert_eq!(second.prev_hash, first.hash);
    let rows = all_ascending(&db).await;
    assert_eq!(
        rows,
        vec![first, second],
        "what append returns is what the table holds"
    );
    assert_chain(&rows);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn append_refuses_floats_and_non_objects_before_any_statement() {
    let (_t, db) = setup(4).await;
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    for bad in [json!({"x": 1.5}), json!([1]), json!("s"), json!(null)] {
        let err = audit::append(&tx, &rec("test.bad", bad.clone()))
            .await
            .unwrap_err();
        assert!(matches!(err, StoreError::Other(_)), "{bad}: {err:?}");
    }
    commit(tx).await.unwrap();
    assert!(all_ascending(&db).await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_audit_pages_newest_first_and_latest_finds_the_last_of_an_action() {
    let (_t, db) = setup(4).await;
    let mut conn = db.client().await.unwrap();
    for i in 0..5 {
        let tx = begin(&mut conn).await.unwrap();
        let action = if i % 2 == 0 { "test.even" } else { "test.odd" };
        audit::append(&tx, &rec(action, json!({"i": i})))
            .await
            .unwrap();
        commit(tx).await.unwrap();
    }
    let p1 = audit::list_audit(&conn, None, 2).await.unwrap();
    let p2 = audit::list_audit(&conn, Some(p1[1].chain_seq), 2)
        .await
        .unwrap();
    let p3 = audit::list_audit(&conn, Some(p2[1].chain_seq), 2)
        .await
        .unwrap();
    let seqs: Vec<i64> = p1
        .iter()
        .chain(&p2)
        .chain(&p3)
        .map(|r| r.chain_seq)
        .collect();
    assert_eq!(seqs, vec![5, 4, 3, 2, 1]);

    let even = audit::latest_audit(&conn, "test.even")
        .await
        .unwrap()
        .unwrap();
    assert_eq!((even.chain_seq, even.details), (5, json!({"i": 4})));
    let odd = audit::latest_audit(&conn, "test.odd")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(odd.chain_seq, 4);
    assert!(
        audit::latest_audit(&conn, "test.none")
            .await
            .unwrap()
            .is_none()
    );
}

/// Manual only, never part of `scripts/check.sh` (the set is read once per process, and this crate
/// forbids `unsafe`, so the test cannot set the variable itself). The same failpoint is covered in
/// the gate by the acceptance test 3A-27 against the `failpoints` build of the server. Run with
/// `WB_FAILPOINTS=store.audit_fail cargo test -p wb-store --features failpoints -- --ignored`.
#[cfg(feature = "failpoints")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs WB_FAILPOINTS=store.audit_fail in the environment"]
async fn failpoint_audit_fail_returns_the_error_and_leaves_no_record() {
    assert!(
        std::env::var("WB_FAILPOINTS")
            .is_ok_and(|v| v.split(',').any(|n| n.trim() == "store.audit_fail")),
        "set WB_FAILPOINTS=store.audit_fail"
    );
    let (_t, db) = setup(4).await;
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let err = audit::append(&tx, &rec("test.fail", json!({})))
        .await
        .unwrap_err();
    assert_eq!(err, StoreError::Failpoint("store.audit_fail"));
    drop(tx);
    assert!(all_ascending(&db).await.is_empty());
}

// ---- break-glass (WB-009 task C-02) ----

/// The `data.break_glass` record as the command writes it, for the parts the checker reads.
fn naming(of: &AuditRow, sha256: &str) -> NewAudit<'static> {
    NewAudit {
        target_type: "audit_record",
        target_id: Some(of.id.to_string()),
        ..rec("data.break_glass", json!({ "newContentSha256": sha256 }))
    }
}

async fn append_one(db: &Db, record: &NewAudit<'_>) -> AuditRow {
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let row = audit::append(&tx, record).await.unwrap();
    commit(tx).await.unwrap();
    row
}

/// 9C-05.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_redacted_record_passes_the_chain_check_only_with_one_matching_record() {
    let (t, app) = setup(2).await;
    let target = append_one(&app, &rec("test.target", json!({"secret": "x"}))).await;
    append_one(&app, &rec("test.other", json!({}))).await;
    let owner = Db::connect_owner(&t.owner_url).await.expect("owner");
    let mut conn = owner.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let redacted = break_glass::set_audit_tombstone(&tx, target.id, "secret_leaked")
        .await
        .unwrap()
        .expect("redacted");
    let record = naming(&target, &redacted.new_content_sha256);
    audit::append(&tx, &record).await.unwrap();
    commit(tx).await.unwrap();

    let rows = all_ascending(&app).await;
    assert_ne!(rows[0].hash, hash_of(&rows[0]), "the old hash stays");
    assert_eq!(rows[0].hash, target.hash);
    assert_eq!(check_chain(&rows), Ok(()), "one later, intact record");

    let refused = |rows: &[AuditRow], why: &str| {
        let got = check_chain(rows).expect_err(why);
        assert!(got.starts_with("record 1: ") && got.contains(why), "{got}");
    };
    refused(&rows[..2], "not exactly one");

    let mut two = rows.clone();
    let mut second = two[2].clone();
    second.chain_seq = 4;
    second.id = Uuid::now_v7();
    second.prev_hash = two[2].hash.clone();
    second.hash = hash_of(&second);
    two.push(second);
    refused(&two, "not exactly one");

    let mut broken = rows.clone();
    broken[2].hash[0] ^= 1;
    refused(&broken, "intact");

    let changed = |change: &dyn Fn(&mut AuditRow)| {
        let mut all = rows.clone();
        change(&mut all[2]);
        all[2].hash = hash_of(&all[2]);
        all
    };
    refused(&changed(&|r| r.outcome = AuditOutcome::Error), "successful");
    refused(
        &changed(&|r| r.details = json!({"newContentSha256": "00"})),
        "stored by the redaction",
    );

    // The tombstone is replaced by another one, or by other content.
    let mut other = rows.clone();
    other[0].details["at"] = json!("2026-01-01T00:00:00.000000Z");
    refused(&other, "stored by the redaction");
    let mut other = rows.clone();
    other[0].details = json!({"x": 1});
    refused(&other, "hash does not recompute");

    // The old content is put back: the own hash matches again, and the check still fails.
    let mut back = rows.clone();
    back[0].details = target.details.clone();
    refused(&back, "is no tombstone");
}

/// The row lock makes the second of two redactions of one target see the tombstone of the first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_two_redactions_of_one_target_the_second_is_refused() {
    let (t, app) = setup(2).await;
    let record = append_one(&app, &rec("test.target", json!({"secret": "x"}))).await;
    let seeds = t.owner().await;
    let org = common::seed_org(&seeds, "bg").await;
    let stream = common::seed_stream(&seeds, org).await;
    common::insert_event(&seeds, stream, 1, org).await.unwrap();
    let first = Db::connect_owner(&t.owner_url).await.expect("owner");

    for event in [true, false] {
        let second = Db::connect_owner(&t.owner_url).await.expect("owner");
        let mut conn = first.client().await.unwrap();
        let tx = begin(&mut conn).await.unwrap();
        let redact = async move |tx: &wb_store::db::Tx<'_>| {
            if event {
                break_glass::set_event_tombstone(tx, stream, 1, "secret_leaked").await
            } else {
                break_glass::set_audit_tombstone(tx, record.id, "secret_leaked").await
            }
        };
        redact(&tx).await.unwrap().expect("the first");
        let other = tokio::spawn(async move {
            let mut conn = second.client().await.unwrap();
            let tx = begin(&mut conn).await.unwrap();
            redact(&tx).await
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!other.is_finished(), "the second waits for the first");
        commit(tx).await.unwrap();
        assert_eq!(
            other.await.unwrap(),
            Ok(Err(break_glass::Refusal::AlreadyRedacted)),
            "event: {event}"
        );
    }

    let conn = app.client().await.unwrap();
    assert_eq!(
        break_glass::get_refusal(&conn).await.unwrap(),
        Some("the role of this session does not own platform_event and audit_record")
    );
    let conn = first.client().await.unwrap();
    assert_eq!(break_glass::get_refusal(&conn).await.unwrap(), None);
}
