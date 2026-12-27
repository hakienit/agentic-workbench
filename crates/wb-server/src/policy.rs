//! Permission function (docs/specs/WB-003-tasks.md 2.13; role table of docs/p0/08 section 2).
//! Pure: no IO, no async. `api::guard::check` (B-08) loads the scope chain and calls `decide`.

use crate::api::routes::Permission;
use uuid::Uuid;
use wb_domain::entity::MemberRole;
use wb_domain::values::NodeKind;

// Policy freeze and projection (ADR-0035, docs/specs/WB-011-tasks.md 2.3 to 2.5). The submit step E2
// calls them through the functions that `AppState::new` gives to the workflow backend.
pub(crate) mod freeze;
pub(crate) mod layer;
pub(crate) mod projection;

/// `tools` and `permissions` of the execution input: the third function that `wb-workflow` takes
/// at construction, next to `freeze` and the event encoder.
pub(crate) fn project_for_execution(
    snapshot: &wb_domain::policy::PolicySnapshot,
) -> (
    Vec<wb_domain::adapter::ToolDefinition>,
    Vec<wb_domain::adapter::Permission>,
) {
    let p = projection::project(snapshot);
    (p.tools, p.permissions)
}

/// Role of the caller at each level of the scope chain of an object. A level is `None` when the
/// caller has no membership row there, or when the object has no such level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScopeRoles {
    pub org: Option<MemberRole>,
    pub workspace: Option<MemberRole>,
    pub project: Option<MemberRole>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// Caller is known but lacks the permission: 403.
    Deny,
    /// Caller has no role anywhere on the chain: 404, the object must not be revealed.
    Hidden,
}

/// The role table of docs/p0/08 section 2. No wildcard arm: a new `Permission` variant does not
/// compile until it is classified here. Installation permissions and the four labels that are not
/// permissions grant nothing to any role (deny by default).
pub fn role_grants(role: MemberRole, perm: Permission) -> bool {
    use MemberRole::{Admin, Maintainer, Operator, Viewer};
    use Permission as P;
    match perm {
        P::OrgManage | P::MemberManage | P::NodeRevoke => role == Admin,
        P::ProjectCreate
        | P::AgentEdit
        | P::PolicyEdit
        | P::SecretWriteProject
        | P::ApprovalDecide
        | P::TaskRetrySuspended => matches!(role, Admin | Maintainer),
        P::RunSubmit | P::RunCancel => matches!(role, Admin | Maintainer | Operator),
        P::ScopeRead | P::NodeRead | P::RunRead | P::EvidenceRead => {
            matches!(role, Admin | Maintainer | Operator | Viewer)
        }
        P::OrgCreate
        | P::UserManage
        | P::SecretWrite
        | P::AuditRead
        | P::NodeEnrollShared
        | P::NodeEnrollPersonal
        | P::Public
        | P::Authenticated
        | P::NodeOwner
        | P::MetricsBearer => false,
    }
}

/// Permissions held by the `is_installation_admin` flag alone (docs/p0/08 section 2, two levels).
pub fn is_installation_permission(perm: Permission) -> bool {
    matches!(
        perm,
        Permission::UserManage
            | Permission::OrgCreate
            | Permission::SecretWrite
            | Permission::AuditRead
            | Permission::NodeEnrollShared
    )
}

/// Installation permission: `Allow` for an installation admin, else `Deny`; `roles` is ignored.
/// Scoped permission: `Hidden` without any role on the chain, `Allow` when any role on the chain
/// grants it (roles inherit downward, so the broadest grant wins), else `Deny`.
/// `is_installation_admin` gives nothing at scope level (PM-2 (b)).
pub fn decide(
    perm: Permission,
    is_installation_admin: bool,
    roles: Option<&ScopeRoles>,
) -> Decision {
    if is_installation_permission(perm) {
        return if is_installation_admin {
            Decision::Allow
        } else {
            Decision::Deny
        };
    }
    let Some(roles) = roles else {
        return Decision::Hidden;
    };
    let chain = [roles.org, roles.workspace, roles.project];
    if chain.iter().all(Option::is_none) {
        Decision::Hidden
    } else if chain.iter().flatten().any(|r| role_grants(*r, perm)) {
        Decision::Allow
    } else {
        Decision::Deny
    }
}

