//! WB-003 part A, user management: 3A-22 to 3A-25 (`/users` routes and `POST /me/password`).

mod a_common;
mod support;

use a_common::*;
use std::sync::Arc;

use support::{Client, Response, Server};

fn status(r: &Response) -> u16 {
    r.status.as_u16()
}

/// Signs in `email` twice: two live sessions of one user.
async fn two_sessions(server: &Server, email: &str, password: &str) -> (Client, Client) {
    (
        signed_in(server, email, password).await,
        signed_in(server, email, password).await,
    )
}

async fn me_status(c: &Client) -> u16 {
    status(&c.get("/api/v1/me").send().await)
}

// ---------------------------------------------------------------------------------------------
// 3A-22
// ---------------------------------------------------------------------------------------------

/// 3A-22: Given a user with two live sessions, when an installation admin calls
/// `POST /users/{userId}/disable` or `POST /users/{userId}/reset-password` (per action), then both
/// sessions answer 401 on the very next request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a22_disable_and_reset_password_end_every_session_of_the_user() {
    let (_db, server) = admin_server(|o| o).await;
    let admin = admin_client(&server).await;

    // disable
    let id = create_user(&server, &admin, "to.disable@example.test", USER_PW).await;
    let (s1, s2) = two_sessions(&server, "to.disable@example.test", USER_PW).await;
    assert_eq!(
        (me_status(&s1).await, me_status(&s2).await),
        (200, 200),
        "both sessions live"
    );
    let r = admin
        .post(&format!("/api/v1/users/{id}/disable"))
        .send()
        .await;
    assert_eq!(status(&r), 200, "disable: {}", r.text());
    assert_eq!(r.json()["status"], "disabled");
    assert_eq!(me_status(&s1).await, 401, "session 1 after disable");
    assert_eq!(me_status(&s2).await, 401, "session 2 after disable");
    // The account is dead: the right password no longer signs in.
    let r = login(
        &server,
        &server.client(),
        "to.disable@example.test",
        USER_PW,
    )
    .await;
    assert_eq!(status(&r), 401, "a disabled account cannot sign in");

    // reset-password
    let id = create_user(&server, &admin, "to.reset@example.test", USER_PW).await;
    let (s1, s2) = two_sessions(&server, "to.reset@example.test", USER_PW).await;
    assert_eq!(
        (me_status(&s1).await, me_status(&s2).await),
        (200, 200),
        "both sessions live"
    );
    let new_password = "reset-by-admin-pw-33";
    seed(&server, "reset password", new_password);
    let r = admin
        .post(&format!("/api/v1/users/{id}/reset-password"))
        .json(&serde_json::json!({"password": new_password}))
        .send()
        .await;
    assert_eq!(status(&r), 200, "reset-password: {}", r.text());
    assert_eq!(me_status(&s1).await, 401, "session 1 after reset");
    assert_eq!(me_status(&s2).await, 401, "session 2 after reset");
    let r = login(&server, &server.client(), "to.reset@example.test", USER_PW).await;
    assert_eq!(status(&r), 401, "the old password no longer works");
    let r = login(
        &server,
        &server.client(),
        "to.reset@example.test",
        new_password,
    )
    .await;
    assert_eq!(status(&r), 200, "the new password works: {}", r.text());
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-23
// ---------------------------------------------------------------------------------------------

