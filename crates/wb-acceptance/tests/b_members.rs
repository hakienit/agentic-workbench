//! WB-003 part B, memberships and roles: 3B-11 to 3B-17 (the `members` routes of the three scopes and
//! the role inheritance through `GET /projects/{projectId}` and the create routes). 3B-18 (the
//! permission function per role) is unit level in `crates/wb-server/src/policy.rs`: there is no
//! black-box form, and 3B-03, 3B-16 and 3B-17 exercise it end to end.
//!
//! Roles that are not what the test proves are seeded with SQL as the database owner
//! (`World::grant`). A test that needs two admins of an organization seeds the second one.

mod a_common;
mod b_common;
mod support;

use b_common::*;
use serde_json::{Value, json};
use support::Client;

/// One scope of the three, with the ids needed to seed a role at it and to read its rows.
struct Scope {
    name: &'static str,
    id: String,
    org: String,
    ws: Option<String>,
    project: Option<String>,
}

impl Scope {
    async fn grant(&self, w: &World, user: &str, role: &str) {
        w.grant(
            user,
            &self.org,
            self.ws.as_deref(),
            self.project.as_deref(),
            role,
        )
        .await;
    }

    async fn rows(&self, w: &World, user: &str) -> i64 {
        membership_rows(
            &w.owner,
            user,
            &self.org,
            self.ws.as_deref(),
            self.project.as_deref(),
        )
        .await
    }

    async fn roles(&self, w: &World, user: &str) -> Vec<String> {
        membership_roles(
            &w.owner,
            user,
            &self.org,
            self.ws.as_deref(),
            self.project.as_deref(),
        )
        .await
    }

    async fn put(&self, c: &Client, user: &str, role: &str) -> support::Response {
        put_member(c, self.name, &self.id, user, role).await
    }

    async fn delete(&self, c: &Client, user: &str) -> support::Response {
        delete_member(c, self.name, &self.id, user).await
    }
}

/// An organization, a workspace and a project, created through the routes by the installation
/// admin; returns the three scopes. `tag` makes the slugs unique.
async fn scopes(w: &World, tag: &str) -> Vec<Scope> {
    let org = mk_org(&w.admin, &format!("{tag}-org")).await;
    let ws = mk_ws(&w.admin, &org, &format!("{tag}-ws")).await;
    let project = mk_project(&w.admin, &ws, &format!("{tag}-project")).await;
    vec![
        Scope {
            name: "organizations",
            id: org.clone(),
            org: org.clone(),
            ws: None,
            project: None,
        },
        Scope {
            name: "workspaces",
            id: ws.clone(),
            org: org.clone(),
            ws: Some(ws.clone()),
            project: None,
        },
        Scope {
            name: "projects",
            id: project.clone(),
            org,
            ws: Some(ws),
            project: Some(project),
        },
    ]
}

/// The `MembershipDto` of a `PUT` for `user` at `scope`: a row exactly at that scope.
fn assert_membership_dto(dto: &Value, scope: &Scope, user: &str, email: &str, role: &str) {
    assert_eq!(dto["userId"], user, "{}: userId in {dto}", scope.name);
    assert_eq!(dto["email"], email, "{}: email", scope.name);
    assert!(
        dto["displayName"].is_string(),
        "{}: displayName",
        scope.name
    );
    assert_eq!(dto["role"], role, "{}: role", scope.name);
    assert_eq!(
        dto["organizationId"],
        scope.org.as_str(),
        "{}: organizationId",
        scope.name
    );
    assert!(dto["createdAt"].is_string(), "{}: createdAt", scope.name);
    match scope.name {
        "organizations" => {
            assert!(
                dto["workspaceId"].is_null(),
                "organization row has a workspaceId: {dto}"
            );
            assert!(
                dto["projectId"].is_null(),
                "organization row has a projectId: {dto}"
            );
        }
        "workspaces" => {
            assert_eq!(dto["workspaceId"], scope.id.as_str(), "workspaceId");
            assert!(
                dto["projectId"].is_null(),
                "workspace row has a projectId: {dto}"
            );
        }
        _ => assert_eq!(dto["projectId"], scope.id.as_str(), "projectId"),
    }
}

