//! WB-003 part B, D-1 (PM, 2026-12-15): the last ACTIVE admin of an organization. The rule of 3B-15
//! counts only organization-level `admin` rows whose user is `active`, and `POST /users/{userId}/disable`
//! is refused with 409 `conflict.last_admin` when the user is the only active organization-level admin
//! of any live organization (nothing changes, the sessions stay live, no `user.disabled` record).
//! `reset-password` is unaffected. An organization-level `admin` row cannot be given to a disabled user
//! (404, `field = userId`); other levels and other roles can.
//!
//! The organizations here are built with `org_with`: the creator (the installation admin) is removed
//! from the membership table by SQL, so the seeded users are the only organization-level admins and the
//! installation admin only disables (an installation permission, not a scope role, PM-2 (b)).
//!
//! Not covered here: a live organization that is archived (the M1 API has no route that archives).

mod a_common;
mod b_common;
mod support;

use b_common::*;
use serde_json::json;
use support::{Client, Response};

async fn disable(c: &Client, user: &str) -> Response {
    c.post(&format!("{API}/users/{user}/disable")).send().await
}

async fn me(c: &Client) -> u16 {
    status(&c.get(&format!("{API}/me")).send().await)
}

fn assert_last_admin(what: &str, r: &Response) {
    assert_eq!(status(r), 409, "{what}: {}", r.text());
    assert_eq!(
        error_of(r),
        ("conflict.last_admin".to_string(), None),
        "{what}"
    );
}

async fn user_status(w: &World, user: &str) -> String {
    texts(
        &w.owner,
        &format!("SELECT status FROM app_user WHERE id = '{user}'::uuid"),
    )
    .await
    .remove(0)
}

/// Organization-level `admin` rows of `org` whose user is active.
async fn active_admins(w: &World, org: &str) -> i64 {
    w.count(&format!(
        "SELECT count(*) FROM membership m JOIN app_user u ON u.id = m.user_id
         WHERE m.organization_id = '{org}'::uuid AND m.workspace_id IS NULL
           AND m.project_id IS NULL AND m.role = 'admin' AND u.status = 'active'"
    ))
    .await
}

/// `user.disabled` records with `outcome = success` for `user`.
async fn disabled_records(w: &World, user: &str) -> i64 {
    w.count(&format!(
        "SELECT count(*) FROM audit_record WHERE action = 'user.disabled'
           AND outcome = 'success' AND target_id = '{user}'"
    ))
    .await
}

/// An organization whose organization-level admins are exactly `admins` (seeded). The creator, the
/// installation admin, is removed from the membership table again.
async fn org_with(w: &World, slug: &str, admins: &[&str]) -> String {
    let org = mk_org(&w.admin, slug).await;
    for a in admins {
        w.grant(a, &org, None, None, "admin").await;
    }
    let sql = format!(
        "DELETE FROM membership WHERE organization_id = '{org}'::uuid AND user_id = '{}'::uuid",
        w.admin_id
    );
    w.owner
        .execute(sql.as_str(), &[])
        .await
        .unwrap_or_else(|e| panic!("cannot remove the creator's membership: {e}"));
    org
}

fn email_of(name: &str) -> String {
    format!("{name}@example.test")
}

async fn chain_is_intact(w: &World) {
    verify_chain(&audit_rows(&w.owner).await).expect("audit chain");
}

// ---------------------------------------------------------------------------------------------
// Case 1
// ---------------------------------------------------------------------------------------------

