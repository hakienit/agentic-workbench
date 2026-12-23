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
use wb_store::{Db, StoreError, migrate};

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
    let next = tokio::time::timeout(Duration::from_secs(15), db.ping()).await;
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

/// Every link of the chain, recomputed from the rows as the database holds them.
fn assert_chain(rows_ascending: &[AuditRow]) {
    let mut prev = vec![0u8; 32];
    for (i, r) in rows_ascending.iter().enumerate() {
        assert_eq!(r.chain_seq, i as i64 + 1, "chain_seq has no gap");
        assert_eq!(
            r.prev_hash, prev,
            "record {} links to the one before",
            r.chain_seq
        );
        // The rule of ADR-0020 written out here, not taken from the store: SHA-256(prev_hash || canonical JSON).
        let mut h = Sha256::new();
        h.update(&r.prev_hash);
        h.update(audit::canonical_json(r));
        assert_eq!(
            r.hash,
            h.finalize().to_vec(),
            "record {} hash recomputes",
            r.chain_seq
        );
        prev = r.hash.clone();
    }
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