/// (denied records of `action`, all audit records, `wb_authz_denied_total{action}`).
async fn denied_state(w: &World, action: &str) -> (usize, i64, u64) {
    (
        audit_of(&w.owner, action, "denied").await.len(),
        audit_total(&w.owner).await,
        authz_denied(&w.server, action).await,
    )
}

/// D-2: call it right after the first 403 of `actor` for `action`, with the `denied_state` taken
/// before that request. The first 403 appended one `denied` record of the actor and counted +1; the
/// repeat sent by `repeat` (inside the 60 s window) answers 403 again, appends nothing and counts +1
/// again.
async fn assert_first_then_repeat<F, Fut>(
    w: &World,
    action: &str,
    actor: &str,
    what: &str,
    before: (usize, i64, u64),
    repeat: F,
) where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = support::Response>,
{
    let (records, total, counted) = before;
    let denied = audit_of(&w.owner, action, "denied").await;
    assert_eq!(
        denied.len(),
        records + 1,
        "{what}: the first 403 appends one record"
    );
    assert_eq!(
        denied.last().unwrap().0.as_deref(),
        Some(actor),
        "{what}: actor_id"
    );
    assert_eq!(
        audit_total(&w.owner).await,
        total + 1,
        "{what}: exactly one record"
    );
    assert_eq!(
        authz_denied(&w.server, action).await,
        counted + 1,
        "{what}: the first 403 is counted"
    );

    let r = repeat().await;
    assert_eq!(status(&r), 403, "{what}: repeat: {}", r.text());
    assert_eq!(
        denied_state(w, action).await,
        (records + 1, total + 1, counted + 2),
        "{what}: a repeat inside the window appends nothing and is counted"
    );
}

// ---------------------------------------------------------------------------------------------
// 3B-11
// ---------------------------------------------------------------------------------------------

/// 3B-11: Given an `admin` of the scope, a `maintainer` of it, a non-member, an invalid role, and an
/// unknown `userId` (per case), when `PUT /{scope}/{id}/members/{userId}` is called, then the answers
/// are 200 with the row, 403, 404, 400 with `field = role`, and 404 with `field = userId`. Run for
/// the organization, the workspace and the project.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b11_put_member_answers_per_role_of_the_caller_and_per_input() {
    let w = world_with(|o| o.metrics_token(METRICS_TOKEN)).await;
    for scope in scopes(&w, "put").await {
        let name = scope.name;
        let (scope_admin, admin) = w.user(&format!("{name}-admin")).await;
        scope.grant(&w, &scope_admin, "admin").await;
        let (maintainer, maintainer_client) = w.user(&format!("{name}-maintainer")).await;
        scope.grant(&w, &maintainer, "maintainer").await;
        let (_outsider, outsider) = w.user(&format!("{name}-outsider")).await;
        let (target, _) = w.user(&format!("{name}-target")).await;
        let target_email = format!("{name}-target@example.test");

        // admin: 200 with the row.
        let r = scope.put(&admin, &target, "viewer").await;
        assert_eq!(status(&r), 200, "{name}: admin PUT: {}", r.text());
        assert_membership_dto(&r.json(), &scope, &target, &target_email, "viewer");
        assert_eq!(
            scope.roles(&w, &target).await,
            vec!["viewer"],
            "{name}: the stored row"
        );
        // GET members lists rows exactly at this scope, and the new row is one of them.
        let r = get(&admin, &members_path(name, &scope.id)).await;
        assert_eq!(status(&r), 200, "{name}: GET members: {}", r.text());
        let rows = r.json()["items"].as_array().expect("items").clone();
        assert!(
            rows.iter()
                .any(|m| m["userId"] == target.as_str() && m["role"] == "viewer"),
            "{name}: the new member is not listed: {rows:?}"
        );
        for row in &rows {
            assert_eq!(
                row["organizationId"],
                scope.org.as_str(),
                "{name}: a row of another organization"
            );
        }

        // maintainer: 403, nothing changes.
        let before = denied_state(&w, "membership.set").await;
        let r = scope.put(&maintainer_client, &target, "admin").await;
        assert_eq!(status(&r), 403, "{name}: maintainer PUT: {}", r.text());
        assert_eq!(error_of(&r), ("auth.forbidden".to_string(), None), "{name}");
        // D-2: the first 403 of this maintainer is audited, a repeat inside the window is not.
        assert_first_then_repeat(&w, "membership.set", &maintainer, name, before, || {
            scope.put(&maintainer_client, &target, "admin")
        })
        .await;
        assert_eq!(
            scope.roles(&w, &target).await,
            vec!["viewer"],
            "{name}: unchanged by the 403"
        );

        // non-member: 404, nothing changes.
        let r = scope.put(&outsider, &target, "admin").await;
        assert_eq!(status(&r), 404, "{name}: non-member PUT: {}", r.text());
        assert_eq!(error_of(&r), ("not_found".to_string(), None), "{name}");
        assert_eq!(
            scope.roles(&w, &target).await,
            vec!["viewer"],
            "{name}: unchanged by the 404"
        );

        // invalid role, with a real user: 400 field role. Several shapes of "invalid".
        for (what, body) in [
            ("unknown role", json!({"role": "owner"})),
            ("empty role", json!({"role": ""})),
            ("upper case role", json!({"role": "Admin"})),
            ("missing role", json!({})),
        ] {
            let r = send(
                &admin,
                "PUT",
                &format!("{}/{target}", members_path(name, &scope.id)),
                Some(body),
            )
            .await;
            assert_eq!(status(&r), 400, "{name}: {what}: {}", r.text());
            assert_eq!(
                error_of(&r),
                ("input.invalid".to_string(), Some("role".to_string())),
                "{name}: {what}"
            );
        }
        assert_eq!(
            scope.roles(&w, &target).await,
            vec!["viewer"],
            "{name}: unchanged by the 400s"
        );

        // unknown userId, with a valid role: 404 field userId.
        let rows_before = table_counts(&w.owner, &["membership"]).await;
        let r = scope.put(&admin, UNKNOWN_ID, "viewer").await;
        assert_eq!(status(&r), 404, "{name}: unknown user: {}", r.text());
        assert_eq!(
            error_of(&r),
            ("not_found".to_string(), Some("userId".to_string())),
            "{name}: unknown user"
        );
        assert_eq!(
            table_counts(&w.owner, &["membership"]).await,
            rows_before,
            "{name}: no row"
        );
    }
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-12
// ---------------------------------------------------------------------------------------------

