//! The one permission check every handler with a permission label calls (docs/specs/WB-003-tasks.md
//! 2.13). It loads the scope chain from the stored rows, decides with `policy::decide`, maps `Deny`
//! to 403 and `Hidden` to 404, and records a refused state-changing call as a `denied` audit record
//! in its own transaction (the refused one rolled back, so the record must not share it).

use serde_json::json;
use wb_domain::entity::{ActorType, AuditOutcome};
use wb_store::audit::NewAudit;

use crate::api::error::ApiError;
use crate::api::routes::Permission;
use crate::api::state::{AppState, Caller, append_alone};
use crate::policy::{self, Decision, ScopeRoles};

pub enum Target {
    /// Installation-wide permission (`user.manage`, `org.create`, `audit.read`, ...): no scope.
    Installation,
    /// The scope of the object, loaded from its stored row (never from the request body).
    Scope(wb_store::projects::ScopeRef),
}

/// Labels that are not permissions: they are never routed through `check` (a handler with one of
/// them has no guard call). `NodeEnrollPersonal` is one of them, decided by the node rule.
fn is_unguarded_label(perm: Permission) -> bool {
    matches!(
        perm,
        Permission::Public
            | Permission::Authenticated
            | Permission::NodeOwner
            | Permission::MetricsBearer
            | Permission::NodeEnrollPersonal
    )
}

/// `policy::decide` plus the one rule it does not model (docs/p0/08 section 2): `policy.edit` at an
/// organization needs the installation-admin flag as well as the role. Only an `Allow` is lowered
/// to `Deny`; `Hidden` stays 404 (no role at the organization).
pub fn final_decision(
    perm: Permission,
    target: &Target,
    is_installation_admin: bool,
    roles: Option<&ScopeRoles>,
) -> Decision {
    let decision = policy::decide(perm, is_installation_admin, roles);
    let at_organization = matches!(
        target,
        Target::Scope(wb_store::projects::ScopeRef::Organization(_))
    );
    if decision == Decision::Allow
        && perm == Permission::PolicyEdit
        && at_organization
        && !is_installation_admin
    {
        Decision::Deny
    } else {
        decision
    }
}

/// `target_type` of the `denied` record for the attempted action (the table of 2.11).
fn target_type(action: &str) -> &'static str {
    match action.split('.').next() {
        Some("user") => "app_user",
        Some("organization") => "organization",
        Some("workspace") => "workspace",
        Some("project") => "project",
        Some("membership") => "membership",
        Some("audit") => "audit_record",
        Some("install") => "installation",
        _ => "unknown",
    }
}

/// Returns the chain on `Allow` for a `Target::Scope` (`None` for `Target::Installation`), so the
/// handler uses the stored organization and workspace ids and never ids from the body.
///
/// `deny_action` is the audit action the caller attempted; handlers pass it on state-changing routes
/// and `None` on reads. A failed append answers 500.
pub async fn check(
    state: &AppState,
    caller: &Caller,
    perm: Permission,
    target: Target,
    deny_action: Option<&'static str>,
) -> Result<Option<wb_store::projects::ScopeChain>, ApiError> {
    if is_unguarded_label(perm) {
        // A programming error, not a caller error: refuse (deny by default) and say so in the log.
        tracing::error!(
            kind = "guard_misuse",
            permission = perm.as_str(),
            "guard::check called with a label that is not a permission"
        );
        return Err(ApiError::internal());
    }
    let chain = match &target {
        Target::Installation => None,
        Target::Scope(scope) => {
            let conn = state.db.client().await?;
            match wb_store::projects::scope_chain(&conn, caller.user_id, *scope).await? {
                Some(chain) => Some(chain),
                None => return Err(ApiError::not_found()),
            }
        }
    };
    let roles = chain.as_ref().map(|c| ScopeRoles {
        org: c.org_role,
        workspace: c.workspace_role,
        project: c.project_role,
    });
    match final_decision(perm, &target, caller.is_installation_admin, roles.as_ref()) {
        Decision::Allow => Ok(chain),
        Decision::Hidden => Err(ApiError::not_found()),
        Decision::Deny => {
            if let Some(action) = deny_action {
                append_denied(state, caller, chain.as_ref(), action).await?;
            }
            Err(ApiError::forbidden())
        }
    }
}