/// 3A-23: Given an installation admin, when `POST /users` is called with a fresh email and a valid
/// password, a duplicate email in other letter case, or a password under 12 characters (per case),
/// then the answer is 201 with a `UserDto` and no password or hash field, 409, and 400 with
/// `field = password`. Extra cases from contract 2.7 and 2.15: 11 two-byte characters, a password
/// equal to the email, and a body with an unknown field. No case that is refused writes a row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a23_post_users_creates_validates_and_refuses_duplicates() {
    let (db, server) = admin_server(|o| o).await;
    let owner = db.owner().await;
    let admin = admin_client(&server).await;
    async fn users(owner: &support::db::Session) -> i64 {
        a_common::count(owner, "SELECT count(*) FROM app_user").await
    }
    let create = |body: serde_json::Value| {
        let admin = &admin;
        async move { admin.post("/api/v1/users").json(&body).send().await }
    };
    assert_eq!(users(&owner).await, 1);

    // Fresh email and valid password: 201.
    seed(&server, "new user password", USER_PW);
    let r = create(serde_json::json!({
        "email": "Fresh.User@example.test", "displayName": "Fresh User", "password": USER_PW
    }))
    .await;
    assert_eq!(status(&r), 201, "{}", r.text());
    let dto = r.json();
    assert_eq!(dto["email"], "Fresh.User@example.test");
    assert_eq!(dto["displayName"], "Fresh User");
    assert_eq!(
        dto["isInstallationAdmin"], false,
        "the API creates no installation admin"
    );
    assert_eq!(dto["status"], "active");
    for key in dto.as_object().unwrap().keys() {
        let k = key.to_lowercase();
        assert!(
            !k.contains("password") && !k.contains("hash"),
            "the UserDto has a field `{key}`"
        );
    }
    assert!(
        !r.text().contains(USER_PW),
        "the answer must not echo the password"
    );
    assert_eq!(users(&owner).await, 2);

    // The new user can sign in.
    let r = login(
        &server,
        &server.client(),
        "fresh.user@example.test",
        USER_PW,
    )
    .await;
    assert_eq!(
        status(&r),
        200,
        "the new user signs in (email compared without case): {}",
        r.text()
    );

    // Duplicate email in other letter case: 409 with field email.
    seed(&server, "refused password", "duplicate-user-pw-4");
    let r = create(serde_json::json!({
        "email": "FRESH.USER@EXAMPLE.TEST", "displayName": "Again", "password": "duplicate-user-pw-4"
    }))
    .await;
    assert_eq!(status(&r), 409, "{}", r.text());
    assert_eq!(
        error_of(&r),
        ("conflict.duplicate".to_string(), Some("email".to_string()))
    );
    assert_eq!(users(&owner).await, 2, "a duplicate writes no row");

    // Password under 12 characters: 400 with field password, boundary 11.
    for (name, password) in [
        ("5 characters", "short".to_string()),
        ("11 characters", "elevenchars".to_string()),
        ("11 characters of 2 bytes each", "é".repeat(11)),
        ("only whitespace", " ".repeat(14)),
        (
            "equal to the email",
            "same.as.password@example.test".to_string(),
        ),
    ] {
        if !password.trim().is_empty() {
            seed(&server, "refused password", &password);
        }
        let r = create(serde_json::json!({
            "email": "same.as.password@example.test", "displayName": "Weak", "password": password
        }))
        .await;
        assert_eq!(status(&r), 400, "{name}: {}", r.text());
        assert_eq!(
            error_of(&r),
            ("input.invalid".to_string(), Some("password".to_string())),
            "{name}"
        );
        assert_eq!(users(&owner).await, 2, "{name}: no row");
    }
    // The 12th character is the boundary: exactly 12 is accepted.
    seed(&server, "boundary password", "Tw3lve-chars");
    let r = create(serde_json::json!({
        "email": "twelve@example.test", "displayName": "Twelve", "password": "Tw3lve-chars"
    }))
    .await;
    assert_eq!(
        status(&r),
        201,
        "a 12 character password is valid: {}",
        r.text()
    );

    // Unknown field: 400.
    let r = create(serde_json::json!({
        "email": "extra@example.test", "displayName": "Extra", "password": USER_PW, "isInstallationAdmin": true
    }))
    .await;
    assert_eq!(status(&r), 400, "an unknown field is refused: {}", r.text());
    assert_eq!(
        error_of(&r),
        (
            "input.invalid".to_string(),
            Some("isInstallationAdmin".to_string())
        )
    );
    assert_eq!(users(&owner).await, 3, "refused bodies write no row");
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-24
// ---------------------------------------------------------------------------------------------

