//! WB-003 part B, AT-01 (AC-01): create an organization, a workspace and a project; 3B-28 runs the
//! sequence under the local configuration (`http://127.0.0.1:<port>`) and under a hosted one
//! (`https://wb.test`, requests carrying `Host: wb.test` and `Origin: https://wb.test`).
//!
//! AT-01 of docs/p0/10 section 4: an admin made by `wb-server admin create` and a user with the role
//! `viewer` at the organization; the admin logs in, creates the three entities and reads each back;
//! the viewer calls `POST /workspaces/{wsId}/projects`; a state-changing request without a matching
//! `Origin` is sent; a `project` row naming the `workspace_id` of another organization is refused by
//! the composite foreign key. Expected: 201 and the GETs return the data, one audit record per
//! create with the right `actor_id` and `action`, the viewer gets 403 and a `denied` record, a
//! missing or wrong `Origin` gets 403. The chain of hashes after the DoD (ADR-0020 is the interim
//! form) is checked with the independent verifier of `a_common`.

mod a_common;
mod b_common;
mod support;

use b_common::*;
use serde_json::json;

/// The statuses AT-01 expects, step by step, in both configurations.
const EXPECTED: &[(&str, u16)] = &[
    ("admin login", 200),
    ("POST /organizations", 201),
    ("POST /organizations/{orgId}/workspaces", 201),
    ("POST /workspaces/{wsId}/projects", 201),
    ("GET /organizations", 200),
    ("GET /organizations/{orgId}/workspaces", 200),
    ("GET /workspaces/{wsId}/projects", 200),
    ("GET /projects/{projectId}", 200),
    ("POST /users (viewer)", 201),
    ("PUT organization member (viewer)", 200),
    ("viewer login", 200),
    ("viewer POST project", 403),
    ("POST /organizations without Origin", 403),
    ("POST /organizations with a foreign Origin", 403),
    ("POST project with organizationId in the body", 400),
    ("no session GET /organizations", 401),
    ("non-member POST workspaces", 404),
    ("composite foreign key rejects a project row", 23503),
];