/// 3B-12: Given a user who already has a role in a scope, when the same `PUT` is sent twice with
/// different roles, or twice at the same time with the same role (per case), then exactly one
/// `membership` row exists and it holds the last role. Run at the organization (NULL workspace and
/// project in the unique key), the workspace and the project; the concurrent case also on a user
/// who has no row yet, where the two requests race to insert.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t3b12_put_twice_keeps_one_row_with_the_last_role() {
    let w = world().await;
    for scope in scopes(&w, "twice").await {
        let name = scope.name;

        // Two PUTs one after the other with different roles.
        let (user, _) = w.user(&format!("{name}-sequential")).await;
        scope.grant(&w, &user, "viewer").await;
        let first = scope.put(&w.admin, &user, "operator").await;
        assert_eq!(status(&first), 200, "{name}: first PUT: {}", first.text());
        let second = scope.put(&w.admin, &user, "maintainer").await;
        assert_eq!(
            status(&second),
            200,
            "{name}: second PUT: {}",
            second.text()
        );
        assert_eq!(
            scope.rows(&w, &user).await,
            1,
            "{name}: one row after two PUTs"
        );
        assert_eq!(
            scope.roles(&w, &user).await,
            vec!["maintainer"],
            "{name}: the last role wins"
        );

        // Two identical PUTs at the same time: on an existing row, and on no row.
        for existing in [true, false] {
            for round in 0..3 {
                let (user, _) = w.user(&format!("{name}-race-{existing}-{round}")).await;
                if existing {
                    scope.grant(&w, &user, "viewer").await;
                }
                let (a, b) = tokio::join!(
                    scope.put(&w.admin, &user, "operator"),
                    scope.put(&w.admin, &user, "operator")
                );
                for r in [&a, &b] {
                    assert_eq!(
                        status(r),
                        200,
                        "{name}: concurrent PUT (existing row: {existing}, round {round}): {}",
                        r.text()
                    );
                    assert_eq!(r.json()["role"], "operator");
                }
                assert_eq!(
                    scope.rows(&w, &user).await,
                    1,
                    "{name}: exactly one row after two concurrent PUTs (existing row: {existing})"
                );
                assert_eq!(scope.roles(&w, &user).await, vec!["operator"], "{name}");
            }
        }
    }
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-13
// ---------------------------------------------------------------------------------------------