/// D-1 case 1: Given the only active admin of one organization, when an installation admin calls
/// `POST /users/{userId}/disable`, then it answers 409 `conflict.last_admin` (again on a second try)
/// and the user is still active, both sessions work, no `user.disabled` record exists, no audit
/// record was added and the chain is intact. The 409 is not a 403: the denied metric stays. A caller
/// who is not an installation admin gets 403 first (the guard comes before the rule).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b15d_the_only_active_admin_of_an_organization_cannot_be_disabled() {
    let w = world_with(|o| o.metrics_token(METRICS_TOKEN)).await;
    let (a, ac) = w.user("only-admin").await;
    let ac2 = signed_in(&w.server, &email_of("only-admin"), USER_PW).await;
    let (_, plain) = w.user("plain").await;
    let org = org_with(&w, "solo-org", &[&a]).await;
    assert_eq!(active_admins(&w, &org).await, 1);

    let audit_before = audit_total(&w.owner).await;
    let metric_before = authz_denied_series(&w.server).await;
    for n in 1..=2 {
        let r = disable(&w.admin, &a).await;
        assert_last_admin(&format!("disable attempt {n}"), &r);
    }
    assert_eq!(user_status(&w, &a).await, "active", "the user stays active");
    assert_eq!(
        (me(&ac).await, me(&ac2).await),
        (200, 200),
        "both sessions of the user still work"
    );
    assert_eq!(disabled_records(&w, &a).await, 0, "no user.disabled record");
    assert_eq!(
        audit_total(&w.owner).await,
        audit_before,
        "a refused disable writes no audit record"
    );
    assert_eq!(
        authz_denied_series(&w.server).await,
        metric_before,
        "a 409 is not counted as a 403"
    );
    assert_eq!(
        membership_roles(&w.owner, &a, &org, None, None).await,
        vec!["admin"]
    );
    chain_is_intact(&w).await;

    let r = disable(&plain, &a).await;
    assert_eq!(status(&r), 403, "not an installation admin: {}", r.text());
    assert_eq!(error_of(&r).0, "auth.forbidden");
    assert_eq!(user_status(&w, &a).await, "active");
    chain_is_intact(&w).await;
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// Case 2
// ---------------------------------------------------------------------------------------------

/// D-1 case 2: Given two active admins A and B of one organization, when the first is disabled the
/// answer is 200 (status `disabled`, sessions revoked, one record), and then disabling the second is
/// 409 `conflict.last_admin` (B stays active, its session works, no record).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b15d_with_two_admins_the_first_disable_is_200_and_the_second_is_409() {
    let w = world().await;
    let (a, ac) = w.user("first-admin").await;
    let (b, bc) = w.user("second-admin").await;
    let org = org_with(&w, "pair-org", &[&a, &b]).await;

    let r = disable(&w.admin, &a).await;
    assert_eq!(status(&r), 200, "disable of the first admin: {}", r.text());
    assert_eq!(r.json()["status"], "disabled");
    assert_eq!(user_status(&w, &a).await, "disabled");
    assert_eq!(me(&ac).await, 401, "the sessions of the disabled admin end");
    assert_eq!(disabled_records(&w, &a).await, 1);
    assert_eq!(active_admins(&w, &org).await, 1);

    let audit_before = audit_total(&w.owner).await;
    let r = disable(&w.admin, &b).await;
    assert_last_admin("disable of the second admin", &r);
    assert_eq!(user_status(&w, &b).await, "active");
    assert_eq!(me(&bc).await, 200, "the session of the last admin works");
    assert_eq!(disabled_records(&w, &b).await, 0);
    assert_eq!(audit_total(&w.owner).await, audit_before);
    assert_eq!(active_admins(&w, &org).await, 1);
    chain_is_intact(&w).await;
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// Case 3
// ---------------------------------------------------------------------------------------------

/// D-1 case 3: Given A the only admin of O1 and one of two admins of O2, when A is disabled, then it
/// answers 409: any organization where A is the last active admin blocks it. Once O1 has a second
/// admin the same call answers 200.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b15d_an_admin_who_is_the_last_one_of_any_organization_cannot_be_disabled() {
    let w = world().await;
    let (a, ac) = w.user("shared-admin").await;
    let (c, _) = w.user("other-admin").await;
    let (d, _) = w.user("new-admin").await;
    let o1 = org_with(&w, "only-org", &[&a]).await;
    let o2 = org_with(&w, "shared-org", &[&a, &c]).await;

    let audit_before = audit_total(&w.owner).await;
    let r = disable(&w.admin, &a).await;
    assert_last_admin("A is the last admin of O1", &r);
    assert_eq!(user_status(&w, &a).await, "active");
    assert_eq!(me(&ac).await, 200, "the session stays live");
    assert_eq!(disabled_records(&w, &a).await, 0);
    assert_eq!(audit_total(&w.owner).await, audit_before);
    assert_eq!(active_admins(&w, &o1).await, 1);
    assert_eq!(active_admins(&w, &o2).await, 2);

    // Control: O1 gets a second admin, then A may be disabled.
    w.grant(&d, &o1, None, None, "admin").await;
    let r = disable(&w.admin, &a).await;
    assert_eq!(
        status(&r),
        200,
        "both organizations keep an admin: {}",
        r.text()
    );
    assert_eq!(user_status(&w, &a).await, "disabled");
    assert_eq!(me(&ac).await, 401);
    assert_eq!(active_admins(&w, &o1).await, 1);
    assert_eq!(active_admins(&w, &o2).await, 1);
    chain_is_intact(&w).await;
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// Case 4
// ---------------------------------------------------------------------------------------------