/// `check` for a scoped route: the chain of the stored rows, never an `Option`. `check` returns a
/// chain for every `Target::Scope`; none is a programming error of the guard, answered 500.
pub async fn check_scope(
    state: &AppState,
    caller: &Caller,
    perm: Permission,
    deny_action: Option<&'static str>,
    scope: wb_store::projects::ScopeRef,
) -> Result<wb_store::projects::ScopeChain, ApiError> {
    check(state, caller, perm, Target::Scope(scope), deny_action)
        .await?
        .ok_or_else(|| ApiError::internal_logged("guard returned no scope chain for a scope"))
}

/// The `denied` record, appended in its own transaction. Also used by `projects` for the 403 of
/// the recheck under the organization lock (3B-05).
pub(crate) async fn append_denied(
    state: &AppState,
    caller: &Caller,
    chain: Option<&wb_store::projects::ScopeChain>,
    action: &'static str,
) -> Result<(), ApiError> {
    append_alone(
        state,
        &NewAudit {
            organization_id: chain.map(|c| c.organization_id),
            actor_type: ActorType::User,
            actor_id: Some(caller.user_id),
            action,
            target_type: target_type(action),
            target_id: None,
            outcome: AuditOutcome::Denied,
            correlation_id: caller.request_id,
            details: json!({}),
            client_ip: caller.client_ip,
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::state::testing::{error_code, state};
    use axum::response::IntoResponse;
    use uuid::Uuid;
    use wb_domain::entity::MemberRole;

    fn org() -> Target {
        Target::Scope(wb_store::projects::ScopeRef::Organization(Uuid::nil()))
    }

    fn roles(org: Option<MemberRole>) -> ScopeRoles {
        ScopeRoles {
            org,
            ..ScopeRoles::default()
        }
    }

    fn caller(admin: bool) -> Caller {
        Caller {
            user_id: Uuid::nil(),
            email: "a@example.com".into(),
            display_name: "A".into(),
            is_installation_admin: admin,
            session_id: "0".repeat(64),
            client_ip: None,
            request_id: None,
        }
    }

    #[test]
    fn policy_edit_at_an_organization_needs_the_installation_flag_as_well_as_the_role() {
        let admin_role = roles(Some(MemberRole::Admin));
        let p = Permission::PolicyEdit;
        // role admin without the flag: refused (the rule `decide` does not model)
        assert_eq!(
            final_decision(p, &org(), false, Some(&admin_role)),
            Decision::Deny
        );
        // role admin with the flag: allowed
        assert_eq!(
            final_decision(p, &org(), true, Some(&admin_role)),
            Decision::Allow
        );
        // the flag alone gives nothing at scope level: no role is still 404
        assert_eq!(
            final_decision(p, &org(), true, Some(&roles(None))),
            Decision::Hidden
        );
        assert_eq!(final_decision(p, &org(), true, None), Decision::Hidden);
        // a role that lacks the permission stays Deny with or without the flag
        let viewer = roles(Some(MemberRole::Viewer));
        assert_eq!(
            final_decision(p, &org(), true, Some(&viewer)),
            Decision::Deny
        );
    }

    #[test]
    fn policy_edit_below_the_organization_follows_the_role_table_only() {
        let admin_role = ScopeRoles {
            workspace: Some(MemberRole::Admin),
            ..ScopeRoles::default()
        };
        let ws = Target::Scope(wb_store::projects::ScopeRef::Workspace(Uuid::nil()));
        let prj = Target::Scope(wb_store::projects::ScopeRef::Project(Uuid::nil()));
        for t in [&ws, &prj] {
            assert_eq!(
                final_decision(Permission::PolicyEdit, t, false, Some(&admin_role)),
                Decision::Allow
            );
        }
    }

    #[test]
    fn the_extra_rule_touches_no_other_permission() {
        let admin_role = roles(Some(MemberRole::Admin));
        for p in [
            Permission::OrgManage,
            Permission::MemberManage,
            Permission::ScopeRead,
        ] {
            assert_eq!(
                final_decision(p, &org(), false, Some(&admin_role)),
                Decision::Allow,
                "{p:?}"
            );
        }
        assert_eq!(
            final_decision(Permission::UserManage, &Target::Installation, true, None),
            Decision::Allow
        );
        assert_eq!(
            final_decision(Permission::UserManage, &Target::Installation, false, None),
            Decision::Deny
        );
    }

    #[test]
    fn target_type_follows_the_audit_table() {
        for (action, ty) in [
            ("user.created", "app_user"),
            ("user.password_changed", "app_user"),
            ("organization.created", "organization"),
            ("workspace.created", "workspace"),
            ("project.created", "project"),
            ("membership.set", "membership"),
            ("membership.removed", "membership"),
            ("audit.read", "audit_record"),
            ("install.config_changed", "installation"),
            ("something.else", "unknown"),
        ] {
            assert_eq!(target_type(action), ty, "{action}");
        }
    }

    #[test]
    fn the_labels_that_are_not_permissions_are_the_five_of_the_contract() {
        for p in Permission::ALL {
            let expected = matches!(
                p,
                Permission::Public
                    | Permission::Authenticated
                    | Permission::NodeOwner
                    | Permission::MetricsBearer
                    | Permission::NodeEnrollPersonal
            );
            assert_eq!(is_unguarded_label(*p), expected, "{p:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_label_that_is_not_a_permission_is_refused_with_500() {
        let state = state().await;
        for p in [
            Permission::Public,
            Permission::Authenticated,
            Permission::MetricsBearer,
        ] {
            let err = check(&state, &caller(true), p, Target::Installation, None)
                .await
                .expect_err("refused");
            assert_eq!(err.status.as_u16(), 500, "{p:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn installation_permission_allows_an_admin_and_denies_others_with_403() {
        let state = state().await;
        let ok = check(
            &state,
            &caller(true),
            Permission::UserManage,
            Target::Installation,
            Some("user.created"),
        )
        .await
        .expect("allowed");
        assert!(ok.is_none());
        // Deny without an audit action: 403, no database write.
        let err = check(
            &state,
            &caller(false),
            Permission::AuditRead,
            Target::Installation,
            None,
        )
        .await
        .expect_err("denied");
        let res = err.into_response();
        assert_eq!(res.status().as_u16(), 403);
        assert_eq!(error_code(res).await, "auth.forbidden");
    }

    /// The `denied` record is appended in its own transaction; when the append fails the answer is
    /// 500, not 403 (2.11, 3B-05). The base database has no `audit_record` table, so the append fails.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_denied_append_answers_500() {
        let state = state().await;
        let err = check(
            &state,
            &caller(false),
            Permission::UserManage,
            Target::Installation,
            Some("user.created"),
        )
        .await
        .expect_err("not allowed");
        assert_eq!(err.status.as_u16(), 500);
        assert_eq!(err.code, "internal.error");
    }

    /// A store error while loading the scope is a 500, never an allow.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_store_error_while_loading_the_scope_answers_500() {
        let state = state().await;
        let err = check(
            &state,
            &caller(true),
            Permission::ScopeRead,
            Target::Scope(wb_store::projects::ScopeRef::Project(Uuid::nil())),
            None,
        )
        .await
        .expect_err("store error");
        assert_eq!(err.status.as_u16(), 500);
    }
}