/// 3B-13: Given an `admin` of the scope, a `maintainer` of it, a non-member, and an unknown `userId`
/// (per case), when `DELETE /{scope}/{id}/members/{userId}` is called, then the answers are 204, 403,
/// 404 and 404. Run for the three scopes. Extra case of contract 2.15: a real user with no
/// membership at the scope is 404 too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b13_delete_member_answers_per_role_of_the_caller_and_per_target() {
    let w = world_with(|o| o.metrics_token(METRICS_TOKEN)).await;
    for scope in scopes(&w, "del").await {
        let name = scope.name;
        let (scope_admin, admin) = w.user(&format!("{name}-admin")).await;
        scope.grant(&w, &scope_admin, "admin").await;
        let (maintainer, maintainer_client) = w.user(&format!("{name}-maintainer")).await;
        scope.grant(&w, &maintainer, "maintainer").await;
        let (_outsider, outsider) = w.user(&format!("{name}-outsider")).await;
        let (target, _) = w.user(&format!("{name}-target")).await;
        scope.grant(&w, &target, "viewer").await;
        let (no_row, _) = w.user(&format!("{name}-no-row")).await;

        // maintainer: 403, the row stays.
        let before = denied_state(&w, "membership.removed").await;
        let r = scope.delete(&maintainer_client, &target).await;
        assert_eq!(status(&r), 403, "{name}: maintainer DELETE: {}", r.text());
        assert_eq!(error_of(&r), ("auth.forbidden".to_string(), None), "{name}");
        // D-2: the first 403 of this maintainer is audited, a repeat inside the window is not.
        assert_first_then_repeat(&w, "membership.removed", &maintainer, name, before, || {
            scope.delete(&maintainer_client, &target)
        })
        .await;
        assert_eq!(
            scope.rows(&w, &target).await,
            1,
            "{name}: the 403 deleted the row"
        );

        // non-member: 404, the row stays.
        let r = scope.delete(&outsider, &target).await;
        assert_eq!(status(&r), 404, "{name}: non-member DELETE: {}", r.text());
        assert_eq!(error_of(&r).0, "not_found", "{name}");
        assert_eq!(
            scope.rows(&w, &target).await,
            1,
            "{name}: the 404 deleted the row"
        );

        // unknown userId, and a real user with no row at the scope: 404.
        for (what, user) in [
            ("unknown userId", UNKNOWN_ID),
            ("user with no row", no_row.as_str()),
        ] {
            let r = scope.delete(&admin, user).await;
            assert_eq!(status(&r), 404, "{name}: {what}: {}", r.text());
            assert_eq!(error_of(&r).0, "not_found", "{name}: {what}");
        }

        // admin: 204 and the row is gone; a second DELETE is 404.
        let r = scope.delete(&admin, &target).await;
        assert_eq!(status(&r), 204, "{name}: admin DELETE: {}", r.text());
        assert!(r.body.is_empty(), "{name}: a 204 has no body");
        assert_eq!(
            scope.rows(&w, &target).await,
            0,
            "{name}: the row must be gone"
        );
        let r = scope.delete(&admin, &target).await;
        assert_eq!(
            status(&r),
            404,
            "{name}: DELETE of a removed member: {}",
            r.text()
        );
    }
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-14
// ---------------------------------------------------------------------------------------------

