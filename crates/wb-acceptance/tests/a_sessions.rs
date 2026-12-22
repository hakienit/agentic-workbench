//! WB-003 part A, login, session cookie and session life: 3A-12 to 3A-16, 3A-18 to 3A-21 and 3A-34
//! to 3A-36 (amendment D-3).
//! The throttle (3A-17) is in `a_throttle.rs`: it is the one file that sets small limits.

mod a_common;
mod support;

use std::time::Duration;

use a_common::*;
use support::scan::pg_dump_data;
use support::{Response, ServerOpts};

fn status(r: &Response) -> u16 {
    r.status.as_u16()
}

/// The one `Set-Cookie` line of `wb_session`.
fn session_cookie_line(r: &Response) -> String {
    let lines: Vec<&str> = r
        .set_cookies()
        .into_iter()
        .filter(|l| l.starts_with("wb_session="))
        .collect();
    assert_eq!(
        lines.len(),
        1,
        "exactly one wb_session Set-Cookie, got {lines:?}"
    );
    lines[0].to_string()
}

fn cookie_value(line: &str) -> String {
    line.split(';')
        .next()
        .and_then(|p| p.strip_prefix("wb_session="))
        .unwrap_or("")
        .trim()
        .to_string()
}

/// The attributes of a `Set-Cookie` line, sorted. Never the value: it is a live session token.
fn attributes(line: &str) -> Vec<String> {
    let mut attrs: Vec<String> = line
        .split(';')
        .skip(1)
        .map(|a| a.trim().to_string())
        .collect();
    attrs.sort();
    attrs
}

/// `WB_PUBLIC_URL` (`None`: `http://127.0.0.1:<port>`) and whether its cookie carries `Secure`.
const COOKIE_CASES: [(Option<&str>, bool); 5] = [
    (None, false),
    (Some("http://localhost:3000"), false),
    (Some("https://wb.test"), true),
    (Some("https://127.0.0.1"), true),
    (Some("https://localhost"), true),
];

fn expected_attributes(secure: bool) -> Vec<&'static str> {
    let mut want = vec!["HttpOnly", "Path=/", "SameSite=Lax"];
    if secure {
        want.push("Secure");
    }
    want
}

async fn server_at(db: &support::db::TestDb, public_url: Option<&str>) -> support::Server {
    let mut opts = ServerOpts::for_db(db);
    opts.public_url = public_url.map(str::to_string);
    support::Server::start(opts).await
}

fn session_id_of(cookie: &str) -> String {
    lower_hex_sha256(cookie)
}

// ---------------------------------------------------------------------------------------------
// 3A-12
// ---------------------------------------------------------------------------------------------

/// 3A-12: Given an active user, when `POST /auth/login` receives the right email and password, then
/// it answers 200 with the `UserDto` and a `Set-Cookie: wb_session=<value>` that has `HttpOnly`,
/// `SameSite=Lax`, `Path=/` and no `Domain`; no `Secure` here, over http on loopback (D-3).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a12_login_answers_200_with_a_hardened_session_cookie() {
    let (_db, server) = admin_server(|o| o).await;
    let c = server.client();
    let r = login(&server, &c, ADMIN_EMAIL, ADMIN_PW).await;
    assert_eq!(status(&r), 200, "login: {}", r.text());

    let user = r.json();
    assert_eq!(user["email"], ADMIN_EMAIL);
    assert_eq!(user["isInstallationAdmin"], true);
    assert_eq!(user["status"], "active");
    assert!(
        user["id"].is_string() && user["displayName"].is_string(),
        "{user}"
    );
    let object = user.as_object().unwrap();
    assert!(
        !object
            .keys()
            .any(|k| k.to_lowercase().contains("password") || k.to_lowercase().contains("hash")),
        "the UserDto must carry no password or hash field: {user}"
    );

    let line = session_cookie_line(&r);
    let attrs = attributes(&line);
    assert_eq!(attrs, expected_attributes(false), "cookie attributes");
    assert!(
        !attrs
            .iter()
            .any(|a| a.to_ascii_lowercase().starts_with("domain")),
        "the cookie must have no Domain attribute: {attrs:?}"
    );
    let value = cookie_value(&line);
    assert!(
        value.len() == 43
            && value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "contract 2.6: the cookie value is 43 characters of base64url"
    );
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-13
// ---------------------------------------------------------------------------------------------

