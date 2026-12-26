//! WB-003 part B, creation, reading, refusals and tenancy: 3B-01 to 3B-10 (`POST` and `GET` of
//! organizations, workspaces and projects; docs/specs/WB-003.md, 2.15 of the task file).
//!
//! Roles are seeded with SQL as the database owner (`World::grant`), so these tests do not depend on
//! the member routes. 3B-07 needs the `failpoints` build: see `b_common/mod.rs`.

mod a_common;
mod b_common;
mod support;

use b_common::*;
use serde_json::{Value, json};
use support::{Client, Response, Server, ServerOpts, admin_create};

// ---------------------------------------------------------------------------------------------
// 3B-01
// ---------------------------------------------------------------------------------------------

/// 3B-01: Given the right actor for each entity (installation admin for an organization, organization
/// `admin` for a workspace, `maintainer` or `admin` of the workspace for a project; per entity), when
/// the `POST` of 02 section 6.2 is called with a valid `slug` and `name`, then it answers 201 with
/// the DTO, whose `organizationId` and `workspaceId` come from the path and the stored row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b01_each_entity_is_created_by_the_right_actor_with_parent_ids_from_the_path() {
    let w = world().await;

    // Organization: the installation admin.
    let r = create_org(&w.admin, "acme").await;
    assert_eq!(status(&r), 201, "POST /organizations: {}", r.text());
    let org_dto = r.json();
    let org = org_dto["id"].as_str().expect("id").to_string();
    assert!(is_uuid(&org), "OrganizationDto.id: {org_dto}");
    assert_eq!(org_dto["slug"], "acme");
    assert_eq!(org_dto["name"], "Name of acme");
    assert!(org_dto["createdAt"].is_string(), "createdAt: {org_dto}");
    assert_eq!(
        w.count(&format!(
            "SELECT count(*) FROM organization WHERE id = '{org}' AND slug = 'acme'"
        ))
        .await,
        1
    );

    // Workspace: an organization admin who is not the creator.
    let (org_admin, org_admin_client) = w.user("org-admin").await;
    w.grant(&org_admin, &org, None, None, "admin").await;
    let r = create_ws(&org_admin_client, &org, "engineering").await;
    assert_eq!(status(&r), 201, "POST workspaces: {}", r.text());
    let ws_dto = r.json();
    let ws = ws_dto["id"].as_str().expect("id").to_string();
    assert!(is_uuid(&ws), "WorkspaceDto.id: {ws_dto}");
    assert_eq!(
        ws_dto["organizationId"],
        org.as_str(),
        "organizationId is the path's"
    );
    assert_eq!(ws_dto["slug"], "engineering");
    assert_eq!(ws_dto["name"], "Name of engineering");
    assert!(ws_dto["createdAt"].is_string());
    assert_eq!(
        texts(
            &w.owner,
            &format!("SELECT organization_id::text FROM workspace WHERE id = '{ws}'")
        )
        .await,
        vec![org.clone()]
    );

    // Project: a workspace maintainer, then a workspace admin.
    for (name, role) in [("ws-maintainer", "maintainer"), ("ws-admin", "admin")] {
        let (user, client) = w.user(name).await;
        w.grant(&user, &org, Some(&ws), None, role).await;
        let slug = format!("project-by-{role}");
        let r = create_project(&client, &ws, &slug).await;
        assert_eq!(status(&r), 201, "POST projects as {role}: {}", r.text());
        let dto = r.json();
        let id = dto["id"].as_str().expect("id").to_string();
        assert!(is_uuid(&id), "ProjectDto.id: {dto}");
        assert_eq!(
            dto["organizationId"],
            org.as_str(),
            "organizationId is the stored workspace's"
        );
        assert_eq!(dto["workspaceId"], ws.as_str(), "workspaceId is the path's");
        assert_eq!(dto["slug"], slug.as_str());
        assert_eq!(dto["createdBy"], user.as_str(), "createdBy is the caller");
        assert_eq!(
            texts(
                &w.owner,
                &format!(
                    "SELECT organization_id::text || ' ' || workspace_id::text || ' ' || created_by::text
                     FROM project WHERE id = '{id}'"
                )
            )
            .await,
            vec![format!("{org} {ws} {user}")],
            "the stored row"
        );
    }

    // Optional fields come back as given.
    let r = send(
        &w.admin,
        "POST",
        &format!("{API}/workspaces/{ws}/projects"),
        Some(json!({
            "slug": "with-extras", "name": "With extras",
            "description": "A description.", "repoUrl": "https://example.test/repo.git"
        })),
    )
    .await;
    assert_eq!(status(&r), 201, "{}", r.text());
    assert_eq!(r.json()["description"], "A description.");
    assert_eq!(r.json()["repoUrl"], "https://example.test/repo.git");
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-02
// ---------------------------------------------------------------------------------------------

