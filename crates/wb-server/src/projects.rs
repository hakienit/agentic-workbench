//! Tenancy writes (docs/specs/WB-003-tasks.md B-11): one function per write route. The handlers of
//! `api::tenancy` and `api::members` call `guard::check` first and pass the `ScopeChain` it returns,
//! so every organization, workspace and project id here comes from a stored row, never from a body.
//!
//! Each function validates its input before it takes a connection (no query, no lock, no hashing in
//! a transaction), opens one transaction, writes, appends the audit record as the last statement
//! (2.11) and commits. Locks are taken in one order: the `organization` rows (T-16, id ascending)
//! first, then the `app_user` row (D-1), the audit lock last. This is the only module of `wb-server` that names a writer of `wb_store::projects`
//! (CI-03, always by full path).

use serde_json::json;
use uuid::Uuid;
use wb_domain::entity::{ActorType, AuditOutcome, MemberRole};
use wb_store::StoreError;
use wb_store::audit::NewAudit;

use crate::api::dto::{
    CreateOrganizationRequest, CreateProjectRequest, CreateWorkspaceRequest, PutMemberRequest,
};
use crate::api::error::ApiError;
use crate::api::guard;
use crate::api::state::{AppState, Caller};
use crate::api::validate;

/// Named by full path, never through a `use` of `wb_store::projects` (CI-03).
type ScopeChain = wb_store::projects::ScopeChain;

/// The constraint of `membership.user_id`: a `PUT` for a user that does not exist (3B-11).
const MEMBERSHIP_USER_FK: &str = "membership_user_id_fkey";

/// The level at which a membership is set: the deepest id of the scope chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Organization,
    Workspace,
    Project,
}

impl Level {
    fn of(chain: &ScopeChain) -> Level {
        if chain.project_id.is_some() {
            Level::Project
        } else if chain.workspace_id.is_some() {
            Level::Workspace
        } else {
            Level::Organization
        }
    }

    /// The `scope` value of the audit details (2.11).
    fn as_str(self) -> &'static str {
        match self {
            Level::Organization => "organization",
            Level::Workspace => "workspace",
            Level::Project => "project",
        }
    }
}

/// A success record of the caller. `target_type` and `target_id` name the object; the organization
/// is the stored one (`None` is never used here: every tenancy action belongs to an organization).
fn audit<'a>(
    caller: &Caller,
    organization_id: Uuid,
    action: &'a str,
    target_type: &'a str,
    target_id: Uuid,
    details: serde_json::Value,
) -> NewAudit<'a> {
    NewAudit {
        organization_id: Some(organization_id),
        actor_type: ActorType::User,
        actor_id: Some(caller.user_id),
        action,
        target_type,
        target_id: Some(target_id.to_string()),
        outcome: AuditOutcome::Success,
        correlation_id: caller.request_id,
        details,
        client_ip: caller.client_ip,
    }
}

/// `slug` and the trimmed `name`, the two fields of the organization and workspace create bodies.
fn slug_and_name(slug: &str, name: &str) -> Result<String, ApiError> {
    validate::slug("slug", slug)?;
    validate::name("name", name)
}

/// The T-16 test, pure: does this change take the `admin` role away from an organization-level
/// row? `new` is the role after the change, `None` for a removal.
fn demotes_admin(current: Option<MemberRole>, new: Option<MemberRole>) -> bool {
    current == Some(MemberRole::Admin) && new != Some(MemberRole::Admin)
}

/// The caller's authorization, checked again under the organization lock: the guard read the
/// caller's role before the lock, and a concurrent change may have taken `admin` away since.
fn is_org_admin(role: Option<MemberRole>) -> bool {
    role == Some(MemberRole::Admin)
}