/// D-1 case 4: Given admins A and B of one organization and B already disabled, then A is the last
/// ACTIVE admin: disabling A is 409, and A cannot be removed (`DELETE`) or demoted (`PUT` of a
/// lower role) either (409 `conflict.last_admin`), although two `admin` rows exist. The same role
/// (`admin`) is not a demotion and is still 200.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b15d_a_disabled_admin_does_not_count_for_disable_removal_or_demotion() {
    let w = world().await;
    let (a, ac) = w.user("active-admin").await;
    let (b, _) = w.user("disabled-admin").await;
    let org = org_with(&w, "disabled-pair-org", &[&a, &b]).await;
    let r = disable(&w.admin, &b).await;
    assert_eq!(
        status(&r),
        200,
        "B is disabled while A is active: {}",
        r.text()
    );
    assert_eq!(org_admin_rows(&w.owner, &org).await, 2, "two admin rows");
    assert_eq!(active_admins(&w, &org).await, 1, "one of them is active");

    let r = disable(&w.admin, &a).await;
    assert_last_admin("disable of A", &r);
    assert_eq!(user_status(&w, &a).await, "active");

    let audit_before = audit_total(&w.owner).await;
    let r = delete_member(&ac, "organizations", &org, &a).await;
    assert_last_admin("A removes itself", &r);
    for role in ["maintainer", "operator", "viewer"] {
        let r = put_member(&ac, "organizations", &org, &a, role).await;
        assert_last_admin(&format!("A demotes itself to {role}"), &r);
    }
    assert_eq!(
        membership_roles(&w.owner, &a, &org, None, None).await,
        vec!["admin"],
        "A's membership is unchanged"
    );
    assert_eq!(org_admin_rows(&w.owner, &org).await, 2);
    assert_eq!(audit_total(&w.owner).await, audit_before);

    let r = put_member(&ac, "organizations", &org, &a, "admin").await;
    assert_eq!(
        status(&r),
        200,
        "the same role is not a demotion: {}",
        r.text()
    );
    assert_eq!(me(&ac).await, 200);
    chain_is_intact(&w).await;
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// Case 5
// ---------------------------------------------------------------------------------------------

/// D-1 case 5: Given a disabled admin B and one active admin A, when A removes B (`DELETE`) in one
/// organization and demotes B (`PUT` viewer) in another, then both are allowed (204 and 200): the
/// disabled admin row does not count, so it never blocks the change.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b15d_a_disabled_admin_can_be_removed_or_demoted_while_an_active_admin_stays() {
    let w = world().await;
    let (a, ac) = w.user("stays-admin").await;
    let (b, _) = w.user("goes-admin").await;
    let o1 = org_with(&w, "remove-org", &[&a, &b]).await;
    let o2 = org_with(&w, "demote-org", &[&a, &b]).await;
    let r = disable(&w.admin, &b).await;
    assert_eq!(status(&r), 200, "B is disabled: {}", r.text());

    let r = delete_member(&ac, "organizations", &o1, &b).await;
    assert_eq!(
        status(&r),
        204,
        "removal of the disabled admin: {}",
        r.text()
    );
    assert_eq!(membership_rows(&w.owner, &b, &o1, None, None).await, 0);

    let r = put_member(&ac, "organizations", &o2, &b, "viewer").await;
    assert_eq!(
        status(&r),
        200,
        "demotion of the disabled admin: {}",
        r.text()
    );
    assert_eq!(r.json()["role"], "viewer");
    assert_eq!(
        membership_roles(&w.owner, &b, &o2, None, None).await,
        vec!["viewer"]
    );
    for org in [&o1, &o2] {
        assert_eq!(active_admins(&w, org).await, 1, "A is still an admin");
    }
    assert_eq!(user_status(&w, &b).await, "disabled", "B stays disabled");
    chain_is_intact(&w).await;
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// Case 6
// ---------------------------------------------------------------------------------------------