/// 3B-14: Given a member of a project, when an `admin` of the scope deletes that membership, then the
/// same user's next `GET /projects/{projectId}` answers 404.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b14_removing_a_membership_hides_the_project_at_once() {
    let w = world().await;
    let scopes = scopes(&w, "revoke").await;
    let project = &scopes[2];
    let (user, client) = w.user("project-member").await;
    let (admin_user, admin) = w.user("project-admin").await;
    project.grant(&w, &admin_user, "admin").await;

    // Given a member of the project (through the route, as an admin of the project).
    let r = project.put(&admin, &user, "viewer").await;
    assert_eq!(status(&r), 200, "PUT project member: {}", r.text());
    let r = get(&client, &format!("{API}/projects/{}", project.id)).await;
    assert_eq!(
        status(&r),
        200,
        "the member reads the project: {}",
        r.text()
    );

    // Roles do not inherit upward: a project-only member cannot see the workspace or organization.
    for path in [
        format!(
            "{API}/workspaces/{}/projects",
            project.ws.as_deref().unwrap()
        ),
        format!("{API}/organizations/{}/workspaces", project.org),
    ] {
        let r = get(&client, &path).await;
        assert_eq!(
            status(&r),
            404,
            "a project-only member reads {path}: {}",
            r.text()
        );
    }

    // When an admin of the scope deletes that membership, the next read is 404.
    let r = project.delete(&admin, &user).await;
    assert_eq!(status(&r), 204, "DELETE project member: {}", r.text());
    let r = get(&client, &format!("{API}/projects/{}", project.id)).await;
    assert_eq!(
        status(&r),
        404,
        "the next GET /projects/{{id}}: {}",
        r.text()
    );
    assert_eq!(error_of(&r), ("not_found".to_string(), None));
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-15
// ---------------------------------------------------------------------------------------------

/// 3B-15: Given the only `admin` of an organization, when `DELETE` of that membership, or `PUT` of
/// another role for it (per case), is sent, then the answer is 409 `conflict.last_admin` and the
/// membership is unchanged. Controls: with a second admin the first can leave (204), and then the
/// second is the last.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b15_the_last_admin_of_an_organization_cannot_leave_or_be_demoted() {
    let w = world().await;
    let org = mk_org(&w.admin, "last-admin-org").await;
    let scope = Scope {
        name: "organizations",
        id: org.clone(),
        org: org.clone(),
        ws: None,
        project: None,
    };
    assert_eq!(
        org_admin_rows(&w.owner, &org).await,
        1,
        "the creator is the only admin"
    );

    let r = scope.delete(&w.admin, &w.admin_id).await;
    assert_eq!(status(&r), 409, "DELETE of the last admin: {}", r.text());
    assert_eq!(error_of(&r), ("conflict.last_admin".to_string(), None));
    for role in ["maintainer", "operator", "viewer"] {
        let r = scope.put(&w.admin, &w.admin_id, role).await;
        assert_eq!(
            status(&r),
            409,
            "PUT {role} for the last admin: {}",
            r.text()
        );
        assert_eq!(
            error_of(&r),
            ("conflict.last_admin".to_string(), None),
            "PUT {role}"
        );
    }
    assert_eq!(
        scope.roles(&w, &w.admin_id).await,
        vec!["admin"],
        "the membership is unchanged"
    );
    assert_eq!(scope.rows(&w, &w.admin_id).await, 1);

    // PUT of the same role (admin) is not a demotion.
    let r = scope.put(&w.admin, &w.admin_id, "admin").await;
    assert_eq!(
        status(&r),
        200,
        "PUT admin for the last admin: {}",
        r.text()
    );

    // Controls: with a second admin, the first may leave; the second is then the last.
    let (second, second_client) = w.user("second-admin").await;
    scope.grant(&w, &second, "admin").await;
    let r = scope.delete(&w.admin, &w.admin_id).await;
    assert_eq!(
        status(&r),
        204,
        "DELETE with a second admin present: {}",
        r.text()
    );
    let r = scope.delete(&second_client, &second).await;
    assert_eq!(
        status(&r),
        409,
        "DELETE of the now last admin: {}",
        r.text()
    );
    assert_eq!(org_admin_rows(&w.owner, &org).await, 1);
    w.server.finish().await;
}

