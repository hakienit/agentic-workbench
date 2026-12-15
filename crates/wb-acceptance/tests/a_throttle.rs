//! WB-003 part A, login throttle: 3A-17, and the throttle of `POST /me/password` (3A-25, EM decision
//! (d)). This is the only part A file that sets small limits (`WB_LOGIN_FAIL_LIMIT`,
//! `WB_LOGIN_ADDR_PER_MINUTE`); every other file runs with limits raised.
//!
//! The windows are not configurable: the email delay is 2 s after the limit-th failure (4 s after the
//! next one) and the address window is 60 s. The tests wait for the 2 s delay by polling and never
//! wait for the 60 s window; the address case is therefore proven for its first transition only.

mod a_common;
mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use a_common::*;
use support::server::admin_create;
use support::{Client, Response, Server};

fn status(r: &Response) -> u16 {
    r.status.as_u16()
}

fn retry_after(r: &Response) -> u64 {
    r.header("retry-after")
        .unwrap_or_else(|| panic!("a 429 must carry Retry-After; headers: {:?}", r.headers))
        .trim()
        .parse()
        .expect("Retry-After is a whole number of seconds")
}

/// 3A-17: Given more failed logins than the limit of T-6 for one email, or from one address across
/// different emails (per case), when the next login is attempted, even with the right password in
/// the email case, then the answer is 429 with a `Retry-After` header. The limits are small here.
///
/// Restart behaviour (T-6, accepted): the counters are in memory, so a restart clears them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a17_login_is_throttled_per_email_and_per_address() {
    // Case 1: one email. Limit 3 consecutive failures.
    let (db, mut server) = admin_server(|o| o.env("WB_LOGIN_FAIL_LIMIT", "3")).await;
    let other = admin_create(&db, "other.user@example.test", USER_PW).await;
    assert!(
        other.status.success(),
        "second account: {}",
        output_text(&other)
    );

    for n in 1..=3 {
        let c = server.client();
        let r = login(&server, &c, ADMIN_EMAIL, "wrong-password-attempt-1").await;
        assert_eq!(status(&r), 401, "failure {n} is a plain 401: {}", r.text());
    }
    let c = server.client();
    let r = login(&server, &c, ADMIN_EMAIL, ADMIN_PW).await;
    assert_eq!(
        status(&r),
        429,
        "after 3 failures the right password must not get through: {}",
        r.text()
    );
    assert!(retry_after(&r) >= 1, "Retry-After is at least 1 second");
    assert_eq!(error_of(&r).0, "rate.limited");
    assert!(
        r.set_cookies()
            .iter()
            .all(|l| !l.starts_with("wb_session=")),
        "a throttled login must not set a session"
    );

    // The block is per email: another account is not affected.
    let c = server.client();
    let r = login(&server, &c, "other.user@example.test", USER_PW).await;
    assert_eq!(
        status(&r),
        200,
        "another email is not throttled: {}",
        r.text()
    );

    // A restart clears the in-memory counters (T-6, accepted). The block of 2 s may have ended by
    // now, so "the right password gets in" proves nothing alone. One wrong attempt first: with the
    // old counters it would be failure 4 and the right password would then meet a new block.
    server.restart().await;
    let c = server.client();
    let r = login(&server, &c, ADMIN_EMAIL, "wrong-password-attempt-1").await;
    assert_eq!(
        status(&r),
        401,
        "after a restart the first failure is a plain 401: {}",
        r.text()
    );
    let r = login(&server, &c, ADMIN_EMAIL, ADMIN_PW).await;
    assert_eq!(
        status(&r),
        200,
        "after a restart the failure counters are empty, so one failure does not block: {}",
        r.text()
    );
    server.finish().await;

    // Case 2: one address, different emails. Limit 5 attempts a minute.
    let (_db, server) = admin_server(|o| o.env("WB_LOGIN_ADDR_PER_MINUTE", "5")).await;
    for n in 1..=5 {
        let c = server.client();
        let r = login(
            &server,
            &c,
            &format!("nobody{n}@example.test"),
            "wrong-password-attempt-2",
        )
        .await;
        assert_eq!(
            status(&r),
            401,
            "attempt {n} is within the limit: {}",
            r.text()
        );
    }
    let c = server.client();
    let r = login(
        &server,
        &c,
        "nobody6@example.test",
        "wrong-password-attempt-2",
    )
    .await;
    assert_eq!(
        status(&r),
        429,
        "the 6th attempt in a minute is limited: {}",
        r.text()
    );
    let wait = retry_after(&r);
    assert!(
        (1..=60).contains(&wait),
        "Retry-After {wait} must be within the 60 s window"
    );
    assert_eq!(error_of(&r).0, "rate.limited");
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