/// D-1 case 6: Given a disabled user D, when an organization admin sets D as organization-level
/// `admin`, then the answer is 404 `not_found` with `field = userId` and no row is made or changed
/// (also when D is already a member with a lower role). Unchanged: a non-admin role at the
/// organization (200), `admin` at a workspace (200) and `admin` at a project (200).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b15d_an_organization_admin_row_cannot_be_given_to_a_disabled_user() {
    let w = world().await;
    let (a, ac) = w.user("grants-admin").await;
    let (d, _) = w.user("disabled-user").await;
    let org = org_with(&w, "grant-org", &[&a]).await;
    let ws = mk_ws(&ac, &org, "grant-ws").await;
    let project = mk_project(&ac, &ws, "grant-project").await;
    let r = disable(&w.admin, &d).await;
    assert_eq!(status(&r), 200, "D is disabled: {}", r.text());

    let r = put_member(&ac, "organizations", &org, &d, "admin").await;
    assert_eq!(status(&r), 404, "org-level admin for D: {}", r.text());
    assert_eq!(
        error_of(&r),
        ("not_found".to_string(), Some("userId".to_string()))
    );
    assert_eq!(membership_rows(&w.owner, &d, &org, None, None).await, 0);

    for (scope, id, role, ws_id, project_id) in [
        ("organizations", &org, "maintainer", None, None),
        ("workspaces", &ws, "admin", Some(ws.as_str()), None),
        (
            "projects",
            &project,
            "admin",
            Some(ws.as_str()),
            Some(project.as_str()),
        ),
    ] {
        let r = put_member(&ac, scope, id, &d, role).await;
        assert_eq!(status(&r), 200, "{scope} {role} for D: {}", r.text());
        assert_eq!(r.json()["role"], role, "{scope}");
        let level = if scope == "organizations" {
            (None, None)
        } else {
            (ws_id, project_id)
        };
        assert_eq!(
            membership_roles(&w.owner, &d, &org, level.0, level.1).await,
            vec![role.to_string()],
            "{scope}"
        );
    }

    // D is now an organization-level maintainer: the promotion is still refused and changes nothing.
    let r = put_member(&ac, "organizations", &org, &d, "admin").await;
    assert_eq!(status(&r), 404, "promotion of D: {}", r.text());
    assert_eq!(
        error_of(&r),
        ("not_found".to_string(), Some("userId".to_string()))
    );
    assert_eq!(
        membership_roles(&w.owner, &d, &org, None, None).await,
        vec!["maintainer"]
    );
    assert_eq!(active_admins(&w, &org).await, 1);
    chain_is_intact(&w).await;
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// Case 7
// ---------------------------------------------------------------------------------------------

/// D-1 case 7: Given a user who is no organization-level admin anywhere (a viewer and workspace
/// admin of an organization, and a user with no membership at all), when an installation admin
/// disables each, then both answer 200 as before: status `disabled`, every session revoked
/// (`sessionsRevoked` counts them), one record.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b15d_a_user_who_is_no_admin_anywhere_is_disabled_as_before() {
    let w = world().await;
    let (a, ac) = w.user("org-admin").await;
    let (p, p1) = w.user("member").await;
    let p2 = signed_in(&w.server, &email_of("member"), USER_PW).await;
    let (n, n1) = w.user("no-membership").await;
    let org = org_with(&w, "plain-org", &[&a]).await;
    let ws = mk_ws(&ac, &org, "plain-ws").await;
    w.grant(&p, &org, None, None, "viewer").await;
    w.grant(&p, &org, Some(&ws), None, "admin").await;

    for (who, id, client, sessions) in [("member", &p, &p1, 2), ("no membership", &n, &n1, 1)] {
        assert_eq!(me(client).await, 200, "{who}: session live");
        let r = disable(&w.admin, id).await;
        assert_eq!(status(&r), 200, "{who}: {}", r.text());
        assert_eq!(r.json()["status"], "disabled", "{who}");
        assert_eq!(me(client).await, 401, "{who}: session revoked");
        assert_eq!(user_status(&w, id).await, "disabled", "{who}");
        assert_eq!(disabled_records(&w, id).await, 1, "{who}");
        let revoked = texts(
            &w.owner,
            &format!(
                "SELECT details->>'sessionsRevoked' FROM audit_record
                 WHERE action = 'user.disabled' AND target_id = '{id}'"
            ),
        )
        .await;
        assert_eq!(
            revoked,
            vec![sessions.to_string()],
            "{who}: sessionsRevoked"
        );
    }
    assert_eq!(me(&p2).await, 401, "the second session of the member");
    assert_eq!(me(&ac).await, 200, "the admin is untouched");
    chain_is_intact(&w).await;
    w.server.finish().await;
}