/// 3A-24: Given a signed-in user who is not an installation admin (answer 403, nothing changed), or
/// an installation admin who names an unknown `userId` on the disable or reset-password route
/// (answer 404) (per route and case), when `GET /users`, `POST /users`, `POST /users/{userId}/disable`
/// or `POST /users/{userId}/reset-password` is called, then the answer is the one given.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a24_users_routes_are_for_installation_admins_only() {
    let (db, server) = admin_server(|o| o).await;
    let owner = db.owner().await;
    let admin = admin_client(&server).await;
    let target = create_user(&server, &admin, "target.user@example.test", USER_PW).await;
    let plain = "plain.user@example.test";
    create_user(&server, &admin, plain, USER_PW).await;
    let user = signed_in(&server, plain, USER_PW).await;
    let before_hash: String = owner
        .query_one(
            "SELECT password_hash FROM app_user WHERE email = 'target.user@example.test'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let users_before = a_common::count(&owner, "SELECT count(*) FROM app_user").await;

    // Not an installation admin: 403 on each route, nothing changed.
    let r = user.get("/api/v1/users").send().await;
    assert_eq!(status(&r), 403, "GET /users: {}", r.text());
    assert_eq!(error_of(&r).0, "auth.forbidden");
    seed(&server, "refused password", "changed-by-plain-pw-6");
    seed(&server, "refused password", "changed-by-admin-pw-7");
    let r = user
        .post("/api/v1/users")
        .json(&serde_json::json!({
            "email": "by.plain.user@example.test", "displayName": "No", "password": USER_PW
        }))
        .send()
        .await;
    assert_eq!(status(&r), 403, "POST /users: {}", r.text());
    let r = user
        .post(&format!("/api/v1/users/{target}/disable"))
        .send()
        .await;
    assert_eq!(status(&r), 403, "disable: {}", r.text());
    let r = user
        .post(&format!("/api/v1/users/{target}/reset-password"))
        .json(&serde_json::json!({"password": "changed-by-plain-pw-6"}))
        .send()
        .await;
    assert_eq!(status(&r), 403, "reset-password: {}", r.text());

    // D-2: each of the three write refusals appended one `denied` record (the first 403 of this
    // actor and action); the same refusal again inside the window answers 403 and appends none.
    let denied = |action: &'static str| {
        let owner = &owner;
        async move {
            a_common::count(
                owner,
                &format!(
                    "SELECT count(*) FROM audit_record WHERE action = '{action}' AND outcome = 'denied'"
                ),
            )
            .await
        }
    };
    let actions = ["user.created", "user.disabled", "user.password_reset"];
    for action in actions {
        assert_eq!(
            denied(action).await,
            1,
            "{action}: the first 403 appends one"
        );
    }
    let total = a_common::count(&owner, "SELECT count(*) FROM audit_record").await;
    let repeats = [
        user.post("/api/v1/users")
            .json(&serde_json::json!({
                "email": "by.plain.user@example.test", "displayName": "No", "password": USER_PW
            }))
            .send()
            .await,
        user.post(&format!("/api/v1/users/{target}/disable"))
            .send()
            .await,
        user.post(&format!("/api/v1/users/{target}/reset-password"))
            .json(&serde_json::json!({"password": "changed-by-plain-pw-6"}))
            .send()
            .await,
    ];
    for (action, r) in actions.iter().zip(&repeats) {
        assert_eq!(status(r), 403, "{action}: repeat: {}", r.text());
        assert_eq!(
            denied(action).await,
            1,
            "{action}: a repeat appended a record"
        );
    }
    assert_eq!(
        a_common::count(&owner, "SELECT count(*) FROM audit_record").await,
        total,
        "the repeats changed the audit table"
    );

    assert_eq!(
        a_common::count(&owner, "SELECT count(*) FROM app_user").await,
        users_before,
        "no user created"
    );
    let row = owner
        .query_one(
            "SELECT status, password_hash FROM app_user WHERE email = 'target.user@example.test'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(
        row.get::<_, String>(0),
        "active",
        "the target is not disabled"
    );
    assert_eq!(
        row.get::<_, String>(1),
        before_hash,
        "the target password is unchanged"
    );
    assert_eq!(
        status(
            &login(
                &server,
                &server.client(),
                "target.user@example.test",
                USER_PW
            )
            .await
        ),
        200,
        "the old password of the target still works"
    );

    // Installation admin, unknown userId: 404.
    let unknown = "0193b5c0-0000-7000-8000-00000000dead";
    let r = admin
        .post(&format!("/api/v1/users/{unknown}/disable"))
        .send()
        .await;
    assert_eq!(status(&r), 404, "disable of an unknown user: {}", r.text());
    assert_eq!(error_of(&r).0, "not_found");
    let r = admin
        .post(&format!("/api/v1/users/{unknown}/reset-password"))
        .json(&serde_json::json!({"password": "changed-by-admin-pw-7"}))
        .send()
        .await;
    assert_eq!(
        status(&r),
        404,
        "reset-password of an unknown user: {}",
        r.text()
    );

    // And the admin may list.
    let r = admin.get("/api/v1/users").send().await;
    assert_eq!(status(&r), 200, "GET /users as admin: {}", r.text());
    assert!(r.json()["items"].is_array());
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-25
// ---------------------------------------------------------------------------------------------