/// 3B-02: Given the three entities created, when the four `GET` routes are called by an authorised
/// member (per route), then each returns exactly the stored data. The reader is an organization
/// `viewer`, and each item equals the DTO the `POST` answered with.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b02_each_get_returns_exactly_the_stored_data() {
    let w = world().await;
    let org_dto = create_org(&w.admin, "reading-org").await.json();
    let org = org_dto["id"].as_str().unwrap().to_string();
    let ws_dto = create_ws(&w.admin, &org, "reading-ws").await.json();
    let ws = ws_dto["id"].as_str().unwrap().to_string();
    let r = send(
        &w.admin,
        "POST",
        &format!("{API}/workspaces/{ws}/projects"),
        Some(json!({
            "slug": "reading-project", "name": "Reading project",
            "description": "Stored description", "repoUrl": "https://example.test/r.git"
        })),
    )
    .await;
    assert_eq!(status(&r), 201, "{}", r.text());
    let project_dto = r.json();
    let project = project_dto["id"].as_str().unwrap().to_string();

    let (viewer, reader) = w.user("reader").await;
    w.grant(&viewer, &org, None, None, "viewer").await;

    let r = get(&reader, &format!("{API}/organizations")).await;
    assert_eq!(status(&r), 200, "{}", r.text());
    assert_eq!(r.json()["items"], json!([org_dto]), "GET /organizations");

    let r = get(&reader, &format!("{API}/organizations/{org}/workspaces")).await;
    assert_eq!(status(&r), 200, "{}", r.text());
    assert_eq!(r.json()["items"], json!([ws_dto]), "GET workspaces");

    let r = get(&reader, &format!("{API}/workspaces/{ws}/projects")).await;
    assert_eq!(status(&r), 200, "{}", r.text());
    assert_eq!(r.json()["items"], json!([project_dto]), "GET projects");

    let r = get(&reader, &format!("{API}/projects/{project}")).await;
    assert_eq!(status(&r), 200, "{}", r.text());
    assert_eq!(r.json(), project_dto, "GET /projects/{{id}}");

    // And the stored row says the same.
    assert_eq!(
        texts(
            &w.owner,
            &format!(
                "SELECT slug || '|' || name || '|' || description || '|' || repo_url
                 FROM project WHERE id = '{project}'"
            )
        )
        .await,
        vec!["reading-project|Reading project|Stored description|https://example.test/r.git"]
    );
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-03
// ---------------------------------------------------------------------------------------------

/// 3B-03: Given a signed-in user who may see the scope but lacks the permission, when the request
/// is sent (per route and role), then the answer is 403 `auth.forbidden` and no row was written.
/// Roles are tried at the organization and at the workspace.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b03_a_member_without_the_permission_gets_403_and_nothing_is_written() {
    let w = world().await;
    let org = mk_org(&w.admin, "refusing-org").await;
    let ws = mk_ws(&w.admin, &org, "refusing-ws").await;

    fn assert_refused(who: &str, what: &str, r: Response) {
        assert_eq!(status(&r), 403, "{who}: {what}: {}", r.text());
        assert_eq!(
            error_of(&r),
            ("auth.forbidden".to_string(), None),
            "{who}: {what}"
        );
    }
    let before = table_counts(&w.owner, &["organization", "workspace", "project"]).await;

    // POST /organizations: a user who is not an installation admin, with no role and with the
    // organization `admin` role (an installation permission is not a scope role).
    let (plain, plain_client) = w.user("plain").await;
    let r = create_org(&plain_client, "plain-org").await;
    assert_refused("user without a role", "POST /organizations", r);
    w.grant(&plain, &org, None, None, "admin").await;
    let r = create_org(&plain_client, "admin-org").await;
    assert_refused("organization admin", "POST /organizations", r);

    // POST workspaces: maintainer, operator, viewer of the organization.
    for role in ["maintainer", "operator", "viewer"] {
        let (user, client) = w.user(&format!("org-{role}")).await;
        w.grant(&user, &org, None, None, role).await;
        let r = create_ws(&client, &org, &format!("ws-by-{role}")).await;
        assert_refused(role, "POST workspaces", r);
    }

    // POST projects: operator and viewer, at the workspace and at the organization.
    for role in ["operator", "viewer"] {
        let (at_ws, c_ws) = w.user(&format!("ws-{role}")).await;
        w.grant(&at_ws, &org, Some(&ws), None, role).await;
        let r = create_project(&c_ws, &ws, &format!("p-by-ws-{role}")).await;
        assert_refused(&format!("workspace {role}"), "POST projects", r);

        let (at_org, c_org) = w.user(&format!("orgwide-{role}")).await;
        w.grant(&at_org, &org, None, None, role).await;
        let r = create_project(&c_org, &ws, &format!("p-by-org-{role}")).await;
        assert_refused(&format!("organization {role}"), "POST projects", r);
    }

    assert_eq!(
        table_counts(&w.owner, &["organization", "workspace", "project"]).await,
        before,
        "a refused request wrote a row"
    );
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-04
// ---------------------------------------------------------------------------------------------

/// The fourteen routes of 3B-04 that take a scope object: both create routes, both list routes, the
/// project read, and the three `members` routes of the three scopes.
fn hidden_routes(
    org: &str,
    ws: &str,
    project: &str,
    user: &str,
) -> Vec<(String, String, Option<Value>)> {
    let body = json!({"slug": "probe", "name": "Probe"});
    let mut routes = vec![
        (
            "POST".to_string(),
            format!("{API}/organizations/{org}/workspaces"),
            Some(body.clone()),
        ),
        (
            "GET".to_string(),
            format!("{API}/organizations/{org}/workspaces"),
            None,
        ),
        (
            "POST".to_string(),
            format!("{API}/workspaces/{ws}/projects"),
            Some(body),
        ),
        (
            "GET".to_string(),
            format!("{API}/workspaces/{ws}/projects"),
            None,
        ),
        ("GET".to_string(), format!("{API}/projects/{project}"), None),
    ];
    for (scope, id) in [
        ("organizations", org),
        ("workspaces", ws),
        ("projects", project),
    ] {
        let base = members_path(scope, id);
        routes.push(("GET".to_string(), base.clone(), None));
        routes.push((
            "PUT".to_string(),
            format!("{base}/{user}"),
            Some(json!({"role": "viewer"})),
        ));
        routes.push(("DELETE".to_string(), format!("{base}/{user}"), None));
    }
    routes
}

/// Calls every hidden route as `c` on the real objects and on ids that exist nowhere. Each real
/// answer must be 404 `not_found` (never 403), and must equal the answer for the missing object
/// byte for byte, so the answer does not confirm that the object exists (docs/p0/08 section 2).
async fn assert_hidden(c: &Client, real: (&str, &str, &str), other_user: &str, who: &str) {
    let real_routes = hidden_routes(real.0, real.1, real.2, other_user);
    let fake_routes = hidden_routes(UNKNOWN_ID, OTHER_ID, UNKNOWN_ID, other_user);
    assert_eq!(real_routes.len(), 14);
    for ((method, path, body), (_, fake_path, _)) in real_routes.into_iter().zip(fake_routes) {
        let r = send(c, &method, &path, body.clone()).await;
        let f = send(c, &method, &fake_path, body).await;
        assert_ne!(
            status(&r),
            403,
            "{who}: {method} {path} leaks existence with 403"
        );
        assert_eq!(status(&r), 404, "{who}: {method} {path}: {}", r.text());
        assert_eq!(
            error_of(&r),
            ("not_found".to_string(), None),
            "{who}: {method} {path}"
        );
        assert_eq!(
            status(&f),
            404,
            "{who}: {method} {fake_path} (missing object)"
        );
        assert_eq!(
            r.body, f.body,
            "{who}: {method} {path}: the answer differs from the one for a missing object"
        );
    }
}