/// 3B-15, concurrency: two admins are the last two of an organization and both leave at the same time
/// (each deletes its own membership, so the loser is still a member and its answer is 409 and never
/// 404 whatever the order). Exactly one answers 204 and the other 409, and one admin is left. In the
/// odd rounds one admin demotes itself instead of leaving: exactly one of the two succeeds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t3b15_two_concurrent_removals_of_the_last_two_admins_leave_one() {
    let w = world().await;
    let (second, second_client) = w.user("racing-admin").await;
    let mut conflicts = 0;
    for round in 0..8 {
        let org = mk_org(&w.admin, &format!("race-org-{round}")).await;
        let scope = Scope {
            name: "organizations",
            id: org.clone(),
            org: org.clone(),
            ws: None,
            project: None,
        };
        scope.grant(&w, &second, "admin").await;
        assert_eq!(
            org_admin_rows(&w.owner, &org).await,
            2,
            "round {round}: two admins"
        );

        let (a, b) = if round % 2 == 0 {
            tokio::join!(
                scope.delete(&w.admin, &w.admin_id),
                scope.delete(&second_client, &second)
            )
        } else {
            tokio::join!(
                scope.put(&w.admin, &w.admin_id, "viewer"),
                scope.delete(&second_client, &second)
            )
        };
        // The invariant first, after every round: exactly one admin is left, never zero.
        let mut statuses = [status(&a), status(&b)];
        assert_eq!(
            org_admin_rows(&w.owner, &org).await,
            1,
            "round {round}: exactly one admin must be left, got answers {statuses:?} \
             (a: {} / b: {})",
            a.text(),
            b.text()
        );
        statuses.sort_unstable();
        let expected = if round % 2 == 0 {
            [204, 409]
        } else {
            [200, 409]
        };
        let alt = [204, 409];
        assert!(
            statuses == expected || (round % 2 == 1 && statuses == alt),
            "round {round}: answers {statuses:?}, expected exactly one success and one 409 \
             (a: {} / b: {})",
            a.text(),
            b.text()
        );
        for r in [&a, &b] {
            if status(r) == 409 {
                assert_eq!(error_of(r).0, "conflict.last_admin", "round {round}");
                conflicts += 1;
            }
        }
    }
    assert!(
        conflicts >= 1,
        "no round answered 409: the last-admin rule never ran"
    );
    w.server.finish().await;
}

/// 3B-15, a removed admin: admin A demotes admin B and makes a third user an admin while B removes A,
/// all at the same time. The requests meet the same organization lock; whichever runs second finds
/// the world changed. Only the invariant is asserted, not the order: the organization keeps at least
/// one admin (never zero); each answer is an allowed one (the in-flight write of the removed admin
/// completes before the removal or is refused with 403, 404 or 409, never a 5xx); the audit chain
/// holds no `membership.set` of A after the removal of A; and once A is removed, a later `PUT` by A
/// answers 404 and changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t3b15_an_admin_removed_by_another_admin_cannot_keep_writing() {
    let w = world().await;
    let (second, second_client) = w.user("remover").await;
    let (bystander, _) = w.user("bystander").await;
    for round in 0..6 {
        let org = mk_org(&w.admin, &format!("removed-org-{round}")).await;
        let scope = Scope {
            name: "organizations",
            id: org.clone(),
            org: org.clone(),
            ws: None,
            project: None,
        };
        scope.grant(&w, &second, "admin").await;

        // A (the creator) demotes B and makes the bystander an admin; B removes A.
        let (demotion, promotion, removal) = tokio::join!(
            scope.put(&w.admin, &second, "viewer"),
            scope.put(&w.admin, &bystander, "admin"),
            scope.delete(&second_client, &w.admin_id)
        );
        let (put, del) = (status(&demotion), status(&removal));
        assert!(
            org_admin_rows(&w.owner, &org).await >= 1,
            "round {round}: the organization has no admin left (demotion {put}: {} / removal {del}: {})",
            demotion.text(),
            removal.text()
        );
        assert!(
            [200, 403, 404, 409].contains(&put),
            "round {round}: demotion by A answered {put}: {}",
            demotion.text()
        );
        assert!(
            [204, 403, 409].contains(&del),
            "round {round}: removal of A answered {del}: {}",
            removal.text()
        );
        assert!(
            [200, 403, 404].contains(&status(&promotion)),
            "round {round}: promotion by A answered {}: {}",
            status(&promotion),
            promotion.text()
        );
        assert!(
            !(put == 200 && del == 204),
            "round {round}: both succeeded, so no admin is left"
        );
        // Order of the audit chain (the records are appended under the organization lock): the
        // removed admin has no `membership.set` record after the removal that took its row.
        let late_writes = w
            .count(&format!(
                "SELECT count(*) FROM audit_record s
                 WHERE s.action = 'membership.set' AND s.outcome = 'success'
                   AND s.organization_id = '{org}'::uuid AND s.actor_id = '{}'::uuid
                   AND s.chain_seq > (SELECT min(r.chain_seq) FROM audit_record r
                         WHERE r.action = 'membership.removed' AND r.outcome = 'success'
                           AND r.organization_id = '{org}'::uuid AND r.actor_id = '{second}'::uuid)",
                w.admin_id
            ))
            .await;
        assert_eq!(
            late_writes, 0,
            "round {round}: the removed admin wrote after its removal"
        );
        if del == 204 {
            assert_eq!(scope.rows(&w, &w.admin_id).await, 0, "round {round}");
            // A is no longer a member: the next write is hidden, not served, and changes nothing.
            let rows_before = scope.rows(&w, &bystander).await;
            let r = scope.put(&w.admin, &bystander, "admin").await;
            assert_eq!(
                status(&r),
                404,
                "round {round}: a removed admin still writes: {}",
                r.text()
            );
            assert_eq!(
                scope.rows(&w, &bystander).await,
                rows_before,
                "round {round}"
            );
        }
    }
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-16
// ---------------------------------------------------------------------------------------------

