//! WB-003 part A, HTTP edges: 3A-07 (`Host`) and 3A-08 (`Origin` and content type).

mod a_common;
mod support;

use a_common::*;
use support::{Response, Server, ServerOpts};

fn status(r: &Response) -> u16 {
    r.status.as_u16()
}

// ---------------------------------------------------------------------------------------------
// 3A-07
// ---------------------------------------------------------------------------------------------

/// 3A-07: Given a request whose `Host` is neither `127.0.0.1:<port>`, `localhost:<port>` (local)
/// nor the host of `WB_PUBLIC_URL` (hosted), when any route is called, then the answer is 421; the
/// two local forms and the hosted host are accepted (per case).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a07_host_header_is_checked_on_every_route() {
    let (db, local) = admin_server(|o| o).await;
    let port = local.port();
    let c = local.client();

    // Refused hosts, on a public route, a session route, an unmatched path and a POST.
    for host in [
        "evil.example".to_string(),
        "evil.example:80".to_string(),
        format!("evil.example:{port}"),
        "127.0.0.1".to_string(),
        format!("127.0.0.1:{}", port.wrapping_add(1)),
        format!("localhost:{}", port.wrapping_add(1)),
        "wb.test".to_string(),
    ] {
        for path in ["/healthz", "/readyz", "/api/v1/me", "/no/such/route"] {
            let r = c.get(path).header("host", &host).send().await;
            assert_eq!(status(&r), 421, "GET {path} with Host {host}: {}", r.text());
        }
        let r = c
            .post("/api/v1/auth/login")
            .header("host", &host)
            .json(&serde_json::json!({"email": ADMIN_EMAIL, "password": ADMIN_PW}))
            .send()
            .await;
        assert_eq!(status(&r), 421, "POST login with Host {host}: {}", r.text());
    }
    assert_eq!(
        a_common::count(&db.owner().await, "SELECT count(*) FROM user_session").await,
        0,
        "a login with a refused Host must not create a session"
    );

    // Accepted local forms.
    for host in [format!("127.0.0.1:{port}"), format!("localhost:{port}")] {
        let r = c.get("/healthz").header("host", &host).send().await;
        assert_eq!(status(&r), 200, "GET /healthz with Host {host}");
        let r = c.get("/api/v1/me").header("host", &host).send().await;
        assert_eq!(status(&r), 401, "GET /me with Host {host} reaches auth");
    }
    local.finish().await;

    // Hosted: the host of WB_PUBLIC_URL is accepted, and a host that is not hers is refused.
    let hosted = Server::start(ServerOpts::for_db(&db).hosted()).await;
    let c = hosted.client();
    let r = c.get("/healthz").header("host", "wb.test").send().await;
    assert_eq!(status(&r), 200, "hosted: GET /healthz with Host wb.test");
    let r = c.get("/api/v1/me").header("host", "wb.test").send().await;
    assert_eq!(
        status(&r),
        401,
        "hosted: GET /me with Host wb.test reaches auth"
    );
    for host in ["evil.example", "wb.test.evil.example", "other.test"] {
        let r = c.get("/healthz").header("host", host).send().await;
        assert_eq!(status(&r), 421, "hosted: Host {host}: {}", r.text());
    }
    hosted.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3A-08
// ---------------------------------------------------------------------------------------------

fn login_body() -> serde_json::Value {
    serde_json::json!({"email": ADMIN_EMAIL, "password": ADMIN_PW})
}