/// 3B-04: Given a signed-in user with no membership in the scope of the object, when the create, list
/// and read routes or any `members` route is called (per route), then the answer is 404, never 403.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b04_a_non_member_gets_404_never_403() {
    let w = world().await;
    let org = mk_org(&w.admin, "hidden-org").await;
    let ws = mk_ws(&w.admin, &org, "hidden-ws").await;
    let project = mk_project(&w.admin, &ws, "hidden-project").await;
    let (_outsider, outsider) = w.user("outsider").await;

    let before = table_counts(&w.owner, &["workspace", "project", "membership"]).await;
    assert_hidden(&outsider, (&org, &ws, &project), &w.admin_id, "outsider").await;
    assert_eq!(
        table_counts(&w.owner, &["workspace", "project", "membership"]).await,
        before,
        "a hidden request wrote a row"
    );
    w.server.finish().await;
}

/// 3B-04 across tenants: an `admin` of organization A gets 404, not 403, for every route on the
/// objects of organization B, and sees only A in `GET /organizations` (SEC-42, hidden-versus-deny).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b04_an_admin_of_organization_a_gets_404_for_the_objects_of_organization_b() {
    let w = world().await;
    let org_a = mk_org(&w.admin, "tenant-a").await;
    let org_b = mk_org(&w.admin, "tenant-b").await;
    let ws_b = mk_ws(&w.admin, &org_b, "ws-b").await;
    let project_b = mk_project(&w.admin, &ws_b, "project-b").await;
    let (user_a, client_a) = w.user("admin-of-a").await;
    w.grant(&user_a, &org_a, None, None, "admin").await;

    assert_hidden(
        &client_a,
        (&org_b, &ws_b, &project_b),
        &user_a,
        "admin of A",
    )
    .await;
    let page = get(&client_a, &format!("{API}/organizations")).await.json();
    assert_eq!(
        ids_of(&page, "id"),
        vec![org_a.clone()],
        "the list holds only A"
    );
    assert_eq!(
        w.count(&format!("SELECT count(*) FROM membership WHERE organization_id = '{org_b}' AND user_id = '{user_a}'"))
            .await,
        0,
        "the refused PUT must not have made A's admin a member of B"
    );
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-05
// ---------------------------------------------------------------------------------------------

/// (action, caller, method, path, body, actor id) of one refused write.
type RefusedCase<'a> = (&'a str, &'a Client, &'a str, String, Option<Value>, &'a str);