/// 3A-25: Given a signed-in user, when `POST /me/password` is called with the right current
/// password and a valid new one, or with a wrong current password (per case), then the answer is
/// 204 and every session of that user answers 401 afterwards, or 403 and nothing changes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a25_change_password_ends_every_session_or_changes_nothing() {
    let (db, server) = admin_server(|o| o).await;
    let owner = db.owner().await;
    let admin = admin_client(&server).await;
    let email = "changer@example.test";
    create_user(&server, &admin, email, USER_PW).await;
    let (s1, s2) = two_sessions(&server, email, USER_PW).await;
    async fn hash_of(owner: &support::db::Session, email: &str) -> String {
        owner
            .query_one(
                "SELECT password_hash FROM app_user WHERE email = $1",
                &[&email],
            )
            .await
            .unwrap()
            .get::<_, String>(0)
    }
    let before = hash_of(&owner, email).await;
    let new_password = "brand-new-password-88";
    seed(&server, "new password", new_password);
    seed(
        &server,
        "wrong current password",
        "not-my-current-password-1",
    );

    // Wrong current password: 403, nothing changes, the sessions stay.
    let r = s1
        .post("/api/v1/me/password")
        .json(&serde_json::json!({"currentPassword": "not-my-current-password-1", "newPassword": new_password}))
        .send()
        .await;
    assert_eq!(status(&r), 403, "wrong current password: {}", r.text());
    assert_eq!(
        hash_of(&owner, email).await,
        before,
        "the hash is unchanged"
    );
    assert_eq!(
        (me_status(&s1).await, me_status(&s2).await),
        (200, 200),
        "both sessions stay"
    );

    // Right current password, valid new one: 204 and every session ends.
    let r = s1
        .post("/api/v1/me/password")
        .json(&serde_json::json!({"currentPassword": USER_PW, "newPassword": new_password}))
        .send()
        .await;
    assert_eq!(status(&r), 204, "{}", r.text());
    assert_ne!(hash_of(&owner, email).await, before, "the hash changed");
    assert_eq!(
        me_status(&s1).await,
        401,
        "the session that changed the password"
    );
    assert_eq!(me_status(&s2).await, 401, "the other session of the user");
    assert_eq!(
        status(&login(&server, &server.client(), email, USER_PW).await),
        401,
        "the old password no longer works"
    );
    assert_eq!(
        status(&login(&server, &server.client(), email, new_password).await),
        200,
        "the new password works"
    );
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-22 / R-a: a login that races a password reset (black box)
// ---------------------------------------------------------------------------------------------

/// Round count of the race test below. Each round is one reset and `LOGINS` logins at once.
const RACE_ROUNDS: usize = 12;
const RACE_LOGINS: usize = 6;

/// 3A-22 / R-a (security review, HIGH 1): Given a login that verifies the old password while an
/// installation admin resets that password at the same time, when both have ended, then every session
/// that an old-password login got (it answered 200) is revoked: `GET /me` with it answers 401. A login
/// that began after the reset committed fails with 401 (the old password is gone). Without the
/// compare-and-set of the login transaction, a session inserted between the reset's revoke and its
/// commit would survive.
///
/// This is a probabilistic detector, not a proof: it fires `RACE_LOGINS` logins and the reset in the
/// same instant, `RACE_ROUNDS` times, with no sleep, so the race window is hit only when the reset
/// commits between a login's password check and its insert. The assertion cannot fail on a correct
/// server whatever the interleaving. The deterministic proof is the store test (`store_auth.rs`).
/// The test prints how many logins won the race (`--nocapture`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t3a22_a_login_racing_a_reset_never_leaves_a_live_session() {
    let (_db, server) = admin_server(|o| o).await;
    let admin = Arc::new(admin_client(&server).await);
    let email = "racer@example.test";
    let id = create_user(&server, &admin, email, USER_PW).await;

    let mut old = USER_PW.to_string();
    let (mut won, mut failed) = (0usize, 0usize);
    for round in 0..RACE_ROUNDS {
        let new = format!("racing-password-{round:02}-x7");
        seed(&server, "race password", &new);
        seed(&server, "race password", &old);

        let mut logins = Vec::new();
        for _ in 0..RACE_LOGINS {
            let c = server.client();
            let password = old.clone();
            logins.push(tokio::spawn(async move {
                let r = c
                    .post("/api/v1/auth/login")
                    .json(&serde_json::json!({"email": email, "password": password}))
                    .send()
                    .await;
                (c, r)
            }));
        }
        let reset = {
            let (admin, path, new) = (
                Arc::clone(&admin),
                format!("/api/v1/users/{id}/reset-password"),
                new.clone(),
            );
            tokio::spawn(async move {
                admin
                    .post(&path)
                    .json(&serde_json::json!({"password": new}))
                    .send()
                    .await
            })
        };

        let reset = reset.await.expect("the reset task did not panic");
        assert_eq!(status(&reset), 200, "round {round} reset: {}", reset.text());
        for login in logins {
            let (c, r) = login.await.expect("the login task did not panic");
            match status(&r) {
                200 => {
                    won += 1;
                    assert_eq!(
                        me_status(&c).await,
                        401,
                        "round {round}: a login with the OLD password answered 200 and its session \
                         still works after the reset returned (the login raced the reset)"
                    );
                }
                401 => failed += 1,
                other => panic!("round {round}: login answered {other}: {}", r.text()),
            }
        }
        old = new;
    }
    eprintln!(
        "race test: {won} old-password logins won against the reset, {failed} lost, \
         all {won} sessions were revoked"
    );

    // The last reset left exactly the last password.
    let r = login(&server, &server.client(), email, &old).await;
    assert_eq!(status(&r), 200, "the last new password works: {}", r.text());
    server.finish().await;
}