const WRONG_PW: &str = "wrong-password-attempt-3";
const NEW_PW: &str = "brand-new-password-88";

/// A login with a password that is wrong for every account of these tests.
async fn wrong_login(server: &Server, email: &str) -> Response {
    login(server, &server.client(), email, WRONG_PW).await
}

/// `POST /me/password` as `c`. Both passwords are seeds of the test.
async fn change_password(server: &Server, c: &Client, current: &str, new: &str) -> Response {
    seed(server, "current password", current);
    seed(server, "new password", new);
    c.post("/api/v1/me/password")
        .json(&serde_json::json!({"currentPassword": current, "newPassword": new}))
        .send()
        .await
}

/// Records of `auth.login` with the reason `throttled`.
async fn throttled_login_records(owner: &support::db::Session) -> i64 {
    count(
        owner,
        "SELECT count(*) FROM audit_record
         WHERE action = 'auth.login' AND details->>'reason' = 'throttled'",
    )
    .await
}

/// Records of `auth.login` with one reason (not `throttled`).
async fn login_records(owner: &support::db::Session, reason: &str) -> i64 {
    count(
        owner,
        &format!(
            "SELECT count(*) FROM audit_record
             WHERE action = 'auth.login' AND details->>'reason' = '{reason}'"
        ),
    )
    .await
}

/// `user.password_changed` records with outcome `denied` whose actor is `user_id`.
async fn denied_password_records(owner: &support::db::Session, user_id: &str) -> i64 {
    count(
        owner,
        &format!(
            "SELECT count(*) FROM audit_record
             WHERE action = 'user.password_changed' AND outcome = 'denied'
               AND actor_id::text = '{user_id}'"
        ),
    )
    .await
}

async fn user_id_of(owner: &support::db::Session, email: &str) -> String {
    owner
        .query_one("SELECT id::text FROM app_user WHERE email = $1", &[&email])
        .await
        .unwrap_or_else(|e| panic!("no user {email}: {e}"))
        .get(0)
}

async fn hash_of(owner: &support::db::Session, email: &str) -> String {
    owner
        .query_one(
            "SELECT password_hash FROM app_user WHERE email = $1",
            &[&email],
        )
        .await
        .unwrap()
        .get(0)
}