/// For an organization-level change, under the organization row lock:
/// - the caller must still hold the organization `admin` role and still be active, else 403 (same
///   body as the guard's deny). The guard allowed this request, so it wrote no `denied` record: the
///   caller of this function appends it with `audit_refused_recheck` after the transaction is
///   dropped. Lock order: organization row, then the caller's user row (`FOR KEY SHARE`, which waits
///   for a disable of the caller in flight and reads the committed status);
/// - T-16: a change that takes `admin` away from the only admin answers 409.
///
/// A no-op for the other levels and for changes that keep or give the role. Returns `404` when
/// the organization is gone (archived since the guard ran). `tx` must have run nothing else yet:
/// the lock is the first statement.
async fn guard_org_change(
    tx: &wb_store::db::Tx<'_>,
    chain: &ScopeChain,
    caller: Uuid,
    user: Uuid,
    new: Option<MemberRole>,
) -> Result<(), ApiError> {
    if Level::of(chain) != Level::Organization {
        return Ok(());
    }
    if !wb_store::projects::lock_organization(tx, chain.organization_id).await? {
        return Err(ApiError::not_found());
    }
    let org = chain.organization_id;
    let caller_role = wb_store::projects::get_membership(tx, caller, org, None, None)
        .await?
        .map(|m| m.role);
    if !is_org_admin(caller_role) {
        return Err(ApiError::forbidden());
    }
    if wb_store::projects::lock_user_key_share(tx, caller).await? != Some(true) {
        return Err(ApiError::forbidden());
    }
    let current = wb_store::projects::get_membership(tx, user, org, None, None).await?;
    // D-1: only an active admin counts, so the change is refused when no other active admin stays.
    if demotes_admin(current.map(|m| m.role), new)
        && wb_store::projects::count_other_active_org_admins(tx, org, user).await? == 0
    {
        return Err(ApiError::last_admin());
    }
    Ok(())
}

/// D-1: an organization-level `admin` row is only for an active user. A disabled one answers like an
/// unknown user.
fn needs_active_target(level: Level, role: MemberRole) -> bool {
    level == Level::Organization && role == MemberRole::Admin
}

/// The disable attempts of `check_user_disable` that lose a race before the answer is 409
/// `conflict.concurrent_change`.
pub const DISABLE_ATTEMPTS: usize = 3;

/// The answer of `check_user_disable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisableCheck {
    /// The user is not the only active admin of any live organization: go on with the update.
    Clear,
    /// An organization appeared in the set after the locks were taken: drop the transaction, start again.
    Retry,
}

/// Pure: an organization of the second read that was not locked from the first.
fn needs_retry(locked: &[Uuid], reread: &[Uuid]) -> bool {
    reread.iter().any(|o| !locked.contains(o))
}

/// Pure: whether the user is the only active admin of any organization, from `(organization, active
/// admins)` pairs. The user is one of the counted admins, so a count of 1 or less blocks.
fn blocks_disable(counts: &[(Uuid, i64)]) -> bool {
    counts.iter().any(|(_, active_admins)| *active_admins <= 1)
}

/// D-1, for `POST /users/{userId}/disable`, in the open transaction `tx` (it must have run nothing
/// else), before the user update. Lock order: organization rows in id order, then the user row.
/// The organizations are read first without a lock, locked, then the user row is locked and the set
/// is read again: a promotion that committed in between shows as a new organization (`Retry`, the
/// caller drops `tx` and calls again, at most `DISABLE_ATTEMPTS` times). 409 `conflict.last_admin`
/// when the user is the only active organization admin of any of them; nothing is written here.
/// An unknown user is not an error here: the update answers 404.
pub async fn check_user_disable(
    tx: &wb_store::db::Tx<'_>,
    user: Uuid,
) -> Result<DisableCheck, ApiError> {
    let mut first = wb_store::projects::list_admin_org_ids(tx, user).await?;
    first.sort();
    first.dedup();
    let mut locked = Vec::with_capacity(first.len());
    for org in first {
        // `false`: archived since the read, no longer live.
        if wb_store::projects::lock_organization(tx, org).await? {
            locked.push(org);
        }
    }
    wb_store::projects::lock_user_for_update(tx, user).await?;
    let again = wb_store::projects::list_admin_org_ids(tx, user).await?;
    if needs_retry(&locked, &again) {
        return Ok(DisableCheck::Retry);
    }
    let mut counts = Vec::with_capacity(again.len());
    for org in again {
        counts.push((org, wb_store::projects::count_org_admins(tx, org).await?));
    }
    if blocks_disable(&counts) {
        Err(ApiError::last_admin())
    } else {
        Ok(DisableCheck::Clear)
    }
}