/// 3B-05, as changed by D-2 (PM, 2026-12-15): Given a write route refused with 403 (3B-03, 3B-11,
/// 3B-13, and the three installation routes), when the FIRST refusal of an (actor, action) is sent,
/// then one `AuditRecord` with `outcome = denied`, the actor and the attempted action exists, written
/// outside the refused transaction, and `wb_authz_denied_total{action}` rises by 1. A repeat of the
/// same refusal inside the 60 s window answers 403 again, appends nothing and still raises the
/// metric. A 401 or 404 on a write route writes no record and raises no metric (T-9). Window expiry
/// is not tested here: it is unit-tested only (`guard.rs`), because the window is a fixed 60 s with
/// no setting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b05_a_403_on_a_write_route_is_audited_as_denied_and_401_404_are_not() {
    let w = world_with(|o| o.metrics_token(METRICS_TOKEN)).await;
    let org = mk_org(&w.admin, "audited-org").await;
    let ws = mk_ws(&w.admin, &org, "audited-ws").await;
    let (target, _) = w.user("target").await;
    w.grant(&target, &org, None, None, "viewer").await;

    let (plain, plain_client) = w.user("plain").await;
    let (maintainer, maintainer_client) = w.user("maintainer").await;
    w.grant(&maintainer, &org, None, None, "maintainer").await;
    let (operator, operator_client) = w.user("operator").await;
    w.grant(&operator, &org, Some(&ws), None, "operator").await;

    let cases: Vec<RefusedCase> = vec![
        (
            "organization.created",
            &plain_client,
            "POST",
            format!("{API}/organizations"),
            Some(json!({"slug": "denied-org", "name": "Denied"})),
            plain.as_str(),
        ),
        (
            "workspace.created",
            &maintainer_client,
            "POST",
            format!("{API}/organizations/{org}/workspaces"),
            Some(json!({"slug": "denied-ws", "name": "Denied"})),
            maintainer.as_str(),
        ),
        (
            "project.created",
            &operator_client,
            "POST",
            format!("{API}/workspaces/{ws}/projects"),
            Some(json!({"slug": "denied-project", "name": "Denied"})),
            operator.as_str(),
        ),
        (
            "membership.set",
            &maintainer_client,
            "PUT",
            format!("{}/{target}", members_path("organizations", &org)),
            Some(json!({"role": "operator"})),
            maintainer.as_str(),
        ),
        (
            "membership.removed",
            &maintainer_client,
            "DELETE",
            format!("{}/{target}", members_path("organizations", &org)),
            None,
            maintainer.as_str(),
        ),
        // The three installation routes: the plain user is not an installation admin.
        (
            "user.created",
            &plain_client,
            "POST",
            format!("{API}/users"),
            Some(json!({
                "email": "by.plain@example.test", "displayName": "No", "password": USER_PW
            })),
            plain.as_str(),
        ),
        (
            "user.disabled",
            &plain_client,
            "POST",
            format!("{API}/users/{target}/disable"),
            None,
            plain.as_str(),
        ),
        (
            "user.password_reset",
            &plain_client,
            "POST",
            format!("{API}/users/{target}/reset-password"),
            Some(json!({"password": "refused-reset-pw-4821"})),
            plain.as_str(),
        ),
    ];
    seed(&w.server, "refused password", "refused-reset-pw-4821");
    let series_before = authz_denied_series(&w.server).await;
    assert_eq!(
        series_before.len(),
        13,
        "thirteen series: {series_before:?}"
    );
    let mut refusals = 0u64;
    for (action, client, method, path, body, actor) in cases {
        let denied_before = audit_of(&w.owner, action, "denied").await.len();
        let total_before = audit_total(&w.owner).await;
        let metric_before = authz_denied(&w.server, action).await;
        let r = send(client, method, &path, body.clone()).await;
        refusals += 1;
        assert_eq!(status(&r), 403, "{action}: {method} {path}: {}", r.text());
        let denied = audit_of(&w.owner, action, "denied").await;
        assert_eq!(
            denied.len(),
            denied_before + 1,
            "{action}: the first 403 of the (actor, action) appends one denied record"
        );
        assert_eq!(
            authz_denied(&w.server, action).await,
            metric_before + 1,
            "{action}: the first 403 is counted"
        );
        let last = denied.last().unwrap();
        assert_eq!(last.0.as_deref(), Some(actor), "{action}: actor_id");
        assert_eq!(last.1, "user", "{action}: actor_type");
        assert_eq!(
            audit_total(&w.owner).await,
            total_before + 1,
            "{action}: exactly one record, and no success record"
        );
        assert!(
            audit_of(&w.owner, action, "success")
                .await
                .iter()
                .all(|s| s.0.as_deref() != Some(actor)),
            "{action}: the refused action left a success record"
        );
        // D-2: the same refusal again, inside the window: still 403, no record, one more count.
        for n in 1..=2u64 {
            let r = send(client, method, &path, body.clone()).await;
            refusals += 1;
            assert_eq!(
                status(&r),
                403,
                "{action}: repeat {n} stays 403 (never 429): {}",
                r.text()
            );
            assert_eq!(
                error_of(&r),
                ("auth.forbidden".to_string(), None),
                "{action}: repeat {n}"
            );
            assert_eq!(
                audit_of(&w.owner, action, "denied").await.len(),
                denied_before + 1,
                "{action}: repeat {n} inside the window appended a record"
            );
            assert_eq!(
                audit_total(&w.owner).await,
                total_before + 1,
                "{action}: repeat {n} changed the audit table"
            );
            assert_eq!(
                authz_denied(&w.server, action).await,
                metric_before + 1 + n,
                "{action}: repeat {n} is counted although it is not audited"
            );
        }
    }
    // Every 403 above is in the metric, and in no other series than its own action.
    let series_after = authz_denied_series(&w.server).await;
    assert_eq!(
        series_after.iter().map(|s| s.1).sum::<u64>(),
        series_before.iter().map(|s| s.1).sum::<u64>() + refusals,
        "the sum of the thirteen series: {series_after:?}"
    );
    // The membership of `target` is unchanged by the refused PUT and DELETE.
    assert_eq!(
        membership_roles(&w.owner, &target, &org, None, None).await,
        vec!["viewer"]
    );
    // The chain stays valid with the denied records in it.
    verify_chain(&audit_rows(&w.owner).await).expect("audit chain");

    // 401 and 404 on write routes write nothing.
    let (_, outsider) = w.user("outsider").await;
    let nobody = w.server.client();
    let total = audit_total(&w.owner).await;
    let series = authz_denied_series(&w.server).await;
    for (what, client, method, path, body) in [
        (
            "401 POST /organizations",
            &nobody,
            "POST",
            format!("{API}/organizations"),
            Some(json!({"slug": "x", "name": "X"})),
        ),
        (
            "401 POST workspaces",
            &nobody,
            "POST",
            format!("{API}/organizations/{org}/workspaces"),
            Some(json!({"slug": "x", "name": "X"})),
        ),
        (
            "401 PUT member",
            &nobody,
            "PUT",
            format!("{}/{target}", members_path("organizations", &org)),
            Some(json!({"role": "viewer"})),
        ),
        (
            "401 DELETE member",
            &nobody,
            "DELETE",
            format!("{}/{target}", members_path("organizations", &org)),
            None,
        ),
        (
            "404 POST workspaces",
            &outsider,
            "POST",
            format!("{API}/organizations/{org}/workspaces"),
            Some(json!({"slug": "x", "name": "X"})),
        ),
        (
            "404 POST projects",
            &outsider,
            "POST",
            format!("{API}/workspaces/{ws}/projects"),
            Some(json!({"slug": "x", "name": "X"})),
        ),
        (
            "404 PUT member",
            &outsider,
            "PUT",
            format!("{}/{target}", members_path("organizations", &org)),
            Some(json!({"role": "viewer"})),
        ),
        (
            "404 DELETE member",
            &outsider,
            "DELETE",
            format!("{}/{target}", members_path("workspaces", &ws)),
            None,
        ),
    ] {
        let r = send(client, method, &path, body).await;
        let expected = if what.starts_with("401") { 401 } else { 404 };
        assert_eq!(status(&r), expected, "{what}: {}", r.text());
        assert_eq!(
            audit_total(&w.owner).await,
            total,
            "{what} wrote an audit record"
        );
        assert_eq!(
            authz_denied_series(&w.server).await,
            series,
            "{what} is not a 403 and must not be counted"
        );
    }
    w.server.finish().await;
}