/// 3A-13: Given a successful login, when `user_session` is read, then its `id` equals the
/// lowercase hex SHA-256 of the cookie value and the cookie value itself appears in no column of
/// any table (a `pg_dump --data-only` of the whole database is searched).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a13_session_id_is_the_sha256_of_the_cookie() {
    let (db, server) = admin_server(|o| o).await;
    let c = server.client();
    let r = login(&server, &c, ADMIN_EMAIL, ADMIN_PW).await;
    assert_eq!(status(&r), 200);
    let cookie = cookie_value(&session_cookie_line(&r));
    assert!(!cookie.is_empty());

    let owner = db.owner().await;
    let ids = texts(&owner, "SELECT id FROM user_session").await;
    assert_eq!(ids, vec![session_id_of(&cookie)], "user_session.id");

    let dump = pg_dump_data(&db.owner_url).await.expect("pg_dump runs");
    assert!(
        !dump.contains(&cookie),
        "the cookie value appears in the database dump"
    );
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-14
// ---------------------------------------------------------------------------------------------

/// 3A-14: Given a request that carries a valid session cookie S1, when `POST /auth/login`
/// succeeds, then S1 is revoked (`revoked_at` set) and the answer carries a different cookie value.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a14_login_revokes_the_session_it_arrived_with() {
    let (db, server) = admin_server(|o| o).await;
    let c = server.client();
    let first = login(&server, &c, ADMIN_EMAIL, ADMIN_PW).await;
    assert_eq!(status(&first), 200);
    let s1 = cookie_value(&session_cookie_line(&first));
    assert_eq!(
        c.session().as_deref(),
        Some(s1.as_str()),
        "the client sends S1 next"
    );

    let second = login(&server, &c, ADMIN_EMAIL, ADMIN_PW).await;
    assert_eq!(status(&second), 200, "second login: {}", second.text());
    let s2 = cookie_value(&session_cookie_line(&second));
    assert_ne!(s1, s2, "the answer must carry a new cookie value");

    let owner = db.owner().await;
    let revoked_s1: bool = owner
        .query_one(
            "SELECT revoked_at IS NOT NULL FROM user_session WHERE id = $1",
            &[&session_id_of(&s1)],
        )
        .await
        .unwrap()
        .get(0);
    let revoked_s2: bool = owner
        .query_one(
            "SELECT revoked_at IS NOT NULL FROM user_session WHERE id = $1",
            &[&session_id_of(&s2)],
        )
        .await
        .unwrap()
        .get(0);
    assert!(revoked_s1, "S1 must be revoked");
    assert!(!revoked_s2, "S2 must be live");

    let old = server.client();
    old.set_session(Some(&s1));
    assert_eq!(
        status(&old.get("/api/v1/me").send().await),
        401,
        "S1 is dead"
    );
    assert_eq!(status(&c.get("/api/v1/me").send().await), 200, "S2 works");
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-15
// ---------------------------------------------------------------------------------------------

/// 3A-15: Given a wrong password, an unknown email, or a disabled account (per case), when
/// `POST /auth/login` is called, then the answer is 401 and its body is byte-identical in the
/// three cases.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a15_login_failures_have_identical_401_bodies() {
    let (db, server) = admin_server(|o| o).await;
    let admin = admin_client(&server).await;
    create_user(&server, &admin, "soon.disabled@example.test", USER_PW).await;
    // The account is disabled in the database, so this test does not depend on the disable route.
    db.owner()
        .await
        .execute(
            "UPDATE app_user SET status = 'disabled' WHERE email = 'soon.disabled@example.test'",
            &[],
        )
        .await
        .unwrap();

    let attempts = [
        ("wrong password", ADMIN_EMAIL, "not-the-right-password-9"),
        (
            "unknown email",
            "nobody.here@example.test",
            "whatever-password-77",
        ),
        // The right password of a disabled account must not get through, nor say so.
        ("disabled account", "soon.disabled@example.test", USER_PW),
    ];
    let mut bodies: Vec<(&str, Vec<u8>)> = Vec::new();
    for (name, email, password) in attempts {
        let c = server.client();
        let r = login(&server, &c, email, password).await;
        assert_eq!(status(&r), 401, "{name}: {}", r.text());
        assert!(
            r.set_cookies()
                .iter()
                .all(|l| !l.starts_with("wb_session=") || cookie_value(l).is_empty()),
            "{name}: a failed login must not set a session"
        );
        bodies.push((name, r.body.to_vec()));
    }
    for (name, body) in &bodies[1..] {
        assert_eq!(
            body, &bodies[0].1,
            "the 401 body of `{name}` differs from the one of `{}`",
            bodies[0].0
        );
    }
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-16
// ---------------------------------------------------------------------------------------------