/// Runs AT-01 and returns the status of each step. Every assertion about data and audit records is
/// made here, so a difference between the two runs can only be a status.
async fn at01(hosted: bool) -> Vec<(&'static str, u16)> {
    let w = world_with(|o| {
        let o = o.metrics_token(METRICS_TOKEN);
        if hosted { o.hosted() } else { o }
    })
    .await;
    let mut steps: Vec<(&'static str, u16)> = Vec::new();
    let mut step = |name: &'static str, r: &support::Response| {
        steps.push((name, status(r)));
    };

    // Login: the cookie is set with the attributes of 3A-12 in both modes.
    let login = w
        .server
        .client()
        .request("POST", &format!("{API}/auth/login"))
        .json(&json!({"email": ADMIN_EMAIL, "password": ADMIN_PW}))
        .send()
        .await;
    step("admin login", &login);
    assert_eq!(status(&login), 200, "login: {}", login.text());
    let cookie = login
        .set_cookies()
        .first()
        .copied()
        .unwrap_or("")
        .to_string();
    let mut attrs: Vec<&str> = cookie.split(';').skip(1).map(str::trim).collect();
    attrs.sort_unstable();
    // D-3: `Secure` for the hosted `https` URL only; absent over http on loopback.
    let mut want = vec!["HttpOnly", "Path=/", "SameSite=Lax"];
    if hosted {
        want.push("Secure");
    }
    assert_eq!(attrs, want, "hosted={hosted}: session cookie attributes");

    // The three creates.
    let org_r = create_org(&w.admin, "at01-org").await;
    step("POST /organizations", &org_r);
    let org_dto = org_r.json();
    let org = org_dto["id"].as_str().unwrap_or_default().to_string();
    let ws_r = create_ws(&w.admin, &org, "at01-ws").await;
    step("POST /organizations/{orgId}/workspaces", &ws_r);
    let ws_dto = ws_r.json();
    let ws = ws_dto["id"].as_str().unwrap_or_default().to_string();
    let project_r = create_project(&w.admin, &ws, "at01-project").await;
    step("POST /workspaces/{wsId}/projects", &project_r);
    let project_dto = project_r.json();
    let project = project_dto["id"].as_str().unwrap_or_default().to_string();
    assert_eq!(ws_dto["organizationId"], org.as_str(), "hosted={hosted}");
    assert_eq!(project_dto["workspaceId"], ws.as_str(), "hosted={hosted}");
    assert_eq!(
        project_dto["organizationId"],
        org.as_str(),
        "hosted={hosted}"
    );

    // GET each back: the data is what the POST answered with.
    let r = get(&w.admin, &format!("{API}/organizations")).await;
    step("GET /organizations", &r);
    assert_eq!(
        r.json()["items"],
        json!([org_dto]),
        "hosted={hosted}: GET /organizations"
    );
    let r = get(&w.admin, &format!("{API}/organizations/{org}/workspaces")).await;
    step("GET /organizations/{orgId}/workspaces", &r);
    assert_eq!(
        r.json()["items"],
        json!([ws_dto]),
        "hosted={hosted}: GET workspaces"
    );
    let r = get(&w.admin, &format!("{API}/workspaces/{ws}/projects")).await;
    step("GET /workspaces/{wsId}/projects", &r);
    assert_eq!(
        r.json()["items"],
        json!([project_dto]),
        "hosted={hosted}: GET projects"
    );
    let r = get(&w.admin, &format!("{API}/projects/{project}")).await;
    step("GET /projects/{projectId}", &r);
    assert_eq!(r.json(), project_dto, "hosted={hosted}: GET project");

    // Setup of AT-01: a plain user with the role viewer at the organization.
    let viewer_email = "viewer@example.test";
    let r = w
        .admin
        .post(&format!("{API}/users"))
        .json(&json!({"email": viewer_email, "displayName": "Viewer", "password": USER_PW}))
        .send()
        .await;
    step("POST /users (viewer)", &r);
    seed(&w.server, "viewer password", USER_PW);
    let viewer_id = r.json()["id"].as_str().unwrap_or_default().to_string();
    let r = put_member(&w.admin, "organizations", &org, &viewer_id, "viewer").await;
    step("PUT organization member (viewer)", &r);
    let viewer = w.server.client();
    let r = login_as(&w, &viewer, viewer_email).await;
    step("viewer login", &r);

    // The viewer cannot create a project: 403 and a denied record.
    let denied_before = audit_of(&w.owner, "project.created", "denied").await.len();
    let counted_before = authz_denied(&w.server, "project.created").await;
    let r = create_project(&viewer, &ws, "by-viewer").await;
    step("viewer POST project", &r);
    let denied = audit_of(&w.owner, "project.created", "denied").await;
    assert_eq!(
        denied.len(),
        denied_before + 1,
        "hosted={hosted}: one denied record"
    );
    assert_eq!(
        denied.last().expect("a denied record").0.as_deref(),
        Some(viewer_id.as_str()),
        "hosted={hosted}: denied actor"
    );
    assert_eq!(
        authz_denied(&w.server, "project.created").await,
        counted_before + 1,
        "hosted={hosted}: the first 403 is counted"
    );

    // D-2: the same refusal again inside the window is still 403, appends nothing and is counted;
    // another action by the same viewer (a workspace) is audited; another actor (a second
    // viewer) is audited. Expiry is unit-tested only.
    let total_before = audit_total(&w.owner).await;
    let r = create_project(&viewer, &ws, "by-viewer-again").await;
    assert_eq!(status(&r), 403, "hosted={hosted}: repeat: {}", r.text());
    assert_eq!(
        audit_of(&w.owner, "project.created", "denied").await.len(),
        denied_before + 1,
        "hosted={hosted}: a repeat inside the window appended a record"
    );
    assert_eq!(
        audit_total(&w.owner).await,
        total_before,
        "hosted={hosted}: a repeat changed the audit table"
    );
    assert_eq!(
        authz_denied(&w.server, "project.created").await,
        counted_before + 2,
        "hosted={hosted}: the repeat is counted"
    );
    let ws_denied_before = audit_of(&w.owner, "workspace.created", "denied")
        .await
        .len();
    let r = create_ws(&viewer, &org, "by-viewer").await;
    assert_eq!(status(&r), 403, "hosted={hosted}: viewer POST workspace");
    assert_eq!(
        audit_of(&w.owner, "workspace.created", "denied")
            .await
            .len(),
        ws_denied_before + 1,
        "hosted={hosted}: another action of the same actor is audited"
    );
    let (other_viewer, other_viewer_client) = {
        let email = "viewer-two@example.test";
        let id = create_user(&w.server, &w.admin, email, USER_PW).await;
        let r = put_member(&w.admin, "organizations", &org, &id, "viewer").await;
        assert_eq!(status(&r), 200, "hosted={hosted}: {}", r.text());
        (id, signed_in(&w.server, email, USER_PW).await)
    };
    let r = create_project(&other_viewer_client, &ws, "by-viewer-two").await;
    assert_eq!(
        status(&r),
        403,
        "hosted={hosted}: second viewer: {}",
        r.text()
    );
    let denied = audit_of(&w.owner, "project.created", "denied").await;
    assert_eq!(
        denied.len(),
        denied_before + 2,
        "hosted={hosted}: another actor is audited"
    );
    assert_eq!(
        denied.last().expect("a denied record").0.as_deref(),
        Some(other_viewer.as_str()),
        "hosted={hosted}: second viewer is the actor"
    );

    // A state-changing request without a matching Origin: 403, nothing created.
    let orgs_before = table_counts(&w.owner, &["organization"]).await;
    let r = w
        .admin
        .request("POST", &format!("{API}/organizations"))
        .without("origin")
        .json(&json!({"slug": "no-origin", "name": "No origin"}))
        .send()
        .await;
    step("POST /organizations without Origin", &r);
    assert_eq!(error_of(&r).0, "request.origin_mismatch", "hosted={hosted}");
    let r = w
        .admin
        .request("POST", &format!("{API}/organizations"))
        .header("origin", "https://evil.example")
        .json(&json!({"slug": "evil-origin", "name": "Evil origin"}))
        .send()
        .await;
    step("POST /organizations with a foreign Origin", &r);
    assert_eq!(error_of(&r).0, "request.origin_mismatch", "hosted={hosted}");
    assert_eq!(
        table_counts(&w.owner, &["organization"]).await,
        orgs_before,
        "hosted={hosted}: an Origin refusal wrote a row"
    );

    // The API never builds a cross-organization row: a body that names organizationId is refused.
    let r = send(
        &w.admin,
        "POST",
        &format!("{API}/workspaces/{ws}/projects"),
        Some(json!({"slug": "cross", "name": "Cross", "organizationId": org})),
    )
    .await;
    step("POST project with organizationId in the body", &r);
    assert_eq!(
        error_of(&r).1.as_deref(),
        Some("organizationId"),
        "hosted={hosted}"
    );

    // SEC-23: no session is 401. SEC-24 and SEC-42: a non-member is 404.
    let r = get(&w.server.client(), &format!("{API}/organizations")).await;
    step("no session GET /organizations", &r);
    let other_org = mk_org(&w.admin, "at01-other-org").await;
    let other_ws = mk_ws(&w.admin, &other_org, "at01-other-ws").await;
    let r = create_ws(&viewer, &other_org, "intruder").await;
    step("non-member POST workspaces", &r);

    // One audit record per create, the right actor and action, in one unbroken chain.
    for (action, target) in [
        ("organization.created", &org),
        ("workspace.created", &ws),
        ("project.created", &project),
    ] {
        let records = audit_of(&w.owner, action, "success").await;
        let mine: Vec<_> = records
            .iter()
            .filter(|r| r.2.as_deref() == Some(target.as_str()))
            .collect();
        assert_eq!(
            mine.len(),
            1,
            "hosted={hosted}: one {action} record for {target}"
        );
        assert_eq!(
            mine[0].0.as_deref(),
            Some(w.admin_id.as_str()),
            "hosted={hosted}: {action} actor"
        );
    }
    verify_chain(&audit_rows(&w.owner).await)
        .unwrap_or_else(|why| panic!("hosted={hosted}: {why}"));

    // The composite foreign key rejects a project row whose workspace belongs to another
    // organization (docs/p0/07 section 2); the owner inserts it directly, as AT-01 says.
    let insert = format!(
        "INSERT INTO project (id, organization_id, workspace_id, slug, name, created_by)
         VALUES (gen_random_uuid(), '{org}', '{other_ws}', 'cross-tenant', 'Cross tenant', '{}')",
        w.admin_id
    );
    let err = w
        .owner
        .execute(insert.as_str(), &[])
        .await
        .expect_err("a project in a workspace of another organization must be refused");
    let sqlstate = err.code().map(|c| c.code().to_string()).unwrap_or_default();
    steps.push((
        "composite foreign key rejects a project row",
        sqlstate.parse().unwrap_or(0),
    ));

    w.server.finish().await;
    steps
}

async fn login_as(w: &World, c: &support::Client, email: &str) -> support::Response {
    login(&w.server, c, email, USER_PW).await
}

/// 3B-28: Given the AT-01 sequence, when it runs under the local configuration
/// (`http://127.0.0.1:<port>`) and under a hosted one (an `https://` public URL), then every step
/// returns the same status in both. The expected statuses are fixed above, so a step that is wrong in
/// both modes fails too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b28_at01_returns_the_same_statuses_locally_and_hosted() {
    let local = at01(false).await;
    let hosted = at01(true).await;
    let expected: Vec<(&str, u16)> = EXPECTED.to_vec();
    assert_eq!(local, expected, "AT-01 under the local configuration");
    assert_eq!(hosted, expected, "AT-01 under the hosted configuration");
    assert_eq!(local, hosted, "a step differs between local and hosted");
}