/// 3B-05 and 3B-03/3B-04, guard before body (contract 2.10 step 7, review item M3): a caller who is
/// refused gets the refusal, never the 400 of a body that would be invalid. For each create route
/// (organization, workspace, project) the caller is refused (a user who is not an installation admin,
/// a viewer, a non-member) and the body is invalid in five ways: a bad slug and name, an unknown
/// field (`organizationId`), JSON text that does not parse, JSON of the wrong shape, invalid UTF-8.
/// Expected: 403 `auth.forbidden` or 404 `not_found`; never 400, and no row. D-2 (PM, 2026-12-15)
/// changes the audit side: each caller below is a distinct (actor, action), so the FIRST of its five
/// refused bodies appends exactly one `denied` record and the other four append none, and the
/// metric `wb_authz_denied_total{action}` rises by 5 for the caller (every 403 is counted). A 404
/// appends no record and raises no metric.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b05_a_refused_caller_gets_403_or_404_even_when_the_body_is_invalid() {
    let w = world_with(|o| o.metrics_token(METRICS_TOKEN)).await;
    let org = mk_org(&w.admin, "guard-first-org").await;
    let ws = mk_ws(&w.admin, &org, "guard-first-ws").await;
    let (plain, plain_client) = w.user("plain").await;
    let (org_viewer, org_viewer_client) = w.user("org-viewer").await;
    w.grant(&org_viewer, &org, None, None, "viewer").await;
    let (ws_viewer, ws_viewer_client) = w.user("ws-viewer").await;
    w.grant(&ws_viewer, &org, Some(&ws), None, "viewer").await;
    let (_, outsider) = w.user("outsider").await;

    let bodies: Vec<(&str, Vec<u8>)> = vec![
        ("bad slug and name", br#"{"slug":"BAD","name":""}"#.to_vec()),
        (
            "unknown field organizationId",
            format!(r#"{{"slug":"ok","name":"Ok","organizationId":"{org}"}}"#).into_bytes(),
        ),
        ("JSON that does not parse", b"this is not json".to_vec()),
        ("JSON array", b"[]".to_vec()),
        (
            "invalid UTF-8",
            b"{\"slug\":\"ok\",\"name\":\"\xff\xfe\"}".to_vec(),
        ),
    ];
    let orgs_path = format!("{API}/organizations");
    let ws_path = format!("{API}/organizations/{org}/workspaces");
    let project_path = format!("{API}/workspaces/{ws}/projects");
    // (who, caller, actor id, path, action, expected status)
    let cases: Vec<(&str, &Client, &str, &str, &str, u16)> = vec![
        (
            "user who is not an installation admin",
            &plain_client,
            &plain,
            &orgs_path,
            "organization.created",
            403,
        ),
        (
            "organization viewer",
            &org_viewer_client,
            &org_viewer,
            &ws_path,
            "workspace.created",
            403,
        ),
        (
            "non-member",
            &outsider,
            "",
            &ws_path,
            "workspace.created",
            404,
        ),
        (
            "workspace viewer",
            &ws_viewer_client,
            &ws_viewer,
            &project_path,
            "project.created",
            403,
        ),
        (
            "organization viewer",
            &org_viewer_client,
            &org_viewer,
            &project_path,
            "project.created",
            403,
        ),
        (
            "non-member",
            &outsider,
            "",
            &project_path,
            "project.created",
            404,
        ),
    ];

    let tables = ["organization", "workspace", "project"];
    let before = table_counts(&w.owner, &tables).await;
    for (who, client, actor, path, action, expected) in cases {
        let metric_start = authz_denied(&w.server, action).await;
        let denied_start = audit_of(&w.owner, action, "denied").await.len();
        for (n, (what, body)) in bodies.iter().enumerate() {
            let denied_before = audit_of(&w.owner, action, "denied").await.len();
            let total_before = audit_total(&w.owner).await;
            let r = client
                .request("POST", path)
                .header("content-type", "application/json")
                .body(body.as_slice())
                .send()
                .await;
            assert_ne!(
                status(&r),
                400,
                "{who}: {what}: the body was read before the guard: {}",
                r.text()
            );
            assert_eq!(status(&r), expected, "{who}: {what}: {}", r.text());
            let code = if expected == 403 {
                "auth.forbidden"
            } else {
                "not_found"
            };
            assert_eq!(error_of(&r), (code.to_string(), None), "{who}: {what}");
            let denied = audit_of(&w.owner, action, "denied").await;
            if expected == 403 {
                // D-2: the first body of the caller is audited, the other four are in its window.
                let appended = usize::from(n == 0);
                assert_eq!(
                    denied.len(),
                    denied_before + appended,
                    "{who}: {what} (body {n}): {appended} denied record expected"
                );
                if n == 0 {
                    assert_eq!(
                        denied.last().expect("a denied record").0.as_deref(),
                        Some(actor),
                        "{who}: {what}: actor_id"
                    );
                }
                assert_eq!(
                    audit_total(&w.owner).await,
                    total_before + i64::from(n == 0),
                    "{who}: {what} (body {n})"
                );
            } else {
                assert_eq!(
                    denied.len(),
                    denied_before,
                    "{who}: {what}: a 404 is not audited"
                );
                assert_eq!(audit_total(&w.owner).await, total_before, "{who}: {what}");
            }
        }
        // Per caller: 403 means one record and 5 counts, 404 means no record and no count.
        let (records, counted) = if expected == 403 { (1, 5) } else { (0, 0) };
        assert_eq!(
            audit_of(&w.owner, action, "denied").await.len(),
            denied_start + records,
            "{who} on {action}: denied records for five refusals"
        );
        assert_eq!(
            authz_denied(&w.server, action).await,
            metric_start + counted,
            "{who} on {action}: wb_authz_denied_total for five requests"
        );
    }
    assert_eq!(
        table_counts(&w.owner, &tables).await,
        before,
        "a refused request wrote a row"
    );
    w.server.finish().await;
}

/// 3B-05 / D-2, the window key and a flood: Given the 60 s window per (actor id, action), when the
/// same actor is refused again for the same action (in the same scope or in another), then no record
/// is appended and the metric rises; a different action by the same actor appends; a different actor
/// for the same action appends; a 404 appends nothing and counts nothing; and 12 refusals sent at
/// once by one fresh actor append exactly one record and count 12. Expiry of the window is
/// unit-tested only.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t3b05_d2_the_window_is_per_actor_and_per_action_and_a_flood_appends_once() {
    let w = world_with(|o| o.metrics_token(METRICS_TOKEN)).await;
    let org = mk_org(&w.admin, "window-org").await;
    let org2 = mk_org(&w.admin, "window-org-2").await;
    let (target, _) = w.user("target").await;
    w.grant(&target, &org, None, None, "viewer").await;
    let (x, xc) = w.user("maintainer-x").await;
    w.grant(&x, &org, None, None, "maintainer").await;
    w.grant(&x, &org2, None, None, "maintainer").await;
    let (y, yc) = w.user("maintainer-y").await;
    w.grant(&y, &org, None, None, "maintainer").await;
    let (z, zc) = w.user("maintainer-z").await;
    w.grant(&z, &org, None, None, "maintainer").await;
    let (_, outsider) = w.user("outsider").await;
    let workspaces_before = table_counts(&w.owner, &["workspace"]).await;

    let ws_path = format!("{API}/organizations/{org}/workspaces");
    let ws2_path = format!("{API}/organizations/{org2}/workspaces");
    // (denied records of the action, metric of the action)
    let state = |action: &'static str| {
        let (owner, server) = (&w.owner, &w.server);
        async move {
            (
                audit_of(owner, action, "denied").await,
                authz_denied(server, action).await,
            )
        }
    };

    // X: three refusals in one scope, then one in another scope (the key is actor and action).
    let (r0, m0) = state("workspace.created").await;
    for _ in 0..3 {
        let r = send(&xc, "POST", &ws_path, body_json()).await;
        assert_eq!(status(&r), 403, "{}", r.text());
    }
    let r = send(&xc, "POST", &ws2_path, body_json()).await;
    assert_eq!(status(&r), 403, "{}", r.text());
    let (r1, m1) = state("workspace.created").await;
    assert_eq!(r1.len(), r0.len() + 1, "four refusals of X, one record");
    assert_eq!(r1.last().unwrap().0.as_deref(), Some(x.as_str()));
    assert_eq!(m1, m0 + 4, "all four are counted");

    // X, another action: appends.
    let (s0, n0) = state("membership.set").await;
    for _ in 0..2 {
        let r = send(
            &xc,
            "PUT",
            &format!("{}/{target}", members_path("organizations", &org)),
            Some(json!({"role": "operator"})),
        )
        .await;
        assert_eq!(status(&r), 403, "{}", r.text());
    }
    let (s1, n1) = state("membership.set").await;
    assert_eq!(s1.len(), s0.len() + 1, "another action of X appends once");
    assert_eq!(s1.last().unwrap().0.as_deref(), Some(x.as_str()));
    assert_eq!(n1, n0 + 2);
    let (r2, _) = state("workspace.created").await;
    assert_eq!(r2.len(), r1.len(), "the other action left the first alone");

    // Y, the same action: appends; its repeat does not.
    for _ in 0..2 {
        let r = send(&yc, "POST", &ws_path, body_json()).await;
        assert_eq!(status(&r), 403, "{}", r.text());
    }
    let (r3, m3) = state("workspace.created").await;
    assert_eq!(r3.len(), r1.len() + 1, "another actor appends once");
    assert_eq!(r3.last().unwrap().0.as_deref(), Some(y.as_str()));
    assert_eq!(m3, m1 + 2);

    // X is still inside the window; a 404 (outsider) writes nothing and counts nothing.
    let total = audit_total(&w.owner).await;
    let r = send(&xc, "POST", &ws_path, body_json()).await;
    assert_eq!(status(&r), 403, "{}", r.text());
    let r = send(&outsider, "POST", &ws_path, body_json()).await;
    assert_eq!(status(&r), 404, "{}", r.text());
    assert_eq!(audit_total(&w.owner).await, total, "no record");
    assert_eq!(
        authz_denied(&w.server, "workspace.created").await,
        m3 + 1,
        "only the 403 is counted"
    );

    // A flood by one fresh actor, all at once: one record, twelve counts.
    let (f0, fm0) = state("workspace.created").await;
    let zc = std::sync::Arc::new(zc);
    let tasks: Vec<_> = (0..12)
        .map(|_| {
            let (c, path) = (std::sync::Arc::clone(&zc), ws_path.clone());
            tokio::spawn(async move { send(&c, "POST", &path, body_json()).await })
        })
        .collect();
    for t in tasks {
        let r = t.await.expect("the request task did not panic");
        assert_eq!(status(&r), 403, "{}", r.text());
    }
    let (f1, fm1) = state("workspace.created").await;
    assert_eq!(
        f1.len(),
        f0.len() + 1,
        "twelve refusals at once, one record"
    );
    assert_eq!(f1.last().unwrap().0.as_deref(), Some(z.as_str()));
    assert_eq!(fm1, fm0 + 12, "all twelve are counted");

    assert_eq!(
        table_counts(&w.owner, &["workspace"]).await,
        workspaces_before,
        "a refused request wrote a workspace"
    );
    verify_chain(&audit_rows(&w.owner).await).expect("audit chain");
    w.server.finish().await;
}