/// Every throttled record must carry no actor id and no target id (the throttle answers before the
/// user lookup), outcome `denied`, and exactly `{"reason":"throttled"}` as details.
async fn assert_throttled_records_are_anonymous(owner: &support::db::Session) {
    let rows = owner
        .query(
            "SELECT actor_id::text, target_id, outcome, details::text, host(client_ip)
             FROM audit_record
             WHERE action = 'auth.login' AND details->>'reason' = 'throttled'",
            &[],
        )
        .await
        .unwrap();
    assert!(!rows.is_empty(), "no throttled record to check");
    for row in rows {
        assert_eq!(
            row.get::<_, Option<String>>(0),
            None,
            "a throttled record has no actor_id"
        );
        assert_eq!(
            row.get::<_, Option<String>>(1),
            None,
            "a throttled record has no target_id"
        );
        assert_eq!(row.get::<_, String>(2), "denied");
        let details: serde_json::Value = serde_json::from_str(&row.get::<_, String>(3)).unwrap();
        assert_eq!(
            details,
            serde_json::json!({"reason": "throttled"}),
            "no email and nothing else in details"
        );
        assert_eq!(
            row.get::<_, Option<String>>(4).as_deref(),
            Some("127.0.0.1"),
            "the socket peer"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// 3A-17, audit and metrics of throttled attempts (contract 2.8, 2.11; R-b)
// ---------------------------------------------------------------------------------------------

/// 3A-17 (2.11): Given N throttled logins for one email, then exactly ONE `auth.login` record with
/// outcome `denied`, reason `throttled`, no actor id and no target id exists, and
/// `wb_auth_logins_total{outcome="throttled"}` equals N. The right password during the delay is
/// throttled too. A new record appears only after the limited state ended and began again: the test
/// waits out the 2 s delay by polling, then the next failure and the next refusal make record 2.
/// A throttled attempt does not reach the user lookup: it leaves no `bad_password` record.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a17_a_run_of_throttled_logins_for_one_email_is_one_audit_record() {
    let (db, server) = admin_server(|o| {
        o.metrics_token(METRICS_TOKEN)
            .env("WB_LOGIN_FAIL_LIMIT", "3")
    })
    .await;
    let owner = db.owner().await;

    for n in 1..=3 {
        let r = wrong_login(&server, ADMIN_EMAIL).await;
        assert_eq!(status(&r), 401, "failure {n} is a plain 401: {}", r.text());
    }
    assert_eq!(throttled_login_records(&owner).await, 0, "none yet");

    // A run of throttled attempts, wrong and right password alike, back to back (inside the 2 s).
    let mut throttled = 0u64;
    let mut run = Vec::new();
    for password in [WRONG_PW, ADMIN_PW, WRONG_PW, ADMIN_PW] {
        run.push(login(&server, &server.client(), ADMIN_EMAIL, password).await);
    }
    for (n, r) in run.iter().enumerate() {
        assert_eq!(
            status(r),
            429,
            "attempt {} of the run is throttled (the right password too): {}",
            n + 1,
            r.text()
        );
        assert!(retry_after(r) >= 1);
        assert!(
            r.set_cookies()
                .iter()
                .all(|l| !l.starts_with("wb_session=")),
            "a throttled login must not set a session"
        );
        throttled += 1;
    }
    assert_eq!(
        throttled_login_records(&owner).await,
        1,
        "a run of {throttled} throttled logins appends exactly one record"
    );
    assert_throttled_records_are_anonymous(&owner).await;

    // Wait for the delay to end: the first attempt that is answered 401 is admitted again (failure
    // 4, delay 4 s). Every 429 on the way is one more throttled attempt and adds no record.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let r = wrong_login(&server, ADMIN_EMAIL).await;
        match status(&r) {
            429 => throttled += 1,
            401 => break,
            other => panic!(
                "status {other} while waiting for the delay to end: {}",
                r.text()
            ),
        }
        assert!(
            Instant::now() < deadline,
            "the 2 s delay of 3 failures did not end within 30 s"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        throttled_login_records(&owner).await,
        1,
        "the polling 429s of the same delay append nothing"
    );

    // The limited state began again: the next attempt is refused and is the first of the new state.
    for n in 1..=3 {
        let r = wrong_login(&server, ADMIN_EMAIL).await;
        assert_eq!(
            status(&r),
            429,
            "refusal {n} of the second state: {}",
            r.text()
        );
        throttled += 1;
        assert_eq!(
            throttled_login_records(&owner).await,
            2,
            "the second state appended one record (and only one) after refusal {n}"
        );
    }
    assert_throttled_records_are_anonymous(&owner).await;

    assert_eq!(
        login_counter(&server, "throttled").await,
        throttled,
        "wb_auth_logins_total{{outcome=\"throttled\"}} counts every throttled attempt"
    );
    assert_eq!(
        login_records(&owner, "bad_password").await,
        4,
        "only the 4 attempts that reached the password check left a bad_password record"
    );
    verify_chain(&audit_rows(&owner).await)
        .unwrap_or_else(|why| panic!("the audit chain is broken: {why}"));
    server.finish().await;
}

/// 3A-17 (2.11), the address case: Given N throttled logins from one address across different
/// emails (and one known account with its right password), then exactly one throttled record, no
/// actor id, no target id, and the counter equals N. The 60 s window is not waited out, so a second
/// record for the address is covered by the unit tests of `throttle.rs` only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a17_a_run_of_throttled_logins_from_one_address_is_one_audit_record() {
    let (db, server) = admin_server(|o| {
        o.metrics_token(METRICS_TOKEN)
            .env("WB_LOGIN_ADDR_PER_MINUTE", "4")
    })
    .await;
    let owner = db.owner().await;

    for n in 1..=4 {
        let r = login(
            &server,
            &server.client(),
            &format!("nobody{n}@example.test"),
            WRONG_PW,
        )
        .await;
        assert_eq!(
            status(&r),
            401,
            "attempt {n} is within the limit: {}",
            r.text()
        );
    }
    assert_eq!(throttled_login_records(&owner).await, 0);

    let mut run = Vec::new();
    for n in 5..=9 {
        let (email, password) = if n % 2 == 0 {
            (ADMIN_EMAIL.to_string(), ADMIN_PW)
        } else {
            (format!("nobody{n}@example.test"), WRONG_PW)
        };
        run.push(login(&server, &server.client(), &email, password).await);
    }
    for (n, r) in run.iter().enumerate() {
        assert_eq!(
            status(r),
            429,
            "attempt {} is over the limit: {}",
            n + 5,
            r.text()
        );
        assert!((1..=60).contains(&retry_after(r)));
        assert_eq!(error_of(r).0, "rate.limited");
        assert!(
            r.set_cookies()
                .iter()
                .all(|l| !l.starts_with("wb_session="))
        );
    }
    assert_eq!(
        throttled_login_records(&owner).await,
        1,
        "5 throttled logins of one address window append exactly one record"
    );
    assert_throttled_records_are_anonymous(&owner).await;
    assert_eq!(login_counter(&server, "throttled").await, 5);
    assert_eq!(
        login_records(&owner, "unknown_email").await,
        4,
        "throttled attempts leave no unknown_email record"
    );
    assert_eq!(
        login_records(&owner, "ok").await,
        0,
        "the right password during the address limit does not get in"
    );
    verify_chain(&audit_rows(&owner).await)
        .unwrap_or_else(|why| panic!("the audit chain is broken: {why}"));
    server.finish().await;
}

/// 3A-17 (2.8 reservation, R-c): Given `WB_LOGIN_FAIL_LIMIT` 5 and 20 wrong-password logins for one
/// email fired at the same time from one client, then at most 5 are answered 401 and the rest 429.
/// Statuses only: without the reservation all 20 would pass the check before any failure is counted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t3a17_parallel_wrong_guesses_cannot_pass_the_limit() {
    let (_db, server) = admin_server(|o| o.env("WB_LOGIN_FAIL_LIMIT", "5")).await;
    seed(&server, "login password", WRONG_PW);
    let client = Arc::new(server.client());

    let mut tasks = Vec::new();
    for _ in 0..20 {
        let client = Arc::clone(&client);
        tasks.push(tokio::spawn(async move {
            client
                .post("/api/v1/auth/login")
                .json(&serde_json::json!({"email": ADMIN_EMAIL, "password": WRONG_PW}))
                .send()
                .await
        }));
    }
    let mut statuses = Vec::new();
    for task in tasks {
        let r = task.await.expect("the request task did not panic");
        statuses.push(status(&r));
    }
    let denied = statuses.iter().filter(|s| **s == 401).count();
    let limited = statuses.iter().filter(|s| **s == 429).count();
    assert_eq!(
        denied + limited,
        20,
        "every answer is 401 or 429, got {statuses:?}"
    );
    assert!(denied >= 1, "the first attempt is admitted: {statuses:?}");
    assert!(
        denied <= 5,
        "at most 5 of 20 parallel guesses may reach the password check, got {denied}: {statuses:?}"
    );
    // And the account is blocked afterwards, whatever the password.
    let r = login(&server, &server.client(), ADMIN_EMAIL, ADMIN_PW).await;
    assert_eq!(
        status(&r),
        429,
        "the right password is throttled too: {}",
        r.text()
    );
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-25, POST /me/password shares the throttle (contract 2.8, 2.15; R-d)
// ---------------------------------------------------------------------------------------------

/// 3A-25 (2.15): Given a signed-in user and `WB_LOGIN_FAIL_LIMIT` 3, when the wrong current password
/// is sent until the limit is reached, then every further call answers 403 `auth.forbidden` with a body
/// byte-identical to the wrong-current-password body (never 429, never 204, even with the right
/// current password), the hash and the sessions stay, and exactly one more denied
/// `user.password_changed` record is added on the transition (3 wrong guesses + 1 transition = 4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a25_a_throttled_password_change_answers_the_wrong_password_403() {
    let (db, server) = admin_server(|o| o.env("WB_LOGIN_FAIL_LIMIT", "3")).await;
    let owner = db.owner().await;
    let admin = admin_client(&server).await;
    let email = "limited.changer@example.test";
    create_user(&server, &admin, email, USER_PW).await;
    let user = signed_in(&server, email, USER_PW).await;
    let user_id = user_id_of(&owner, email).await;
    let hash_before = hash_of(&owner, email).await;
    assert_eq!(denied_password_records(&owner, &user_id).await, 0);

    // Three wrong current passwords: each is a plain 403 and a denied record. Keep the first body.
    let reference = change_password(&server, &user, "not-my-current-password-1", NEW_PW).await;
    assert_eq!(status(&reference), 403, "{}", reference.text());
    assert_eq!(error_of(&reference).0, "auth.forbidden");
    for _ in 0..2 {
        let r = change_password(&server, &user, "not-my-current-password-1", NEW_PW).await;
        assert_eq!(status(&r), 403, "{}", r.text());
    }

    // Limit reached. Back to back (inside the 2 s delay): wrong and right current passwords.
    let mut run = Vec::new();
    for current in [
        "not-my-current-password-1",
        USER_PW,
        "not-my-current-password-1",
        USER_PW,
    ] {
        run.push(change_password(&server, &user, current, NEW_PW).await);
    }
    for (n, r) in run.iter().enumerate() {
        assert_eq!(
            status(r),
            403,
            "throttled call {} answers 403 (never 429, never 204): {}",
            n + 1,
            r.text()
        );
        assert_eq!(
            r.body,
            reference.body,
            "throttled call {}: the body must be byte-identical to a wrong-current-password body",
            n + 1
        );
        assert!(
            r.set_cookies().is_empty(),
            "a refused call must not touch the session cookie"
        );
        assert!(
            r.header("retry-after").is_none(),
            "no Retry-After: the answer looks like a wrong password"
        );
    }
    assert_eq!(
        hash_of(&owner, email).await,
        hash_before,
        "the right current password during the delay changed nothing"
    );
    assert_eq!(
        status(&user.get("/api/v1/me").send().await),
        200,
        "the session of the caller is still valid"
    );
    assert_eq!(
        denied_password_records(&owner, &user_id).await,
        4,
        "3 wrong guesses plus exactly one record for the transition into the limited state"
    );
    assert_eq!(
        count(
            &owner,
            &format!(
                "SELECT count(*) FROM audit_record
                 WHERE action = 'user.password_changed' AND outcome = 'success'
                   AND actor_id::text = '{user_id}'"
            )
        )
        .await,
        0
    );
    verify_chain(&audit_rows(&owner).await)
        .unwrap_or_else(|why| panic!("the audit chain is broken: {why}"));
    server.finish().await;
}