/// 12B-26: whether the roles that Validating read under a lock hold `run.submit`. The one role
/// table is `decide`; the installation admin flag gives nothing, so it is `false` here (an
/// installation admin without a membership is refused). It is the fourth function that
/// `AppState::new` gives to the workflow backend.
pub(crate) fn may_submit(roles: &wb_workflow::freeze::SubmitterRoles) -> bool {
    let roles = ScopeRoles {
        org: roles.organization,
        workspace: roles.workspace,
        project: roles.project,
    };
    decide(Permission::RunSubmit, false, Some(&roles)) == Decision::Allow
}

/// Who may create an enrollment token, and who may still use one (WB-008 2.8, 8A-32): the one rule
/// of `POST /node-enrollments` and of the recheck inside `Enroll`.
///
/// `scope.read` on the scope of the token comes first (`Hidden`, 404), also for an installation
/// admin, who has no implicit role; then the kind (`Deny`, 403). `reenroll` is the stored node of a
/// re-enrollment token, and `kind` the kind of the token.
pub fn decide_enrollment(
    actor: Uuid,
    is_installation_admin: bool,
    roles: &ScopeRoles,
    kind: NodeKind,
    reenroll: Option<&wb_store::nodes::ReenrollNode>,
) -> Decision {
    if decide(Permission::ScopeRead, is_installation_admin, Some(roles)) != Decision::Allow {
        return Decision::Hidden;
    }
    match (kind, reenroll) {
        // Every user holds `node.enroll_personal`.
        (NodeKind::Personal, None) => Decision::Allow,
        // Only the owner of a personal node re-enrolls it (ADR-0017 point 1).
        (NodeKind::Personal, Some(node))
            if node.kind == kind && node.owner_user_id == Some(actor) =>
        {
            Decision::Allow
        }
        (NodeKind::Shared, node) if node.is_none_or(|n| n.kind == kind) => {
            decide(Permission::NodeEnrollShared, is_installation_admin, None)
        }
        _ => Decision::Deny,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use MemberRole::{Admin, Maintainer, Operator, Viewer};
    use Permission as P;

    // Transcribed from docs/p0/08 section 2, one row per table row; not derived from `role_grants`.
    const TABLE: &[(&[Permission], &[MemberRole])] = &[
        (&[P::OrgManage, P::MemberManage, P::NodeRevoke], &[Admin]),
        (&[P::ProjectCreate], &[Admin, Maintainer]),
        (
            &[P::AgentEdit, P::PolicyEdit, P::SecretWriteProject],
            &[Admin, Maintainer],
        ),
        (
            &[P::ApprovalDecide, P::TaskRetrySuspended],
            &[Admin, Maintainer],
        ),
        (
            &[P::RunSubmit, P::RunCancel],
            &[Admin, Maintainer, Operator],
        ),
        (
            &[P::ScopeRead, P::NodeRead, P::RunRead, P::EvidenceRead],
            &[Admin, Maintainer, Operator, Viewer],
        ),
    ];
    const INSTALLATION: &[Permission] = &[
        P::UserManage,
        P::OrgCreate,
        P::SecretWrite,
        P::AuditRead,
        P::NodeEnrollShared,
    ];
    // Labels that no role grants: rules of the route table that are not role permissions.
    const NO_ROLE: &[Permission] = &[
        P::NodeEnrollPersonal,
        P::Public,
        P::Authenticated,
        P::NodeOwner,
        P::MetricsBearer,
    ];

    fn table_grants(role: MemberRole, perm: Permission) -> bool {
        TABLE
            .iter()
            .any(|(perms, roles)| perms.contains(&perm) && roles.contains(&role))
    }

    fn only(org: Option<MemberRole>, ws: Option<MemberRole>, pr: Option<MemberRole>) -> ScopeRoles {
        ScopeRoles {
            org,
            workspace: ws,
            project: pr,
        }
    }

    #[test]
    fn role_grants_matches_table_for_every_pair() {
        for &role in MemberRole::ALL {
            for &perm in Permission::ALL {
                assert_eq!(
                    role_grants(role, perm),
                    table_grants(role, perm),
                    "{role} / {perm:?}"
                );
            }
        }
    }

    #[test]
    fn every_permission_is_classified_exactly_once() {
        for &perm in Permission::ALL {
            let n = usize::from(TABLE.iter().any(|(p, _)| p.contains(&perm)))
                + usize::from(INSTALLATION.contains(&perm))
                + usize::from(NO_ROLE.contains(&perm));
            assert_eq!(n, 1, "{perm:?}");
        }
    }

    #[test]
    fn installation_permissions_are_exactly_the_five() {
        for &perm in Permission::ALL {
            assert_eq!(
                is_installation_permission(perm),
                INSTALLATION.contains(&perm),
                "{perm:?}"
            );
            if INSTALLATION.contains(&perm) {
                for &role in MemberRole::ALL {
                    assert!(!role_grants(role, perm), "{role} / {perm:?}");
                }
            }
        }
    }

    #[test]
    fn installation_permission_allow_only_for_installation_admin() {
        let admin_everywhere = only(Some(Admin), Some(Admin), Some(Admin));
        for &perm in INSTALLATION {
            assert_eq!(decide(perm, true, None), Decision::Allow);
            assert_eq!(
                decide(perm, true, Some(&ScopeRoles::default())),
                Decision::Allow
            );
            assert_eq!(decide(perm, false, None), Decision::Deny);
            // A scope role never substitutes for the flag, and the answer is never Hidden.
            assert_eq!(decide(perm, false, Some(&admin_everywhere)), Decision::Deny);
        }
    }

    #[test]
    fn installation_admin_gives_nothing_at_scope_level() {
        // PM-2 (b): no membership means 404, even for the installation admin.
        for &perm in Permission::ALL {
            if is_installation_permission(perm) {
                continue;
            }
            assert_eq!(decide(perm, true, None), Decision::Hidden, "{perm:?}");
            assert_eq!(
                decide(perm, true, Some(&ScopeRoles::default())),
                Decision::Hidden,
                "{perm:?}"
            );
        }
        // And it adds nothing to a role that lacks the permission.
        let viewer = only(None, None, Some(Viewer));
        assert_eq!(decide(P::RunSubmit, true, Some(&viewer)), Decision::Deny);
    }

    #[test]
    fn scoped_permission_without_role_is_hidden() {
        for &perm in Permission::ALL {
            if is_installation_permission(perm) {
                continue;
            }
            assert_eq!(decide(perm, false, None), Decision::Hidden, "{perm:?}");
            assert_eq!(
                decide(perm, false, Some(&ScopeRoles::default())),
                Decision::Hidden,
                "{perm:?}"
            );
        }
    }

    #[test]
    fn member_lacking_permission_is_denied_not_hidden() {
        // Every role holds scope.read, so a member who lacks a permission sees 403 (3B-16, 3B-17).
        let viewer = only(None, None, Some(Viewer));
        assert_eq!(decide(P::ScopeRead, false, Some(&viewer)), Decision::Allow);
        assert_eq!(decide(P::RunSubmit, false, Some(&viewer)), Decision::Deny);
        let operator = only(None, Some(Operator), None);
        assert_eq!(
            decide(P::RunSubmit, false, Some(&operator)),
            Decision::Allow
        );
        assert_eq!(decide(P::AgentEdit, false, Some(&operator)), Decision::Deny);
        let maintainer = only(None, None, Some(Maintainer));
        assert_eq!(
            decide(P::AgentEdit, false, Some(&maintainer)),
            Decision::Allow
        );
        assert_eq!(
            decide(P::MemberManage, false, Some(&maintainer)),
            Decision::Deny
        );
    }

    #[test]
    fn roles_inherit_downward_from_org_and_workspace() {
        // The chain given for a project carries the org and workspace roles of the caller.
        let org_admin = only(Some(Admin), None, None);
        assert_eq!(
            decide(P::MemberManage, false, Some(&org_admin)),
            Decision::Allow
        );
        let ws_maintainer = only(None, Some(Maintainer), None);
        assert_eq!(
            decide(P::ProjectCreate, false, Some(&ws_maintainer)),
            Decision::Allow
        );
        assert_eq!(
            decide(P::MemberManage, false, Some(&ws_maintainer)),
            Decision::Deny
        );
        // A narrower, weaker role does not cancel a broader grant.
        let org_admin_project_viewer = only(Some(Admin), None, Some(Viewer));
        assert_eq!(
            decide(P::MemberManage, false, Some(&org_admin_project_viewer)),
            Decision::Allow
        );
        // A narrower, stronger role grants at its own scope.
        let org_viewer_project_admin = only(Some(Viewer), None, Some(Admin));
        assert_eq!(
            decide(P::MemberManage, false, Some(&org_viewer_project_admin)),
            Decision::Allow
        );
    }

    #[test]
    fn scope_roles_default_has_no_role() {
        assert_eq!(ScopeRoles::default(), only(None, None, None));
    }

    #[test]
    fn labels_that_are_not_role_permissions_never_allow_by_role() {
        let admin_everywhere = only(Some(Admin), Some(Admin), Some(Admin));
        for &perm in NO_ROLE {
            assert_eq!(
                decide(perm, true, Some(&admin_everywhere)),
                Decision::Deny,
                "{perm:?}"
            );
        }
    }

    /// The order is `scope.read` (404), then the kind (403). `decide(NodeEnrollShared)` alone
    /// allows an installation admin who cannot see the scope.
    #[test]
    fn enrollment_needs_scope_read_first_then_the_kind() {
        use Decision::{Allow, Deny, Hidden};
        use NodeKind::{Personal, Shared};
        let (me, other) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let none = ScopeRoles::default();
        let viewer = only(Some(Viewer), None, None);
        let ws_viewer = only(None, Some(Viewer), None);
        let mine = wb_store::nodes::ReenrollNode {
            kind: Personal,
            owner_user_id: Some(me),
        };
        let theirs = wb_store::nodes::ReenrollNode {
            kind: Personal,
            owner_user_id: Some(other),
        };
        let shared = wb_store::nodes::ReenrollNode {
            kind: Shared,
            owner_user_id: None,
        };
        for kind in [Personal, Shared] {
            for admin in [false, true] {
                assert_eq!(decide_enrollment(me, admin, &none, kind, None), Hidden);
            }
        }
        assert_eq!(
            decide_enrollment(me, true, &none, Personal, Some(&mine)),
            Hidden
        );
        assert_eq!(decide_enrollment(me, false, &viewer, Personal, None), Allow);
        assert_eq!(
            decide_enrollment(me, false, &ws_viewer, Personal, None),
            Allow
        );
        assert_eq!(decide_enrollment(me, false, &viewer, Shared, None), Deny);
        assert_eq!(decide_enrollment(me, true, &viewer, Shared, None), Allow);
        assert_eq!(
            decide_enrollment(me, false, &viewer, Personal, Some(&mine)),
            Allow
        );
        // Neither an organization admin nor the installation admin re-enrolls another's machine.
        let org_admin = only(Some(Admin), None, None);
        assert_eq!(
            decide_enrollment(me, true, &org_admin, Personal, Some(&theirs)),
            Deny
        );
        assert_eq!(
            decide_enrollment(me, false, &org_admin, Shared, Some(&shared)),
            Deny
        );
        assert_eq!(
            decide_enrollment(me, true, &viewer, Shared, Some(&shared)),
            Allow
        );
        // A token whose kind is not the kind of the node it names.
        assert_eq!(
            decide_enrollment(me, true, &viewer, Shared, Some(&mine)),
            Deny
        );
        assert_eq!(
            decide_enrollment(me, false, &viewer, Personal, Some(&shared)),
            Deny
        );
    }

    /// 12B-26: `may_submit` is `decide(RunSubmit)` over the roles of the chain, with no second role
    /// table: a role on any one level that grants it is enough (a union), and a missing chain
    /// refuses (the installation flag never reaches it).
    #[test]
    fn t12b26u_may_submit_follows_run_submit_over_the_union_of_the_chain() {
        use wb_workflow::freeze::SubmitterRoles as R;
        let at = |organization, workspace, project| R {
            organization,
            workspace,
            project,
        };
        assert!(!may_submit(&R::default()), "no membership");
        for &role in MemberRole::ALL {
            let expect = role_grants(role, P::RunSubmit);
            assert_eq!(may_submit(&at(Some(role), None, None)), expect, "{role:?}");
            assert_eq!(may_submit(&at(None, Some(role), None)), expect, "{role:?}");
            assert_eq!(may_submit(&at(None, None, Some(role))), expect, "{role:?}");
        }
        assert!(!may_submit(&at(Some(Viewer), Some(Viewer), Some(Viewer))));
        // A lower role on the project takes nothing away from a higher one above it.
        assert!(may_submit(&at(Some(Admin), None, Some(Viewer))));
        assert!(may_submit(&at(None, Some(Operator), Some(Viewer))));
    }
}