fn body_json() -> Option<Value> {
    Some(json!({"slug": "refused", "name": "Refused"}))
}

/// 3B-05 / D-2, the metric: Given a fresh server with `WB_METRICS_TOKEN`, then
/// `wb_authz_denied_total` is declared as a counter and has exactly the thirteen action labels of the
/// write routes (four of them for nodes, WB-008 A-04; one of WB-012 3.4, `node.rootful_runtime_accepted`), all at 0; a 400, a 401, a 404, an Origin refusal, a successful write and a wrong
/// current password on `POST /me/password` (which keeps its own rule: every one is audited, none
/// is windowed) leave all thirteen at 0.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b05_d2_the_denied_metric_has_thirteen_labels_and_only_counts_guard_refusals() {
    let w = world_with(|o| o.metrics_token(METRICS_TOKEN)).await;
    let text = metrics_text(&w.server).await;
    assert!(
        text.contains("# TYPE wb_authz_denied_total counter\n"),
        "no counter declaration:\n{text}"
    );
    let expected: Vec<(String, u64)> = [
        "membership.removed",
        "membership.set",
        "node.activated",
        "node.disabled",
        "node.enabled",
        "node.rootful_runtime_accepted",
        "node.token_created",
        "organization.created",
        "project.created",
        "user.created",
        "user.disabled",
        "user.password_reset",
        "workspace.created",
    ]
    .iter()
    .map(|a| (a.to_string(), 0))
    .collect();
    assert_eq!(
        authz_denied_series(&w.server).await,
        expected,
        "the thirteen series at 0"
    );

    let org = mk_org(&w.admin, "metric-org").await; // a successful write
    let (user, user_client) = w.user("changer").await;
    w.grant(&user, &org, None, None, "viewer").await;
    let audit_before = audit_total(&w.owner).await;
    let r = send(
        &w.admin,
        "POST",
        &format!("{API}/organizations"),
        Some(json!({"slug": "BAD", "name": ""})),
    )
    .await;
    assert_eq!(status(&r), 400, "400: {}", r.text());
    let r = send(
        &w.server.client(),
        "POST",
        &format!("{API}/organizations"),
        Some(json!({"slug": "x", "name": "X"})),
    )
    .await;
    assert_eq!(status(&r), 401, "401: {}", r.text());
    let r = send(
        &w.admin,
        "POST",
        &format!("{API}/organizations/{UNKNOWN_ID}/workspaces"),
        Some(json!({"slug": "x", "name": "X"})),
    )
    .await;
    assert_eq!(status(&r), 404, "404: {}", r.text());
    let r = w
        .admin
        .request("POST", &format!("{API}/organizations"))
        .header("origin", "https://evil.example")
        .json(&json!({"slug": "evil", "name": "Evil"}))
        .send()
        .await;
    assert_eq!(status(&r), 403, "Origin: {}", r.text());
    assert_eq!(error_of(&r).0, "request.origin_mismatch");
    assert_eq!(
        audit_total(&w.owner).await,
        audit_before,
        "none of the five refusals above is audited"
    );
    assert_eq!(authz_denied_series(&w.server).await, expected);

    // A wrong current password: 403, a `denied` record each time (not windowed), no authz count.
    let denied_passwords = || async {
        let sql = format!(
            "SELECT count(*) FROM audit_record WHERE action = 'user.password_changed'
               AND outcome = 'denied' AND actor_id = '{user}'::uuid"
        );
        w.count(&sql).await
    };
    assert_eq!(denied_passwords().await, 0);
    seed(&w.server, "wrong current password", "not-my-current-pw-77");
    seed(&w.server, "new password", "brand-new-password-88");
    for n in 1..=2 {
        let r = user_client
            .post(&format!("{API}/me/password"))
            .json(&json!({
                "currentPassword": "not-my-current-pw-77",
                "newPassword": "brand-new-password-88"
            }))
            .send()
            .await;
        assert_eq!(status(&r), 403, "wrong current password {n}: {}", r.text());
        assert_eq!(
            denied_passwords().await,
            n,
            "wrong current password {n}: one record each, the D-2 window does not apply"
        );
    }
    assert_eq!(
        authz_denied_series(&w.server).await,
        expected,
        "POST /me/password is not a guard refusal"
    );
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-06
// ---------------------------------------------------------------------------------------------