/// 3A-08: Given a state-changing request (any method other than GET and HEAD) with a missing or
/// non-matching `Origin`, or with a body and a `Content-Type` other than `application/json` (per
/// case), when it is sent to any route including `POST /auth/login`, then the answer is 403 for
/// the `Origin` case and 415 for the content-type case, and nothing is changed. A POST without a
/// body (logout, disable) needs no `Content-Type` (T-15).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a08_origin_and_content_type_are_checked_on_every_write() {
    let (db, server) = admin_server(|o| o).await;
    let owner = db.owner().await;
    let anon = server.client();
    seed(&server, "login password", ADMIN_PW);

    // The login route, three Origin cases and three content-type cases.
    let missing = anon
        .post("/api/v1/auth/login")
        .without("origin")
        .json(&login_body())
        .send()
        .await;
    assert_eq!(
        status(&missing),
        403,
        "login without Origin: {}",
        missing.text()
    );
    let wrong = anon
        .post("/api/v1/auth/login")
        .header("origin", "http://evil.example")
        .json(&login_body())
        .send()
        .await;
    assert_eq!(
        status(&wrong),
        403,
        "login with Origin of another site: {}",
        wrong.text()
    );
    let wrong_port = anon
        .post("/api/v1/auth/login")
        .header(
            "origin",
            &format!("http://127.0.0.1:{}", server.port().wrapping_add(1)),
        )
        .json(&login_body())
        .send()
        .await;
    assert_eq!(
        status(&wrong_port),
        403,
        "login with Origin of another port: {}",
        wrong_port.text()
    );

    let raw = serde_json::to_vec(&login_body()).unwrap();
    for content_type in [
        "text/plain",
        "application/x-www-form-urlencoded",
        "text/json",
    ] {
        let r = anon
            .post("/api/v1/auth/login")
            .header("content-type", content_type)
            .body(&raw)
            .send()
            .await;
        assert_eq!(
            status(&r),
            415,
            "login with Content-Type {content_type}: {}",
            r.text()
        );
    }
    let r = anon.post("/api/v1/auth/login").body(&raw).send().await;
    assert_eq!(
        status(&r),
        415,
        "login with a body and no Content-Type: {}",
        r.text()
    );

    assert_eq!(
        a_common::count(&owner, "SELECT count(*) FROM user_session").await,
        0,
        "a refused login must not create a session"
    );
    assert_eq!(
        a_common::count(
            &owner,
            "SELECT count(*) FROM audit_record WHERE action = 'auth.login'"
        )
        .await,
        0,
        "a refused login must not be audited as an attempt"
    );

    // An authenticated write: POST /users with a bad Origin or content type creates nothing.
    let admin = admin_client(&server).await;
    seed(&server, "refused password", "never-created-pw-1");
    let users_before = a_common::count(&owner, "SELECT count(*) FROM app_user").await;
    let body = serde_json::to_vec(&serde_json::json!({
        "email": "never@example.test", "displayName": "Never", "password": "never-created-pw-1"
    }))
    .unwrap();
    let r = admin
        .post("/api/v1/users")
        .header("origin", "http://evil.example")
        .header("content-type", "application/json")
        .body(&body)
        .send()
        .await;
    assert_eq!(
        status(&r),
        403,
        "POST /users with a foreign Origin: {}",
        r.text()
    );
    let r = admin
        .post("/api/v1/users")
        .without("origin")
        .header("content-type", "application/json")
        .body(&body)
        .send()
        .await;
    assert_eq!(status(&r), 403, "POST /users without Origin: {}", r.text());
    let r = admin
        .post("/api/v1/users")
        .header("content-type", "text/plain")
        .body(&body)
        .send()
        .await;
    assert_eq!(
        status(&r),
        415,
        "POST /users with Content-Type text/plain: {}",
        r.text()
    );
    assert_eq!(
        a_common::count(&owner, "SELECT count(*) FROM app_user").await,
        users_before,
        "a refused POST /users must not create a user"
    );

    // Any method other than GET and HEAD, on any route (a mounted path with a method that is not
    // mounted, and an unmatched path): the Origin check runs before the 404 of the router.
    for method in ["PUT", "DELETE", "PATCH", "POST"] {
        for path in ["/api/v1/users", "/api/v1/no/such/route"] {
            let r = admin
                .request(method, path)
                .header("origin", "http://evil.example")
                .send()
                .await;
            assert_eq!(
                status(&r),
                403,
                "{method} {path} with a foreign Origin: {}",
                r.text()
            );
            let r = admin.request(method, path).without("origin").send().await;
            assert_eq!(
                status(&r),
                403,
                "{method} {path} without Origin: {}",
                r.text()
            );
        }
    }

    // A foreign Origin on a body-less POST (logout) changes nothing: the session stays valid.
    let r = admin
        .post("/api/v1/auth/logout")
        .header("origin", "http://evil.example")
        .send()
        .await;
    assert_eq!(
        status(&r),
        403,
        "logout with a foreign Origin: {}",
        r.text()
    );
    assert_eq!(
        a_common::count(
            &owner,
            "SELECT count(*) FROM user_session WHERE revoked_at IS NOT NULL"
        )
        .await,
        0,
        "a refused logout must not revoke the session"
    );
    let r = admin.get("/api/v1/me").send().await;
    assert_eq!(status(&r), 200, "the session is still valid");

    // A POST without a body needs no Content-Type: logout answers 204.
    let r = admin.post("/api/v1/auth/logout").send().await;
    assert_eq!(
        status(&r),
        204,
        "logout without a body and without Content-Type: {}",
        r.text()
    );

    server.finish().await;
}
