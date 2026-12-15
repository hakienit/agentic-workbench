//! WB-003 part A, audit core: 3A-26 to 3A-31. The hash chain is recomputed here from the canonical
//! JSON rule of ADR-0020 and contract 2.5 (`a_common::verify_chain`), not through product code.
//!
//! 3A-27 needs a `wb-server` built with `--features failpoints`:
//!
//! ```text
//! cargo build -p wb-server --features failpoints --target-dir target/wb-acceptance
//! export WB_SERVER_BIN="$PWD/target/wb-acceptance/debug/wb-server"   # scripts/check.sh sets it
//! . "$(bash scripts/pg-test-cluster.sh env | sed 's/^source //')"
//! cargo test -p wb-acceptance --test a_audit t3a27 -- --nocapture
//! ```
//!
//! A default build ignores `WB_FAILPOINTS`; the test then fails and says to build the other binary.

mod a_common;
mod support;

use std::sync::Arc;

use a_common::*;
use serde_json::Value;
use support::{Response, Server, ServerOpts};

fn status(r: &Response) -> u16 {
    r.status.as_u16()
}

// ---------------------------------------------------------------------------------------------
// 3A-26
// ---------------------------------------------------------------------------------------------

/// 3A-26: Given a user created through `POST /users`, or through `wb-server admin create` (per
/// entry point), when the action ends, then one `user.created` `AuditRecord` exists with
/// `actor_type` `user` or `system`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a26_user_created_is_audited_for_both_entry_points() {
    let (db, server) = admin_server(|o| o).await; // `admin create` has run
    let owner = db.owner().await;
    let admin_id: String = owner
        .query_one("SELECT id::text FROM app_user", &[])
        .await
        .unwrap()
        .get(0);

    let rows = owner
        .query(
            "SELECT actor_type, actor_id::text, target_type, target_id, outcome
             FROM audit_record WHERE action = 'user.created'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(
        rows.len(),
        1,
        "one user.created record after `admin create`"
    );
    assert_eq!(
        rows[0].get::<_, String>(0),
        "system",
        "entry point: command"
    );
    assert_eq!(
        rows[0].get::<_, Option<String>>(1),
        None,
        "the command has no actor id"
    );
    assert_eq!(rows[0].get::<_, String>(2), "app_user");
    assert_eq!(
        rows[0].get::<_, Option<String>>(3).as_deref(),
        Some(admin_id.as_str())
    );
    assert_eq!(rows[0].get::<_, String>(4), "success");

    let admin = admin_client(&server).await;
    let new_id = create_user(&server, &admin, "audited.user@example.test", USER_PW).await;
    let rows = owner
        .query(
            "SELECT actor_type, actor_id::text, target_type, outcome
             FROM audit_record WHERE action = 'user.created' AND target_id = $1",
            &[&new_id],
        )
        .await
        .unwrap();
    assert_eq!(rows.len(), 1, "one user.created record after POST /users");
    assert_eq!(rows[0].get::<_, String>(0), "user", "entry point: HTTP");
    assert_eq!(
        rows[0].get::<_, Option<String>>(1).as_deref(),
        Some(admin_id.as_str()),
        "actor is the caller"
    );
    assert_eq!(rows[0].get::<_, String>(2), "app_user");
    assert_eq!(rows[0].get::<_, String>(3), "success");
    assert_eq!(
        a_common::count(
            &owner,
            "SELECT count(*) FROM audit_record WHERE action = 'user.created'"
        )
        .await,
        2
    );
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-27
// ---------------------------------------------------------------------------------------------

/// 3A-27: Given the failpoint `store.audit_fail` armed (T-14), when `POST /users` is called, then it
/// answers 500 and no `app_user` row and no audit row was written.
///
/// The failpoint is read once at start and fails every `audit::append`, the start-up record of the
/// install switches and every login included. So the first server runs without it and signs in; the
/// second starts on the same database with the failpoint armed (the switches have not changed, so it
/// writes no start-up record) and uses the session cookie of the first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a27_failed_audit_append_rolls_back_the_action() {
    let (db, first) = admin_server(|o| o).await;
    let admin = admin_client(&first).await;
    let cookie = admin.session().expect("a session cookie");
    first.finish().await;

    let armed = Server::start(ServerOpts::for_db(&db).failpoints("store.audit_fail")).await;
    let owner = db.owner().await;
    let c = armed.client();
    c.set_session(Some(&cookie));
    let users_before = a_common::count(&owner, "SELECT count(*) FROM app_user").await;
    let audit_before = a_common::count(&owner, "SELECT count(*) FROM audit_record").await;
    seed(&armed, "new user password", USER_PW);

    let r = c
        .post("/api/v1/users")
        .json(&serde_json::json!({
            "email": "never.stored@example.test", "displayName": "Never Stored", "password": USER_PW
        }))
        .send()
        .await;
    assert_ne!(
        status(&r),
        201,
        "POST /users succeeded, so the failpoint is not armed: the binary is not a `--features \
         failpoints` build. Build it with `cargo build -p wb-server --features failpoints \
         --target-dir target/wb-acceptance` and set WB_SERVER_BIN"
    );
    assert_eq!(status(&r), 500, "{}", r.text());
    assert_eq!(error_of(&r).0, "internal.error");
    assert_eq!(
        a_common::count(&owner, "SELECT count(*) FROM app_user").await,
        users_before,
        "no app_user row may be written"
    );
    assert_eq!(
        a_common::count(
            &owner,
            "SELECT count(*) FROM app_user WHERE email = 'never.stored@example.test'"
        )
        .await,
        0
    );
    assert_eq!(
        a_common::count(&owner, "SELECT count(*) FROM audit_record").await,
        audit_before,
        "no audit row may be written"
    );
    armed.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-28
// ---------------------------------------------------------------------------------------------

/// 3A-28: Given 20 audited actions started at the same time, when they finish, then the
/// `chain_seq` values are unique and consecutive, and each `prev_hash` equals the `hash` of the
/// previous `chain_seq` (the contents of `hash` per PM-3). The whole table is checked from
/// `chain_seq` 1, and every `hash` is recomputed as SHA-256 of `prev_hash` and the canonical JSON.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t3a28_concurrent_audited_actions_make_one_unbroken_chain() {
    let (db, server) = admin_server(|o| o).await;
    let admin = Arc::new(admin_client(&server).await);
    seed(&server, "user password", USER_PW);

    let mut tasks = Vec::new();
    for n in 0..20 {
        let admin = Arc::clone(&admin);
        tasks.push(tokio::spawn(async move {
            admin
                .post("/api/v1/users")
                .json(&serde_json::json!({
                    "email": format!("concurrent{n}@example.test"),
                    "displayName": format!("Concurrent {n}"),
                    "password": USER_PW,
                }))
                .send()
                .await
        }));
    }
    for (n, task) in tasks.into_iter().enumerate() {
        let r = task.await.expect("the request task did not panic");
        assert_eq!(status(&r), 201, "request {n}: {}", r.text());
    }

    let owner = db.owner().await;
    let rows = audit_rows(&owner).await;
    let created = rows.iter().filter(|r| r.action == "user.created").count();
    assert_eq!(
        created, 21,
        "20 concurrent creates and the admin of `admin create`"
    );
    let mut seqs: Vec<i64> = rows.iter().map(|r| r.chain_seq).collect();
    let total = seqs.len();
    seqs.sort_unstable();
    seqs.dedup();
    assert_eq!(seqs.len(), total, "chain_seq values must be unique");
    verify_chain(&rows).unwrap_or_else(|why| panic!("the audit chain is broken: {why}"));
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-29
// ---------------------------------------------------------------------------------------------

/// 3A-29: Given records exist, when `GET /audit-records` is called by an installation admin, or by
/// any other signed-in user (per caller), then it answers 200 with a page, newest first, or 403.
/// Paging (contract 2.12) is checked as well: `limit`, then `nextCursor`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a29_audit_records_are_readable_by_installation_admins_only() {
    let (db, server) = admin_server(|o| o).await;
    let admin = admin_client(&server).await;
    for n in 0..3 {
        create_user(&server, &admin, &format!("page{n}@example.test"), USER_PW).await;
    }
    let plain = signed_in(&server, "page0@example.test", USER_PW).await;
    let owner = db.owner().await;
    let max_before: i64 = owner
        .query_one("SELECT max(chain_seq) FROM audit_record", &[])
        .await
        .unwrap()
        .get(0);

    // Not an installation admin: 403.
    let r = plain.get("/api/v1/audit-records").send().await;
    assert_eq!(status(&r), 403, "{}", r.text());
    assert_eq!(error_of(&r).0, "auth.forbidden");

    // Installation admin: 200, newest first.
    let r = admin.get("/api/v1/audit-records").send().await;
    assert_eq!(status(&r), 200, "{}", r.text());
    let page = r.json();
    let items = page["items"].as_array().expect("a page has `items`");
    assert!(items.len() >= 5, "records exist: {}", items.len());
    let seqs: Vec<i64> = items
        .iter()
        .map(|i| i["chainSeq"].as_i64().expect("chainSeq"))
        .collect();
    assert!(
        seqs.windows(2).all(|w| w[0] > w[1]),
        "newest first: chainSeq must fall, got {seqs:?}"
    );
    assert!(
        seqs[0] >= max_before,
        "the page starts at the newest record"
    );
    assert!(
        items.iter().any(|i| i["action"] == "user.created"),
        "the page lists user.created records"
    );
    for key in [
        "id",
        "occurredAt",
        "actorType",
        "action",
        "targetType",
        "outcome",
        "details",
    ] {
        assert!(
            items[0].get(key).is_some(),
            "AuditRecordDto has `{key}`: {}",
            items[0]
        );
    }
    assert!(
        items[0].get("hash").is_none() && items[0].get("prevHash").is_none(),
        "hashes are not exposed at M1"
    );

    // Paging.
    let r = admin.get("/api/v1/audit-records?limit=2").send().await;
    assert_eq!(status(&r), 200, "{}", r.text());
    let first = r.json();
    let first_items = first["items"].as_array().unwrap();
    assert_eq!(first_items.len(), 2, "limit=2");
    let cursor = first["nextCursor"]
        .as_str()
        .expect("a full page has nextCursor")
        .to_string();
    let r = admin
        .get(&format!("/api/v1/audit-records?limit=2&cursor={cursor}"))
        .send()
        .await;
    assert_eq!(status(&r), 200, "{}", r.text());
    let second = r.json();
    let last_of_first = first_items[1]["chainSeq"].as_i64().unwrap();
    for item in second["items"].as_array().unwrap() {
        assert!(
            item["chainSeq"].as_i64().unwrap() < last_of_first,
            "the second page continues below the first"
        );
    }
    let r = admin.get("/api/v1/audit-records?limit=0").send().await;
    assert_eq!(status(&r), 400, "limit=0: {}", r.text());

    // The chain, with the audit.read records of the calls above, is still unbroken.
    verify_chain(&audit_rows(&owner).await)
        .unwrap_or_else(|why| panic!("the audit chain is broken: {why}"));
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-30
// ---------------------------------------------------------------------------------------------

/// 3A-30: Given an installation admin, when `GET /audit-records` is called, then one `audit.read`
/// `AuditRecord` for that caller exists afterwards. A refused read (403) writes none (contract
/// 2.15). The chain is verified again at the end: the `audit.read` record is part of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a30_reading_the_audit_trail_is_audited() {
    let (db, server) = admin_server(|o| o).await;
    let owner = db.owner().await;
    let admin = admin_client(&server).await;
    let admin_id: String = owner
        .query_one(
            "SELECT id::text FROM app_user WHERE is_installation_admin",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    async fn reads(owner: &support::db::Session) -> i64 {
        a_common::count(
            owner,
            "SELECT count(*) FROM audit_record WHERE action = 'audit.read'",
        )
        .await
    }
    assert_eq!(reads(&owner).await, 0);

    let r = admin.get("/api/v1/audit-records").send().await;
    assert_eq!(status(&r), 200, "{}", r.text());
    assert_eq!(
        reads(&owner).await,
        1,
        "one audit.read record after one read"
    );
    let rows = owner
        .query(
            "SELECT actor_type, actor_id::text, outcome, target_type FROM audit_record WHERE action = 'audit.read'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(rows[0].get::<_, String>(0), "user");
    assert_eq!(
        rows[0].get::<_, Option<String>>(1).as_deref(),
        Some(admin_id.as_str()),
        "the caller"
    );
    assert_eq!(rows[0].get::<_, String>(2), "success");
    assert_eq!(rows[0].get::<_, String>(3), "audit_record");

    // A second read adds a second record; a refused read adds none.
    assert_eq!(
        status(&admin.get("/api/v1/audit-records").send().await),
        200
    );
    assert_eq!(reads(&owner).await, 2);
    create_user(&server, &admin, "plain.reader@example.test", USER_PW).await;
    let plain = signed_in(&server, "plain.reader@example.test", USER_PW).await;
    assert_eq!(
        status(&plain.get("/api/v1/audit-records").send().await),
        403
    );
    assert_eq!(reads(&owner).await, 2, "a 403 read is not audited");

    let rows = audit_rows(&owner).await;
    verify_chain(&rows).unwrap_or_else(|why| panic!("the audit chain is broken: {why}"));
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-31
// ---------------------------------------------------------------------------------------------

async fn switch_records(owner: &support::db::Session) -> Vec<(String, Option<String>, Value)> {
    owner
        .query(
            "SELECT actor_type, actor_id::text, details::text FROM audit_record
             WHERE action = 'install.config_changed' ORDER BY chain_seq",
            &[],
        )
        .await
        .unwrap()
        .iter()
        .map(|r| {
            (
                r.get::<_, String>(0),
                r.get::<_, Option<String>>(1),
                serde_json::from_str(&r.get::<_, String>(2)).unwrap(),
            )
        })
        .collect()
}

/// 3A-31: Given the three install-wide switches, when `serve` starts with values equal to the newest
/// `install.config_changed` record, or different, or with no such record (per case), then no record
/// is added in the first case and one record with the three values and `actor_type` `system` is
/// added in the other two.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a31_install_switches_are_recorded_when_they_change() {
    let defaults = serde_json::json!({
        "cliLoginEnabled": true, "apiKeyToPersonalNodes": false, "apiKeyRelayVerified": false
    });
    let flipped = serde_json::json!({
        "cliLoginEnabled": false, "apiKeyToPersonalNodes": true, "apiKeyRelayVerified": true
    });

    // No record yet: the first start adds one. A restart with the same values adds none.
    let (db, mut server) = admin_server(|o| o).await;
    let owner = db.owner().await;
    let records = switch_records(&owner).await;
    assert_eq!(records.len(), 1, "no earlier record: the start adds one");
    assert_eq!(records[0].0, "system");
    assert_eq!(records[0].1, None, "no actor id");
    assert_eq!(records[0].2, defaults);
    server.restart().await;
    assert_eq!(
        switch_records(&owner).await.len(),
        1,
        "values equal to the newest record: nothing is added"
    );
    server.finish().await;

    // Different values: one more record, with the three new values.
    let server = Server::start(
        ServerOpts::for_db(&db)
            .env("WB_CLI_LOGIN_ENABLED", "false")
            .env("WB_API_KEY_TO_PERSONAL_NODES", "true")
            .env("WB_API_KEY_RELAY_VERIFIED", "true"),
    )
    .await;
    let records = switch_records(&owner).await;
    assert_eq!(records.len(), 2, "different values: the start adds one");
    assert_eq!(records[1].0, "system");
    assert_eq!(records[1].2, flipped);
    server.finish().await;

    // Back to the defaults: different from the newest record again.
    let server = Server::start(ServerOpts::for_db(&db)).await;
    let records = switch_records(&owner).await;
    assert_eq!(
        records.len(),
        3,
        "the newest record is compared, not the first"
    );
    assert_eq!(records[2].2, defaults);
    server.finish().await;

    let rows = audit_rows(&owner).await;
    verify_chain(&rows).unwrap_or_else(|why| panic!("the audit chain is broken: {why}"));
}

// ---------------------------------------------------------------------------------------------
// The verifier itself: it must be able to fail
// ---------------------------------------------------------------------------------------------

fn fixed_row(seq: i64, prev: Vec<u8>) -> AuditRow {
    let mut row = AuditRow {
        id: format!("00000000-0000-0000-0000-{seq:012}"),
        chain_seq: seq,
        organization_id: None,
        occurred_at: "2026-12-15T10:00:00.123456Z".to_string(),
        actor_type: "system".to_string(),
        actor_id: None,
        action: "user.created".to_string(),
        target_type: "app_user".to_string(),
        target_id: Some("x".to_string()),
        outcome: "success".to_string(),
        correlation_id: None,
        details: serde_json::json!({"b": 1, "a": {"z": true, "y": null}}),
        client_ip: None,
        prev_hash: prev,
        hash: Vec::new(),
    };
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(&row.prev_hash);
    h.update(canonical_json(&row));
    row.hash = h.finalize().to_vec();
    row
}

/// The canonical form of ADR-0020 and contract 2.5 is pinned here by bytes, and a tampered chain is
/// reported, so a green 3A-28 cannot come from a verifier that accepts everything.
#[test]
fn t3a28_verifier_pins_the_canonical_form_and_detects_tampering() {
    let first = fixed_row(1, vec![0; 32]);
    assert_eq!(
        String::from_utf8(canonical_json(&first)).unwrap(),
        concat!(
            r#"{"action":"user.created","actorId":null,"actorType":"system","chainSeq":1,"#,
            r#""clientIp":null,"correlationId":null,"details":{"a":{"y":null,"z":true},"b":1},"#,
            r#""id":"00000000-0000-0000-0000-000000000001","occurredAt":"2026-12-15T10:00:00.123456Z","#,
            r#""organizationId":null,"outcome":"success","targetId":"x","targetType":"app_user"}"#
        )
    );
    let second = fixed_row(2, first.hash.clone());
    assert!(verify_chain(&[fixed_row(1, vec![0; 32]), fixed_row(2, first.hash.clone())]).is_ok());

    // A bad hash: chain_seq 1, 2, 3, but the third record carries the hash of the second.
    let mut bad_hash = fixed_row(3, second.hash.clone());
    bad_hash.hash = second.hash.clone();
    let err = verify_chain(&[fixed_row(1, vec![0; 32]), second.clone(), bad_hash])
        .expect_err("a record whose hash is not recomputed from its content");
    assert!(
        err.contains("chain_seq 3") && err.contains("hash is not"),
        "a bad hash is reported as such: {err}"
    );
    // A real gap: chain_seq 1, 2, 4. Every hash and every link is valid, so only the sequence is wrong.
    let gap = fixed_row(4, second.hash.clone());
    let err = verify_chain(&[fixed_row(1, vec![0; 32]), second.clone(), gap])
        .expect_err("chain_seq 1, 2, 4 has a gap");
    assert!(
        err.contains("chain_seq is 4, expected 3") && err.contains("gap"),
        "a gap is reported as a sequence problem: {err}"
    );
    // The same gap by a deleted record in the middle, and a duplicate chain_seq.
    let third = fixed_row(3, second.hash.clone());
    let fourth = fixed_row(4, third.hash.clone());
    assert!(
        verify_chain(&[
            fixed_row(1, vec![0; 32]),
            second.clone(),
            third.clone(),
            fourth.clone()
        ])
        .is_ok(),
        "1, 2, 3, 4 is a valid chain"
    );
    let err = verify_chain(&[fixed_row(1, vec![0; 32]), second.clone(), fourth])
        .expect_err("record 3 was deleted");
    assert!(err.contains("chain_seq is 4, expected 3"), "{err}");
    let err = verify_chain(&[fixed_row(1, vec![0; 32]), second.clone(), second.clone()])
        .expect_err("chain_seq 2 twice");
    assert!(err.contains("chain_seq is 2, expected 3"), "{err}");
    let mut edited = fixed_row(2, first.hash.clone());
    edited.action = "user.disabled".to_string();
    assert!(
        verify_chain(&[fixed_row(1, vec![0; 32]), edited]).is_err(),
        "a record edited after hashing"
    );
    let mut relinked = fixed_row(2, vec![9; 32]);
    relinked.hash = second.hash.clone();
    assert!(
        verify_chain(&[fixed_row(1, vec![0; 32]), relinked]).is_err(),
        "a broken prev_hash link"
    );
    assert!(
        verify_chain(&[second]).is_err(),
        "the chain must start at chain_seq 1"
    );
}