/// 3B-06: Given an organization, workspace or project created (per entity), when the transaction
/// commits, then one `AuditRecord` with `action` `organization.created`, `workspace.created` or
/// `project.created`, `outcome = success`, the actor, the target id and the organization id exists.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b06_every_create_leaves_one_success_audit_record() {
    let w = world().await;
    let org = mk_org(&w.admin, "audit-org").await;
    let ws = mk_ws(&w.admin, &org, "audit-ws").await;
    let project = mk_project(&w.admin, &ws, "audit-project").await;

    for (action, target) in [
        ("organization.created", &org),
        ("workspace.created", &ws),
        ("project.created", &project),
    ] {
        let records = audit_of(&w.owner, action, "success").await;
        assert_eq!(
            records.len(),
            1,
            "{action}: one success record, got {records:?}"
        );
        let (actor_id, actor_type, target_id, organization_id) = &records[0];
        assert_eq!(
            actor_id.as_deref(),
            Some(w.admin_id.as_str()),
            "{action}: actor_id"
        );
        assert_eq!(actor_type, "user", "{action}: actor_type");
        assert_eq!(
            target_id.as_deref(),
            Some(target.as_str()),
            "{action}: target_id"
        );
        assert_eq!(
            organization_id.as_deref(),
            Some(org.as_str()),
            "{action}: organization_id"
        );
        assert!(
            audit_of(&w.owner, action, "denied").await.is_empty(),
            "{action}: a successful create left a denied record"
        );
    }
    verify_chain(&audit_rows(&w.owner).await).expect("audit chain");
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-07
// ---------------------------------------------------------------------------------------------

/// 3B-07: Given the failpoint `store.audit_fail` armed, when `POST /workspaces/{wsId}/projects` is
/// called, then it answers 500 and no `project` row exists.
///
/// Needs the `failpoints` build (see `b_common/mod.rs`). The failpoint also breaks login and the
/// other creates, so the first server runs unarmed and makes the organization, the workspace and
/// the session; the second starts on the same database with the failpoint armed and uses that
/// cookie (the shape of `t3a27`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b07_a_failed_audit_append_leaves_no_project() {
    let w = world().await;
    let org = mk_org(&w.admin, "failing-org").await;
    let ws = mk_ws(&w.admin, &org, "failing-ws").await;
    let cookie = w.admin.session().expect("a session cookie");
    w.server.finish().await;

    let armed = Server::start(ServerOpts::for_db(&w.db).failpoints("store.audit_fail")).await;
    let c = armed.client();
    c.set_session(Some(&cookie));
    let audit_before = audit_total(&w.owner).await;
    let r = create_project(&c, &ws, "never-stored").await;
    assert_ne!(
        status(&r),
        201,
        "POST projects succeeded, so the failpoint is not armed: the binary is not a `--features \
         failpoints` build. Build it with `cargo build -p wb-server --features failpoints \
         --target-dir target/wb-acceptance` and set WB_SERVER_BIN"
    );
    assert_eq!(status(&r), 500, "{}", r.text());
    assert_eq!(error_of(&r).0, "internal.error");
    assert_eq!(
        a_common::count(&w.owner, "SELECT count(*) FROM project").await,
        0,
        "no project row may exist"
    );
    assert_eq!(
        audit_total(&w.owner).await,
        audit_before,
        "no audit row may be written"
    );
    armed.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-08