/// 3A-25 / 3A-17 (2.8): login and `POST /me/password` share one entry per email. A failure budget
/// spent on one counts toward the other, in both directions. Limit 3.
///
/// Case 1: 2 wrong logins + 1 wrong current password spend the budget; the password change with the
/// RIGHT current password is then refused (403, unchanged) and so is the right-password login (429).
/// Case 2: 2 wrong current passwords + 1 wrong login; the login is refused first (429), then the
/// password change (403, unchanged). Exactly one record is added for each transition.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a25_login_and_password_change_share_the_failure_budget_of_an_email() {
    let (db, server) = admin_server(|o| o.env("WB_LOGIN_FAIL_LIMIT", "3")).await;
    let owner = db.owner().await;
    let admin = admin_client(&server).await;

    // Case 1: the budget is spent by logins first; the password change is the first refused call.
    let email1 = "budget.one@example.test";
    create_user(&server, &admin, email1, USER_PW).await;
    let user1 = signed_in(&server, email1, USER_PW).await;
    let id1 = user_id_of(&owner, email1).await;
    let hash1 = hash_of(&owner, email1).await;
    for n in 1..=2 {
        let r = wrong_login(&server, email1).await;
        assert_eq!(status(&r), 401, "wrong login {n}: {}", r.text());
    }
    let wrong = change_password(&server, &user1, "not-my-current-password-1", NEW_PW).await;
    assert_eq!(status(&wrong), 403, "the third failure: {}", wrong.text());
    // Now the right current password: refused, because 2 login failures and 1 password failure
    // are 3 failures of one email.
    let r = change_password(&server, &user1, USER_PW, NEW_PW).await;
    let login_after = login(&server, &server.client(), email1, USER_PW).await;
    let me_after = status(&user1.get("/api/v1/me").send().await);
    assert_eq!(
        status(&r),
        403,
        "login failures count toward the password change; got {}: {}",
        status(&r),
        r.text()
    );
    assert_eq!(r.body, wrong.body, "same body as a wrong current password");
    assert_eq!(hash_of(&owner, email1).await, hash1, "nothing changed");
    assert_eq!(me_after, 200, "the session is still valid");
    assert_eq!(
        status(&login_after),
        429,
        "the password failure counts toward the login: {}",
        login_after.text()
    );
    assert_eq!(
        denied_password_records(&owner, &id1).await,
        2,
        "1 wrong current password + 1 record for the transition"
    );

    // Case 2: the budget is spent by password changes first; the login is the first refused call.
    let email2 = "budget.two@example.test";
    create_user(&server, &admin, email2, USER_PW).await;
    let user2 = signed_in(&server, email2, USER_PW).await;
    let id2 = user_id_of(&owner, email2).await;
    let hash2 = hash_of(&owner, email2).await;
    let throttled_before = throttled_login_records(&owner).await;
    for n in 1..=2 {
        let r = change_password(&server, &user2, "not-my-current-password-1", NEW_PW).await;
        assert_eq!(status(&r), 403, "wrong current password {n}: {}", r.text());
    }
    let r = wrong_login(&server, email2).await;
    assert_eq!(
        status(&r),
        401,
        "the third failure is a login: {}",
        r.text()
    );
    let right_login = login(&server, &server.client(), email2, USER_PW).await;
    let r = change_password(&server, &user2, USER_PW, NEW_PW).await;
    assert_eq!(
        status(&right_login),
        429,
        "password failures count toward the login: {}",
        right_login.text()
    );
    assert_eq!(
        status(&r),
        403,
        "login failure counts toward the password change; got {}: {}",
        status(&r),
        r.text()
    );
    assert_eq!(hash_of(&owner, email2).await, hash2, "nothing changed");
    assert_eq!(
        throttled_login_records(&owner).await - throttled_before,
        1,
        "the login was the first refusal of the state: one throttled record"
    );
    assert_eq!(
        denied_password_records(&owner, &id2).await,
        2,
        "2 wrong current passwords; the refused change after the login's record adds none"
    );
    verify_chain(&audit_rows(&owner).await)
        .unwrap_or_else(|why| panic!("the audit chain is broken: {why}"));
    server.finish().await;
}