/// D-1 case 7: Given the only admin of an organization, when an installation admin resets the
/// password, then it answers 200 as before (no 409): the sessions end, the new password signs in,
/// the user is still active and still the organization admin.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b15d_reset_password_of_the_last_admin_is_unaffected() {
    let w = world().await;
    let (a, ac) = w.user("reset-admin").await;
    let org = org_with(&w, "reset-org", &[&a]).await;
    let new_password = "reset-last-admin-pw-5521";
    seed(&w.server, "reset password", new_password);

    let r = w
        .admin
        .post(&format!("{API}/users/{a}/reset-password"))
        .json(&json!({"password": new_password}))
        .send()
        .await;
    assert_eq!(
        status(&r),
        200,
        "reset-password of the last admin: {}",
        r.text()
    );
    assert_eq!(me(&ac).await, 401, "the sessions end");
    let c = signed_in(&w.server, &email_of("reset-admin"), new_password).await;
    assert_eq!(me(&c).await, 200, "the new password signs in");
    assert_eq!(user_status(&w, &a).await, "active");
    assert_eq!(
        membership_roles(&w.owner, &a, &org, None, None).await,
        vec!["admin"]
    );
    chain_is_intact(&w).await;
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// Case 8
// ---------------------------------------------------------------------------------------------

/// D-1 case 8: Given two admins A and B of one organization, when A and B are disabled at the same
/// time, then exactly one answers 200 and the other 409 `conflict.last_admin`, and the organization
/// has exactly one active admin (never zero), whatever the order. Three fresh worlds, four rounds
/// each (a fresh pair and organization per round).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t3b15d_two_admins_disabled_at_once_leave_exactly_one_active() {
    for world_no in 0..3 {
        let w = world().await;
        for round in 0..4 {
            let tag = format!("w{world_no}r{round}");
            let a = create_user(&w.server, &w.admin, &email_of(&format!("a-{tag}")), USER_PW).await;
            let b = create_user(&w.server, &w.admin, &email_of(&format!("b-{tag}")), USER_PW).await;
            let org = org_with(&w, &format!("race-{tag}"), &[&a, &b]).await;

            let (ra, rb) = tokio::join!(disable(&w.admin, &a), disable(&w.admin, &b));
            let (sa, sb) = (status(&ra), status(&rb));
            // The invariant first.
            assert!(
                active_admins(&w, &org).await >= 1,
                "{tag}: no active admin left (a {sa}: {} / b {sb}: {})",
                ra.text(),
                rb.text()
            );
            let mut statuses = [sa, sb];
            statuses.sort_unstable();
            assert_eq!(
                statuses,
                [200, 409],
                "{tag}: exactly one 200 and one 409 (a: {} / b: {})",
                ra.text(),
                rb.text()
            );
            for r in [&ra, &rb] {
                if status(r) == 409 {
                    assert_last_admin(&tag, r);
                }
            }
            assert_eq!(
                active_admins(&w, &org).await,
                1,
                "{tag}: exactly one active"
            );
            let mut records = 0;
            for id in [&a, &b] {
                records += disabled_records(&w, id).await;
            }
            assert_eq!(records, 1, "{tag}: one user.disabled record");
        }
        chain_is_intact(&w).await;
        w.server.finish().await;
    }
}