/// 3A-16: Given a login attempt that succeeds, or fails for an existing user, or fails for an
/// unknown email (per case), when the attempt ends, then one `auth.login` `AuditRecord` exists with
/// `outcome` `success`, `denied` and `denied`, `actor_id` set only when the user exists, and no
/// password or token in `details`. Login is the one route whose 401 is audited (T-9). Contract 2.11
/// adds: the unknown email is never written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a16_every_login_attempt_is_audited() {
    let (db, server) = admin_server(|o| o).await;
    let owner = db.owner().await;
    let admin_id: String = owner
        .query_one("SELECT id::text FROM app_user", &[])
        .await
        .unwrap()
        .get(0);
    let unknown_email = "nobody.audited@example.test";
    let wrong_password = "wrong-audited-password-5";

    let c = server.client();
    let ok = login(&server, &c, ADMIN_EMAIL, ADMIN_PW).await;
    assert_eq!(status(&ok), 200);
    let cookie = c.session().expect("a session cookie");
    let c2 = server.client();
    assert_eq!(
        status(&login(&server, &c2, ADMIN_EMAIL, wrong_password).await),
        401
    );
    let c3 = server.client();
    assert_eq!(
        status(&login(&server, &c3, unknown_email, wrong_password).await),
        401
    );

    let rows = owner
        .query(
            "SELECT outcome, actor_id::text, details::text FROM audit_record
             WHERE action = 'auth.login' ORDER BY chain_seq",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(rows.len(), 3, "one auth.login record per attempt");
    let cases = [
        ("success", Some(admin_id.as_str())),
        ("denied", Some(admin_id.as_str())),
        ("denied", None),
    ];
    for (i, (outcome, actor)) in cases.iter().enumerate() {
        let row = &rows[i];
        assert_eq!(row.get::<_, String>(0), *outcome, "attempt {i}: outcome");
        assert_eq!(
            row.get::<_, Option<String>>(1).as_deref(),
            *actor,
            "attempt {i}: actor_id is set only when the user exists"
        );
        let details: String = row.get(2);
        for secret in [ADMIN_PW, wrong_password, cookie.as_str()] {
            assert!(
                !details.contains(secret),
                "attempt {i}: a secret is in details"
            );
        }
        assert!(
            !details.contains("nobody.audited"),
            "attempt {i}: the unknown email must not be written (contract 2.11)"
        );
    }
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-18
// ---------------------------------------------------------------------------------------------

/// 3A-18: Given a valid session, when `GET /me` is called, then it answers 200 with the `UserDto`
/// of that user. The session lives in the database, so it survives a restart of the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a18_me_returns_the_user_of_the_session() {
    let (_db, mut server) = admin_server(|o| o).await;
    let c = server.client();
    let login_body = login(&server, &c, ADMIN_EMAIL, ADMIN_PW).await.json();
    let me = c.get("/api/v1/me").send().await;
    assert_eq!(status(&me), 200, "{}", me.text());
    assert_eq!(
        me.json(),
        login_body,
        "GET /me returns the UserDto of the login"
    );
    assert_eq!(me.json()["email"], ADMIN_EMAIL);

    server.restart().await;
    let me = c.get("/api/v1/me").send().await;
    assert_eq!(
        status(&me),
        200,
        "the session survives a restart: {}",
        me.text()
    );
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-19
// ---------------------------------------------------------------------------------------------

/// 3A-19: Given a valid session, when `POST /auth/logout` is called, then it answers 204 and
/// `revoked_at` of that session is set.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a19_logout_revokes_the_session() {
    let (db, server) = admin_server(|o| o).await;
    let c = admin_client(&server).await;
    let cookie = c.session().expect("a session cookie");
    let id = session_id_of(&cookie);
    let owner = db.owner().await;
    async fn revoked(owner: &support::db::Session, id: &str) -> bool {
        owner
            .query_one(
                "SELECT revoked_at IS NOT NULL FROM user_session WHERE id = $1",
                &[&id],
            )
            .await
            .unwrap()
            .get::<_, bool>(0)
    }
    assert!(!revoked(&owner, &id).await, "live before logout");

    let r = c.post("/api/v1/auth/logout").send().await;
    assert_eq!(status(&r), 204, "logout: {}", r.text());
    assert!(r.body.is_empty(), "204 has no body");
    assert!(revoked(&owner, &id).await, "revoked_at must be set");
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-20
// ---------------------------------------------------------------------------------------------

/// 3A-20: Given a revoked, unknown or malformed `wb_session` value (per case), when `GET /me` is
/// called, then it answers 401.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a20_me_refuses_revoked_unknown_and_malformed_cookies() {
    let (_db, server) = admin_server(|o| o).await;

    // Revoked: sign in, keep the value, sign out.
    let c = admin_client(&server).await;
    let revoked = c.session().expect("a session cookie");
    assert_eq!(status(&c.post("/api/v1/auth/logout").send().await), 204);

    let cases: Vec<(&str, String)> = vec![
        ("revoked", revoked),
        ("unknown, well formed", "A".repeat(43)),
        ("malformed, too short", "short".to_string()),
        ("malformed, 42 characters", "B".repeat(42)),
        ("malformed, 44 characters", "C".repeat(44)),
        ("malformed, bad characters", "!".repeat(43)),
    ];
    for (name, value) in cases {
        let probe = server.client();
        probe.set_session(Some(&value));
        let r = probe.get("/api/v1/me").send().await;
        assert_eq!(status(&r), 401, "{name}: {}", r.text());
        assert_eq!(error_of(&r).0, "auth.unauthenticated", "{name}");
    }
    let r = server.client().get("/api/v1/me").send().await;
    assert_eq!(status(&r), 401, "no cookie at all");
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-21
// ---------------------------------------------------------------------------------------------

/// 3A-21: Given short session lifetimes (T-3; 5 s absolute and 4 s idle in case 1, so the idle margin
/// is wide, and 2 s idle in case 2), a session older than the absolute
/// lifetime, or unused for longer than the idle lifetime (per case), when `GET /me` is called, then
/// it answers 401. Both decisions use the Postgres clock, so the waits below read it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a21_sessions_expire_by_absolute_and_by_idle_lifetime() {
    // Case 1: the absolute lifetime (5 s). The session is used every 100 ms, so it is never idle;
    // the idle lifetime is 4 s, 40 poll intervals, so a stall of the test host cannot turn this case
    // into an idle expiry. The server refuses an idle lifetime above the absolute one (contract 2.3),
    // so 4 s is the widest idle margin below an absolute lifetime of 5 s. It must still stop working
    // once `expires_at` has passed.
    let (db, server) = admin_server(|o| {
        o.env("WB_SESSION_ABSOLUTE_TTL_SECONDS", "5")
            .env("WB_SESSION_IDLE_TTL_SECONDS", "4")
    })
    .await;
    let owner = db.owner().await;
    let c = admin_client(&server).await;
    let id = session_id_of(&c.session().unwrap());
    let first = c.get("/api/v1/me").send().await;
    assert_eq!(
        status(&first),
        200,
        "a fresh session works: {}",
        first.text()
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let r = c.get("/api/v1/me").send().await;
        if status(&r) == 401 {
            break;
        }
        assert_eq!(status(&r), 200);
        assert!(
            std::time::Instant::now() < deadline,
            "the session never expired although its absolute lifetime is 5 s"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let row = owner
        .query_one(
            "SELECT expires_at <= now(), last_seen_at > now() - interval '4 seconds', revoked_at IS NULL
             FROM user_session WHERE id = $1",
            &[&id],
        )
        .await
        .unwrap();
    assert!(
        row.get::<_, bool>(0),
        "the 401 came before expires_at passed on the Postgres clock"
    );
    assert!(
        row.get::<_, bool>(1),
        "the session was used within the idle lifetime (4 s), so only the absolute lifetime can have ended it"
    );
    assert!(row.get::<_, bool>(2), "the session was not revoked");
    server.finish().await;

    // Case 2: the idle lifetime. The absolute lifetime is long; the session is left alone until
    // the Postgres clock says it has been unused for more than 2 seconds.
    let server = support::Server::start(
        ServerOpts::for_db(&db)
            .env("WB_SESSION_ABSOLUTE_TTL_SECONDS", "100")
            .env("WB_SESSION_IDLE_TTL_SECONDS", "2"),
    )
    .await;
    let c = admin_client(&server).await;
    let id = session_id_of(&c.session().unwrap());
    assert_eq!(
        status(&c.get("/api/v1/me").send().await),
        200,
        "a fresh session works"
    );
    a_common::poll("the session has been unused for 2.2 s (Postgres clock)", Duration::from_secs(30), || {
        let (owner, id) = (&owner, id.clone());
        async move {
            owner
                .query_one(
                    "SELECT last_seen_at < now() - interval '2.2 seconds' FROM user_session WHERE id = $1",
                    &[&id],
                )
                .await
                .unwrap()
                .get::<_, bool>(0)
        }
    })
    .await;
    let r = c.get("/api/v1/me").send().await;
    assert_eq!(
        status(&r),
        401,
        "an idle session must be refused: {}",
        r.text()
    );
    let row = owner
        .query_one(
            "SELECT expires_at > now(), revoked_at IS NULL FROM user_session WHERE id = $1",
            &[&id],
        )
        .await
        .unwrap();
    assert!(row.get::<_, bool>(0), "the absolute lifetime had not ended");
    assert!(row.get::<_, bool>(1), "the session was not revoked");
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-34 to 3A-36 (amendment D-3)
// ---------------------------------------------------------------------------------------------

/// 3A-34: Given `WB_PUBLIC_URL` is `http://` on `127.0.0.1` or `localhost`, or `https://` on a
/// public host, `127.0.0.1` or `localhost` (per case), when a login succeeds, then the attributes of
/// the session cookie are exactly `HttpOnly`, `SameSite=Lax`, `Path=/`, plus `Secure` in the `https`
/// cases only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a34_secure_follows_the_public_url_at_login() {
    let (db, first) = admin_server(|o| o).await;
    first.finish().await;
    for (public_url, secure) in COOKIE_CASES {
        let server = server_at(&db, public_url).await;
        let r = login(&server, &server.client(), ADMIN_EMAIL, ADMIN_PW).await;
        assert_eq!(status(&r), 200, "{public_url:?}: {}", r.text());
        assert_eq!(
            attributes(&session_cookie_line(&r)),
            expected_attributes(secure),
            "{public_url:?}"
        );
        server.finish().await;
    }
}

/// 3A-35: Given the same cases, when the session is cleared (sign-out; password change), then the
/// clearing cookie has the attributes of the login cookie of that case plus `Max-Age=0`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a35_the_clearing_cookie_matches_the_login_cookie() {
    let (db, first) = admin_server(|o| o).await;
    first.finish().await;
    let mut password = ADMIN_PW.to_string();
    for (i, (public_url, secure)) in COOKIE_CASES.into_iter().enumerate() {
        let server = server_at(&db, public_url).await;
        let next_password = format!("changed-password-{i}-d3");
        for action in ["sign-out", "password change"] {
            let c = server.client();
            let r = login(&server, &c, ADMIN_EMAIL, &password).await;
            assert_eq!(status(&r), 200, "{public_url:?}: {}", r.text());
            let mut want = attributes(&session_cookie_line(&r));
            assert_eq!(want, expected_attributes(secure), "{public_url:?}");
            want.push("Max-Age=0".to_string());
            want.sort();

            let cleared = if action == "sign-out" {
                c.post("/api/v1/auth/logout").send().await
            } else {
                seed(&server, "new password", &next_password);
                let body = serde_json::json!({
                    "currentPassword": password,
                    "newPassword": next_password,
                });
                password.clone_from(&next_password);
                c.post("/api/v1/me/password").json(&body).send().await
            };
            assert_eq!(status(&cleared), 204, "{public_url:?} {action}");
            let line = session_cookie_line(&cleared);
            assert_eq!(cookie_value(&line), "", "{public_url:?} {action}");
            assert_eq!(attributes(&line), want, "{public_url:?} {action}");
        }
        server.finish().await;
    }
}

/// 3A-36: Given an `https` configuration and a login sent to `Host: 127.0.0.1:<port>` with
/// `X-Forwarded-Proto: http`, or an `http` loopback configuration and `X-Forwarded-Proto: https`
/// (per case), when the login is answered, then `Secure` follows the configuration and not the
/// header. The `https` configuration accepts that `Host` (the listen address is always served).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a36_secure_ignores_the_request_headers() {
    let (db, first) = admin_server(|o| o).await;
    first.finish().await;
    for (public_url, forwarded, secure) in [
        (Some("https://wb.test"), "http", true),
        (None, "https", false),
    ] {
        let server = server_at(&db, public_url).await;
        seed(&server, "login password", ADMIN_PW);
        let host = format!("127.0.0.1:{}", server.port());
        let r = server
            .client()
            .post("/api/v1/auth/login")
            .header("host", &host)
            .header("x-forwarded-proto", forwarded)
            .json(&serde_json::json!({"email": ADMIN_EMAIL, "password": ADMIN_PW}))
            .send()
            .await;
        assert_eq!(status(&r), 200, "{public_url:?}: {}", r.text());
        assert_eq!(
            attributes(&session_cookie_line(&r)),
            expected_attributes(secure),
            "{public_url:?} with X-Forwarded-Proto: {forwarded}"
        );
        server.finish().await;
    }
}