/// 3B-16: Given an organization-level `viewer`, when `GET /projects/{projectId}` is called for a
/// project in any workspace of that organization, then it answers 200. Two workspaces; a project
/// of another organization stays hidden.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b16_an_organization_viewer_reads_projects_of_every_workspace() {
    let w = world().await;
    let org = mk_org(&w.admin, "inherit-org").await;
    let ws1 = mk_ws(&w.admin, &org, "inherit-ws-1").await;
    let ws2 = mk_ws(&w.admin, &org, "inherit-ws-2").await;
    let p1 = mk_project(&w.admin, &ws1, "inherit-p-1").await;
    let p2 = mk_project(&w.admin, &ws2, "inherit-p-2").await;
    let other_org = mk_org(&w.admin, "inherit-other-org").await;
    let other_ws = mk_ws(&w.admin, &other_org, "inherit-other-ws").await;
    let other = mk_project(&w.admin, &other_ws, "inherit-other-p").await;
    let (viewer, client) = w.user("org-viewer").await;
    w.grant(&viewer, &org, None, None, "viewer").await;

    for (what, project, ws) in [
        ("first workspace", &p1, &ws1),
        ("second workspace", &p2, &ws2),
    ] {
        let r = get(&client, &format!("{API}/projects/{project}")).await;
        assert_eq!(status(&r), 200, "{what}: {}", r.text());
        assert_eq!(r.json()["id"], project.as_str());
        let r = get(&client, &format!("{API}/workspaces/{ws}/projects")).await;
        assert_eq!(status(&r), 200, "{what}: list: {}", r.text());
    }
    let r = get(&client, &format!("{API}/projects/{other}")).await;
    assert_eq!(
        status(&r),
        404,
        "a project of another organization: {}",
        r.text()
    );
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-17
// ---------------------------------------------------------------------------------------------

/// 3B-17: Given a workspace-level `maintainer` of W1 who has no role in W2 (of the same
/// organization), when that user creates a project in W1 and in W2 (per case), then the answers are
/// 201 and 404.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b17_a_workspace_maintainer_creates_in_his_workspace_only() {
    let w = world().await;
    let org = mk_org(&w.admin, "scoped-org").await;
    let w1 = mk_ws(&w.admin, &org, "scoped-w1").await;
    let w2 = mk_ws(&w.admin, &org, "scoped-w2").await;
    let (user, client) = w.user("w1-maintainer").await;
    w.grant(&user, &org, Some(&w1), None, "maintainer").await;

    let r = create_project(&client, &w1, "in-w1").await;
    assert_eq!(status(&r), 201, "project in W1: {}", r.text());
    assert_eq!(r.json()["workspaceId"], w1.as_str());

    let projects_before = table_counts(&w.owner, &["project"]).await;
    let r = create_project(&client, &w2, "in-w2").await;
    assert_eq!(status(&r), 404, "project in W2: {}", r.text());
    assert_eq!(error_of(&r), ("not_found".to_string(), None));
    assert_eq!(
        table_counts(&w.owner, &["project"]).await,
        projects_before,
        "no row in W2"
    );
    let r = get(&client, &format!("{API}/workspaces/{w2}/projects")).await;
    assert_eq!(status(&r), 404, "listing W2: {}", r.text());
    w.server.finish().await;
}