/// D-1 case 8, the promotion race: Given a disable that races a promotion and a leave in two
/// organizations (even rounds: O1 has admins A and B, O2 has admin C only; B is disabled while C
/// promotes B in O2 and C leaves O2; odd rounds: A is disabled while B leaves O1), then every
/// organization keeps at least one ACTIVE admin and every answer is an allowed one. In odd rounds
/// exactly one of the two requests gets 409 `conflict.last_admin`: the sorted statuses are
/// `[204, 409]` (the leave came first, the disable is refused) or `[200, 409]` (the disable came
/// first, the leave is refused). No deadlock is designed to happen, so the count of 500 answers is
/// 0 after the loop. No 403 is possible: C stays an organization admin until a leave succeeds, and a
/// leave succeeds only after B was promoted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t3b15d_a_disable_racing_a_promotion_and_a_leave_keeps_an_active_admin() {
    let w = world().await;
    let mut internal: Vec<String> = Vec::new();
    for round in 0..8 {
        let (a, _) = w.user(&format!("pa-{round}")).await;
        let (b, bc) = w.user(&format!("pb-{round}")).await;
        let (c, cc) = w.user(&format!("pc-{round}")).await;
        let o1 = org_with(&w, &format!("promo-o1-{round}"), &[&a, &b]).await;
        let o2 = org_with(&w, &format!("promo-o2-{round}"), &[&c]).await;

        let answers: Vec<(&str, &[u16], Response)> = if round % 2 == 0 {
            let (dis, promo, leave) = tokio::join!(
                disable(&w.admin, &b),
                put_member(&cc, "organizations", &o2, &b, "admin"),
                delete_member(&cc, "organizations", &o2, &c)
            );
            vec![
                ("disable of B", &[200, 409], dis),
                ("promotion of B in O2 by C", &[200, 404], promo),
                ("C leaves O2", &[204, 409], leave),
            ]
        } else {
            let (dis, leave) = tokio::join!(
                disable(&w.admin, &a),
                delete_member(&bc, "organizations", &o1, &b)
            );
            vec![
                ("disable of A", &[200, 409], dis),
                ("B leaves O1", &[204, 409], leave),
            ]
        };
        let report: Vec<(&str, u16)> = answers.iter().map(|(w, _, r)| (*w, status(r))).collect();
        for (what, allowed, r) in &answers {
            let s = status(r);
            if s == 500 {
                // Counted and asserted to be 0 after the loop, with the first body kept.
                internal.push(format!("round {round}: {what}: {}", r.text()));
                continue;
            }
            assert!(
                allowed.contains(&s),
                "round {round}: {what} answered {s}: {} ({report:?})",
                r.text()
            );
        }
        if round % 2 == 1 {
            let mut sorted: Vec<u16> = answers.iter().map(|(_, _, r)| status(r)).collect();
            sorted.sort_unstable();
            assert!(
                sorted == [204, 409] || sorted == [200, 409],
                "round {round}: exactly one of the two requests is refused with 409: {report:?}"
            );
        }
        for (what, _, r) in &answers {
            if status(r) == 409 {
                assert_last_admin(&format!("round {round}: {what}"), r);
            }
        }
        for (name, org) in [("O1", &o1), ("O2", &o2)] {
            assert!(
                active_admins(&w, org).await >= 1,
                "round {round}: {name} has no active admin ({report:?})"
            );
        }
    }
    assert!(
        internal.is_empty(),
        "no deadlock is designed, so no answer is a 500: {internal:?}"
    );
    chain_is_intact(&w).await;
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// Known limit M1
// ---------------------------------------------------------------------------------------------

/// Known limit M1 (security review, EM decision 2026-12-15: recorded, not fixed; `docs/p0/08` §16):
/// the rule counts active organization-level admins, so an organization admin can pin a user as the
/// last admin. Given an organization whose only admin M enrols an active user X as organization
/// admin and then leaves, when the installation admin disables X, then the answer is 409
/// `conflict.last_admin`, X stays active, and the installation admin cannot disable X until another
/// active admin exists. This test pins the CURRENT behaviour: if the architect or the EM later adds a
/// refusal or an override, this test changes with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b15d_known_limit_an_org_admin_can_pin_a_user_as_last_admin() {
    let w = world().await;
    let (m, mc) = w.user("pin-m").await;
    let (x, xc) = w.user("pin-x").await;
    let org = org_with(&w, "pin-org", &[&m]).await;

    let r = put_member(&mc, "organizations", &org, &x, "admin").await;
    assert_eq!(status(&r), 200, "M enrols X as admin: {}", r.text());
    let r = delete_member(&mc, "organizations", &org, &m).await;
    assert_eq!(
        status(&r),
        204,
        "M leaves, X is an active admin: {}",
        r.text()
    );
    assert_eq!(active_admins(&w, &org).await, 1, "X is the only admin");

    // known limit M1, docs 08 section 16: X is pinned as the last admin.
    let r = disable(&w.admin, &x).await;
    assert_last_admin("disable of the pinned X", &r);
    assert_eq!(user_status(&w, &x).await, "active", "X stays active");
    assert_eq!(me(&xc).await, 200, "the session of X still works");
    assert_eq!(disabled_records(&w, &x).await, 0, "no user.disabled record");
    chain_is_intact(&w).await;
    w.server.finish().await;
}