/// `POST /organizations` (`org.create`). The creator gets an explicit `admin` membership in the
/// same transaction (PM-2 (b)); the installation admin has no other access.
pub async fn create_organization(
    state: &AppState,
    caller: &Caller,
    req: &CreateOrganizationRequest,
) -> Result<wb_store::projects::OrgRow, ApiError> {
    let name = slug_and_name(&req.slug, &req.name)?;
    let mut conn = state.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    // D-1: the creator becomes an organization admin, so it must still be active. The share lock waits
    // for a disable of the caller that is in flight. The new organization row is not visible to any
    // other transaction, so no organization lock precedes this user lock.
    if wb_store::projects::lock_user_key_share(&tx, caller.user_id).await? != Some(true) {
        return Err(ApiError::unauthenticated());
    }
    // A duplicate slug (unique across the installation) is a 409 `conflict.duplicate` through `From<StoreError>`.
    let org = wb_store::projects::insert_organization(&tx, &req.slug, &name).await?;
    wb_store::projects::upsert_membership(
        &tx,
        caller.user_id,
        org.id,
        None,
        None,
        MemberRole::Admin,
        caller.user_id,
    )
    .await?;
    wb_store::audit::append(
        &tx,
        &audit(
            caller,
            org.id,
            "organization.created",
            "organization",
            org.id,
            json!({ "slug": org.slug }),
        ),
    )
    .await?;
    wb_store::db::commit(tx).await?;
    Ok(org)
}

/// `POST /organizations/{orgId}/workspaces` (`org.manage`). `chain` is the organization's, from the guard.
pub async fn create_workspace(
    state: &AppState,
    caller: &Caller,
    chain: &ScopeChain,
    req: &CreateWorkspaceRequest,
) -> Result<wb_store::projects::WorkspaceRow, ApiError> {
    let name = slug_and_name(&req.slug, &req.name)?;
    let mut conn = state.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    let ws =
        wb_store::projects::insert_workspace(&tx, chain.organization_id, &req.slug, &name).await?;
    wb_store::audit::append(
        &tx,
        &audit(
            caller,
            ws.organization_id,
            "workspace.created",
            "workspace",
            ws.id,
            json!({ "slug": ws.slug }),
        ),
    )
    .await?;
    wb_store::db::commit(tx).await?;
    Ok(ws)
}

/// The fields of the project create body after validation.
#[derive(Debug, PartialEq, Eq)]
struct ProjectInput {
    name: String,
    description: Option<String>,
}

fn project_input(req: &CreateProjectRequest) -> Result<ProjectInput, ApiError> {
    let name = slug_and_name(&req.slug, &req.name)?;
    let description = match req.description.as_deref() {
        Some(d) => validate::description("description", d)?,
        None => None,
    };
    if let Some(url) = req.repo_url.as_deref() {
        validate::repo_url("repoUrl", url)?;
    }
    Ok(ProjectInput { name, description })
}

/// `POST /workspaces/{wsId}/projects` (`project.create`). `chain` is the workspace's, from the
/// guard: the organization and workspace ids come from it, never from the body.
pub async fn create_project(
    state: &AppState,
    caller: &Caller,
    chain: &ScopeChain,
    req: &CreateProjectRequest,
) -> Result<wb_store::projects::ProjectRow, ApiError> {
    let input = project_input(req)?;
    let ws = chain
        .workspace_id
        .ok_or_else(|| ApiError::internal_logged("project create without a workspace scope"))?;
    let mut conn = state.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    let project = wb_store::projects::insert_project(
        &tx,
        chain.organization_id,
        ws,
        &req.slug,
        &input.name,
        input.description.as_deref(),
        req.repo_url.as_deref(),
        caller.user_id,
    )
    .await?;
    wb_store::audit::append(
        &tx,
        &audit(
            caller,
            project.organization_id,
            "project.created",
            "project",
            project.id,
            json!({ "slug": project.slug, "workspaceId": project.workspace_id.to_string() }),
        ),
    )
    .await?;
    wb_store::db::commit(tx).await?;
    Ok(project)
}