// ---------------------------------------------------------------------------------------------

/// 3B-08: Given a user who is a member of organization O1 only, when `GET /organizations` is called,
/// then the page contains O1 and no other organization. A user with no membership sees none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b08_the_list_holds_only_the_organizations_the_caller_belongs_to() {
    let w = world().await;
    let o1 = mk_org(&w.admin, "list-one").await;
    let _o2 = mk_org(&w.admin, "list-two").await;
    let _o3 = mk_org(&w.admin, "list-three").await;
    let (member, member_client) = w.user("member-of-one").await;
    w.grant(&member, &o1, None, None, "viewer").await;
    let (_, nobody) = w.user("member-of-none").await;

    let r = get(&member_client, &format!("{API}/organizations")).await;
    assert_eq!(status(&r), 200, "{}", r.text());
    assert_eq!(ids_of(&r.json(), "id"), vec![o1.clone()], "only O1");

    let r = get(&nobody, &format!("{API}/organizations")).await;
    assert_eq!(status(&r), 200, "{}", r.text());
    assert_eq!(
        r.json()["items"],
        json!([]),
        "a user with no membership sees no organization"
    );
    w.server.finish().await;
}

/// 3B-08, contract 2.15 ("filtered by membership at any level"): a user whose only role is at one
/// workspace sees the organization of that workspace and no sibling organization.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b08_a_workspace_level_member_sees_the_organization_of_the_workspace_only() {
    let w = world().await;
    let o1 = mk_org(&w.admin, "any-level-one").await;
    let ws1 = mk_ws(&w.admin, &o1, "any-level-ws").await;
    let _o2 = mk_org(&w.admin, "any-level-two").await;
    let (user, client) = w.user("ws-level").await;
    w.grant(&user, &o1, Some(&ws1), None, "viewer").await;

    let r = get(&client, &format!("{API}/organizations")).await;
    assert_eq!(status(&r), 200, "{}", r.text());
    assert_eq!(ids_of(&r.json(), "id"), vec![o1.clone()]);
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-09
// ---------------------------------------------------------------------------------------------

/// 3B-09: Given an installation admin U1, when `POST /organizations` succeeds, then one `membership`
/// row exists for U1 on that organization with role `admin` and `created_by` U1 (PM-2 (b)).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b09_the_creator_gets_an_explicit_admin_membership() {
    let w = world().await;
    let org = mk_org(&w.admin, "creator-org").await;
    let rows = texts(
        &w.owner,
        &format!(
            "SELECT user_id::text || '|' || role || '|' || created_by::text || '|' ||
                    (workspace_id IS NULL)::text || '|' || (project_id IS NULL)::text
             FROM membership WHERE organization_id = '{org}'"
        ),
    )
    .await;
    assert_eq!(
        rows,
        vec![format!("{}|admin|{}|true|true", w.admin_id, w.admin_id)],
        "exactly one membership row on the new organization: the creator as organization admin"
    );
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-10
// ---------------------------------------------------------------------------------------------

/// 3B-10: Given an organization created by installation admin U1, when another installation admin U2
/// who has no membership in it calls `POST /organizations/{orgId}/workspaces`, then the answer is 404
/// (PM-2 (b)). The installation flag is no implicit membership: U2 also gets 404 on every other
/// route of the organization, does not see it in the list, and writes nothing. As a control, U2 is a
/// working installation admin: it creates an organization of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b10_a_second_installation_admin_is_not_implicitly_a_member() {
    let w = world().await;
    let org = mk_org(&w.admin, "first-admins-org").await;
    let ws = mk_ws(&w.admin, &org, "first-admins-ws").await;
    let project = mk_project(&w.admin, &ws, "first-admins-project").await;

    let u2_email = "second.admin@example.test";
    let out = admin_create(&w.db, u2_email, ADMIN_PW).await;
    assert!(
        out.status.success(),
        "second admin create: {}",
        output_text(&out)
    );
    let u2 = signed_in(&w.server, u2_email, ADMIN_PW).await;

    let (workspaces_before, audit_before) = (
        table_counts(&w.owner, &["workspace"]).await,
        audit_total(&w.owner).await,
    );

    let r = create_ws(&u2, &org, "by-second-admin").await;
    assert_eq!(status(&r), 404, "POST workspaces as U2: {}", r.text());
    assert_eq!(error_of(&r), ("not_found".to_string(), None));
    assert_hidden(
        &u2,
        (&org, &ws, &project),
        &w.admin_id,
        "second installation admin",
    )
    .await;
    let r = get(&u2, &format!("{API}/organizations")).await;
    assert_eq!(
        r.json()["items"],
        json!([]),
        "U2 does not see the organization of U1"
    );
    assert_eq!(
        table_counts(&w.owner, &["workspace"]).await,
        workspaces_before,
        "nothing was written"
    );
    assert_eq!(
        audit_total(&w.owner).await,
        audit_before,
        "a 404 writes no audit record"
    );

    // Control: U2 can create its own organization, and U1 does not see that one in turn.
    let own = mk_org(&u2, "second-admins-org").await;
    let r = get(&w.admin, &format!("{API}/organizations")).await;
    assert!(
        !ids_of(&r.json(), "id").contains(&own),
        "U1 sees the organization of U2 without a membership"
    );
    w.server.finish().await;
}
