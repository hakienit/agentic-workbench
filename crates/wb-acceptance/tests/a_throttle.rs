//! WB-003 part A, login throttle: 3A-17. This is the only part A file that sets small limits
//! (`WB_LOGIN_FAIL_LIMIT`, `WB_LOGIN_ADDR_PER_MINUTE`); every other file runs with limits raised.

mod a_common;
mod support;

use a_common::*;
use support::Response;
use support::server::admin_create;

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