/// The audit action of a refused `set_membership`, the same one the guard writes for that route.
const SET_DENY_ACTION: &str = "membership.set";
/// The audit action of a refused `remove_membership`.
const REMOVE_DENY_ACTION: &str = "membership.removed";

/// 3B-05, D-2: a 403 on a write route is counted, and the first one per (actor, action) and 60-second
/// window gets a `denied` record. A 403 from the recheck of `guard_org_change` is handled here exactly
/// like the guard's: `guard::append_denied` (window rule, its own transaction). Call it
/// only after the write transaction was dropped (rolled back), so the record never shares the
/// aborted transaction and the organization lock is no longer held. A failed append answers 500,
/// as in the guard. Any other result passes through untouched.
async fn audit_refused_recheck<T>(
    state: &AppState,
    caller: &Caller,
    chain: &ScopeChain,
    action: &'static str,
    result: Result<T, ApiError>,
) -> Result<T, ApiError> {
    match result {
        Err(e) if e == ApiError::forbidden() => {
            guard::append_denied(state, caller, Some(chain), action).await?;
            Err(e)
        }
        other => other,
    }
}

/// `PUT /{scope}/{id}/members/{userId}` (`member.manage`). `chain` is the scope's, from the guard.
/// 400 `role`, 403 (organization level: the caller lost `admin` since the guard), 404 `userId` (no such user), 409 `conflict.last_admin` (T-16).
pub async fn set_membership(
    state: &AppState,
    caller: &Caller,
    chain: &ScopeChain,
    user: Uuid,
    req: &PutMemberRequest,
) -> Result<wb_store::projects::MembershipRow, ApiError> {
    let role = validate::role(&req.role)?;
    // The transaction lives inside `set_membership_tx`: it is gone when the refusal is audited.
    let result = set_membership_tx(state, caller, chain, user, role).await;
    audit_refused_recheck(state, caller, chain, SET_DENY_ACTION, result).await
}

async fn set_membership_tx(
    state: &AppState,
    caller: &Caller,
    chain: &ScopeChain,
    user: Uuid,
    role: MemberRole,
) -> Result<wb_store::projects::MembershipRow, ApiError> {
    let mut conn = state.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    guard_org_change(&tx, chain, caller.user_id, user, Some(role)).await?;
    // D-1, after the organization lock: the share lock waits for a disable of `user` in flight and
    // reads the committed status, so a disabled user never gets an organization admin row.
    if needs_active_target(Level::of(chain), role)
        && wb_store::projects::lock_user_key_share(&tx, user).await? != Some(true)
    {
        return Err(ApiError::not_found_field("userId"));
    }
    let member = wb_store::projects::upsert_membership(
        &tx,
        user,
        chain.organization_id,
        chain.workspace_id,
        chain.project_id,
        role,
        caller.user_id,
    )
    .await
    .map_err(|e| match e {
        StoreError::ForeignKey { constraint } if constraint == MEMBERSHIP_USER_FK => {
            ApiError::not_found_field("userId")
        }
        other => other.into(),
    })?;
    wb_store::audit::append(
        &tx,
        &audit(
            caller,
            member.organization_id,
            "membership.set",
            "membership",
            member.id,
            json!({
                "userId": user.to_string(),
                "role": member.role.as_str(),
                "scope": Level::of(chain).as_str(),
            }),
        ),
    )
    .await?;
    wb_store::db::commit(tx).await?;
    Ok(member)
}

/// `DELETE /{scope}/{id}/members/{userId}` (`member.manage`). 404 when the user has no membership
/// at exactly that scope (unknown user included), 409 `conflict.last_admin` (T-16).
pub async fn remove_membership(
    state: &AppState,
    caller: &Caller,
    chain: &ScopeChain,
    user: Uuid,
) -> Result<(), ApiError> {
    let result = remove_membership_tx(state, caller, chain, user).await;
    audit_refused_recheck(state, caller, chain, REMOVE_DENY_ACTION, result).await
}

async fn remove_membership_tx(
    state: &AppState,
    caller: &Caller,
    chain: &ScopeChain,
    user: Uuid,
) -> Result<(), ApiError> {
    let mut conn = state.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    guard_org_change(&tx, chain, caller.user_id, user, None).await?;
    let member = wb_store::projects::delete_membership(
        &tx,
        user,
        chain.organization_id,
        chain.workspace_id,
        chain.project_id,
    )
    .await?
    .ok_or_else(ApiError::not_found)?;
    wb_store::audit::append(
        &tx,
        &audit(
            caller,
            member.organization_id,
            "membership.removed",
            "membership",
            member.id,
            json!({ "userId": user.to_string(), "scope": Level::of(chain).as_str() }),
        ),
    )
    .await?;
    wb_store::db::commit(tx).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::state::testing::state;

    fn caller() -> Caller {
        Caller {
            user_id: Uuid::from_u128(1),
            email: "a@example.com".into(),
            display_name: "A".into(),
            is_installation_admin: true,
            session_id: "0".repeat(64),
            client_ip: Some("192.0.2.7".parse().unwrap()),
            request_id: Some(Uuid::from_u128(9)),
        }
    }

    fn chain(ws: Option<u128>, project: Option<u128>) -> ScopeChain {
        ScopeChain::for_test(
            Uuid::from_u128(100),
            ws.map(Uuid::from_u128),
            project.map(Uuid::from_u128),
            [Some(MemberRole::Admin), None, None],
        )
    }

    fn invalid_field(e: ApiError) -> Option<String> {
        assert_eq!((e.status.as_u16(), e.code), (400, "input.invalid"));
        e.field
    }

    #[test]
    fn level_is_the_deepest_id_of_the_chain() {
        assert_eq!(Level::of(&chain(None, None)), Level::Organization);
        assert_eq!(Level::of(&chain(Some(1), None)), Level::Workspace);
        assert_eq!(Level::of(&chain(Some(1), Some(2))), Level::Project);
        assert_eq!(
            [Level::Organization, Level::Workspace, Level::Project].map(Level::as_str),
            ["organization", "workspace", "project"]
        );
    }

    #[test]
    fn only_taking_admin_away_demotes_an_admin() {
        use MemberRole::*;
        // Removal, or any other role: the admin role is taken away.
        assert!(demotes_admin(Some(Admin), None));
        for to in [Maintainer, Operator, Viewer] {
            assert!(demotes_admin(Some(Admin), Some(to)), "{to:?}");
        }
        // Keeping the role, or a row that is not an admin: not the rule's business.
        assert!(!demotes_admin(Some(Admin), Some(Admin)));
        assert!(!demotes_admin(None, Some(Admin)));
        assert!(!demotes_admin(None, None));
        for from in [Maintainer, Operator, Viewer] {
            assert!(!demotes_admin(Some(from), None), "{from:?}");
            assert!(!demotes_admin(Some(from), Some(Viewer)), "{from:?}");
        }
    }

    #[test]
    fn only_the_admin_role_still_authorizes_an_organization_member_change() {
        use MemberRole::*;
        assert!(is_org_admin(Some(Admin)));
        assert!(!is_org_admin(None));
        for role in [Maintainer, Operator, Viewer] {
            assert!(!is_org_admin(Some(role)), "{role:?}");
        }
    }

    #[test]
    fn only_an_organization_level_admin_row_needs_an_active_target() {
        use MemberRole::*;
        assert!(needs_active_target(Level::Organization, Admin));
        for role in [Maintainer, Operator, Viewer] {
            assert!(!needs_active_target(Level::Organization, role), "{role:?}");
        }
        for level in [Level::Workspace, Level::Project] {
            assert!(!needs_active_target(level, Admin), "{level:?}");
        }
    }

    #[test]
    fn disable_retries_only_for_an_organization_that_was_not_locked() {
        let (a, b, c) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        assert!(!needs_retry(&[], &[]));
        assert!(!needs_retry(&[a, b], &[a, b]));
        // An organization that left the set (role removed, archived) is not a reason to retry.
        assert!(!needs_retry(&[a, b], &[b]));
        assert!(!needs_retry(&[a], &[]));
        // One that joined is, whatever the other rows are.
        assert!(needs_retry(&[], &[a]));
        assert!(needs_retry(&[a, b], &[a, b, c]));
        assert!(needs_retry(&[a, c], &[b]));
    }

    #[test]
    fn disable_is_blocked_by_the_organizations_where_the_user_is_the_only_active_admin() {
        let (a, b, c) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        assert!(!blocks_disable(&[]));
        assert!(!blocks_disable(&[(a, 2), (b, 5)]));
        assert!(blocks_disable(&[(a, 2), (b, 1), (c, 1)]));
        // Never seen when the user is counted, but a count of 0 must not pass as "has an admin".
        assert!(blocks_disable(&[(a, 0)]));
    }

    #[test]
    fn audit_record_names_the_caller_the_stored_organization_and_the_target() {
        let target = Uuid::from_u128(5);
        let rec = audit(
            &caller(),
            Uuid::from_u128(100),
            "project.created",
            "project",
            target,
            json!({ "slug": "p" }),
        );
        assert_eq!(rec.organization_id, Some(Uuid::from_u128(100)));
        assert_eq!(rec.actor_type, ActorType::User);
        assert_eq!(rec.actor_id, Some(Uuid::from_u128(1)));
        assert_eq!(rec.target_id, Some(target.to_string()));
        assert_eq!(rec.outcome, AuditOutcome::Success);
        assert_eq!(rec.correlation_id, Some(Uuid::from_u128(9)));
        assert_eq!(rec.client_ip, Some("192.0.2.7".parse().unwrap()));
        assert_eq!(
            (rec.action, rec.target_type),
            ("project.created", "project")
        );
    }

    #[test]
    fn slug_and_name_name_the_field_and_trim_the_name() {
        assert_eq!(slug_and_name("acme", "  Acme  ").unwrap(), "Acme");
        for slug in ["", "Acme", "1acme", "a_b", &"a".repeat(64)] {
            let field = invalid_field(slug_and_name(slug, "Acme").unwrap_err());
            assert_eq!(field.as_deref(), Some("slug"), "{slug:?}");
        }
        for name in ["", "   ", "a\u{0}b", "a\u{202E}b", &"n".repeat(201)] {
            let field = invalid_field(slug_and_name("acme", name).unwrap_err());
            assert_eq!(field.as_deref(), Some("name"), "{name:?}");
        }
    }

    #[test]
    fn project_input_checks_description_and_repo_url_and_keeps_none() {
        let req = |description: Option<&str>, repo_url: Option<&str>| CreateProjectRequest {
            slug: "p1".into(),
            name: " P ".into(),
            description: description.map(str::to_owned),
            repo_url: repo_url.map(str::to_owned),
        };
        assert_eq!(
            project_input(&req(None, None)).unwrap(),
            ProjectInput {
                name: "P".into(),
                description: None
            }
        );
        // An empty description means none; a repo URL is stored as given.
        assert_eq!(
            project_input(&req(Some("  "), Some("https://git.example/x.git")))
                .unwrap()
                .description,
            None
        );
        assert_eq!(
            project_input(&req(Some(" d "), None)).unwrap().description,
            Some("d".into())
        );
        for url in [
            "http://git.example/x",
            "https://u:p@git.example/x",
            "https://git.example/x#f",
            "https://git.example/x?token=t",
            "",
        ] {
            let field = invalid_field(project_input(&req(None, Some(url))).unwrap_err());
            assert_eq!(field.as_deref(), Some("repoUrl"), "{url:?}");
        }
        let field = invalid_field(project_input(&req(Some("a\u{7}b"), None)).unwrap_err());
        assert_eq!(field.as_deref(), Some("description"));
    }

    // The recheck refusal is audited through `guard::append_denied`. The database behind `state()`
    // has no tables, so the append fails: a 500 proves the append ran, as in the guard's own test.
    // No migrated database is available to wb-server unit tests, so the one-record and
    // no-membership-change proof against real tables is not made here.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refused_recheck_is_audited_and_a_failed_append_answers_500() {
        let state = state().await;
        for action in [SET_DENY_ACTION, REMOVE_DENY_ACTION] {
            let e = audit_refused_recheck::<()>(
                &state,
                &caller(),
                &chain(None, None),
                action,
                Err(ApiError::forbidden()),
            )
            .await
            .unwrap_err();
            assert_eq!(e, ApiError::internal(), "{action}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn other_results_pass_the_recheck_audit_untouched_and_write_nothing() {
        // A success, a 409 or a 404 appends no record: no database use, so no 500.
        let state = state().await;
        let c = chain(None, None);
        assert_eq!(
            audit_refused_recheck(&state, &caller(), &c, SET_DENY_ACTION, Ok(7)).await,
            Ok(7)
        );
        for e in [ApiError::last_admin(), ApiError::not_found()] {
            let got = audit_refused_recheck::<()>(
                &state,
                &caller(),
                &c,
                REMOVE_DENY_ACTION,
                Err(e.clone()),
            )
            .await;
            assert_eq!(got, Err(e));
        }
    }

    #[test]
    fn the_recheck_deny_actions_are_the_routes_guard_actions() {
        assert_eq!(
            [SET_DENY_ACTION, REMOVE_DENY_ACTION],
            ["membership.set", "membership.removed"]
        );
    }

    // The three tests below reach the functions themselves. The database behind `state()` has no
    // tables, so an answer of 400 proves the input was refused before any connection was used: a
    // query would have answered 500.

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn create_functions_refuse_bad_input_before_any_query() {
        let state = state().await;
        let bad = |slug: &str| (slug.to_owned(), "Name".to_owned());
        let (slug, name) = bad("Bad Slug");
        let e = create_organization(
            &state,
            &caller(),
            &CreateOrganizationRequest {
                slug: slug.clone(),
                name: name.clone(),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(invalid_field(e).as_deref(), Some("slug"));
        let e = create_workspace(
            &state,
            &caller(),
            &chain(None, None),
            &CreateWorkspaceRequest { slug, name },
        )
        .await
        .unwrap_err();
        assert_eq!(invalid_field(e).as_deref(), Some("slug"));
        let e = create_project(
            &state,
            &caller(),
            &chain(Some(1), None),
            &CreateProjectRequest {
                slug: "p".into(),
                name: "P".into(),
                description: None,
                repo_url: Some("http://insecure.example".into()),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(invalid_field(e).as_deref(), Some("repoUrl"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn set_membership_refuses_a_bad_role_before_any_query() {
        let state = state().await;
        for role in ["owner", "", "ADMIN"] {
            let e = set_membership(
                &state,
                &caller(),
                &chain(None, None),
                Uuid::from_u128(2),
                &PutMemberRequest { role: role.into() },
            )
            .await
            .unwrap_err();
            assert_eq!(invalid_field(e).as_deref(), Some("role"), "{role:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn create_project_without_a_workspace_scope_is_500_not_a_write() {
        // A chain of an organization reaching `create_project` is a programming error of the handler.
        let state = state().await;
        let e = create_project(
            &state,
            &caller(),
            &chain(None, None),
            &CreateProjectRequest {
                slug: "p".into(),
                name: "P".into(),
                description: None,
                repo_url: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(e, ApiError::internal());
    }
}
