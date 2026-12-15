//! Tenancy writes (docs/specs/WB-003-tasks.md B-11): one function per write route. The handlers of
//! `api::tenancy` and `api::members` call `guard::check` first and pass the `ScopeChain` it returns,
//! so every organization, workspace and project id here comes from a stored row, never from a body.
//!
//! Each function validates its input before it takes a connection (no query, no lock, no hashing in
//! a transaction), opens one transaction, writes, appends the audit record as the last statement
//! (2.11) and commits. Locks are taken in one order: the `organization` row (T-16) first, the audit
//! lock last. This is the only module of `wb-server` that names a writer of `wb_store::projects`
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

/// A failure that has no body worth sending: the detail goes to the log, never a value.
fn internal(what: &'static str) -> ApiError {
    tracing::error!(kind = "handler_error", what, "request failed");
    ApiError::internal()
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

/// T-16: under the organization row lock, an organization-level change that takes `admin` away
/// from the only admin answers 409. A no-op for the other levels and for changes that keep or
/// give the role. Returns `404` when the organization is gone (archived since the guard ran).
/// `tx` must have run nothing else yet: the lock is the first statement.
async fn guard_last_admin(
    tx: &wb_store::db::Tx<'_>,
    chain: &ScopeChain,
    user: Uuid,
    new: Option<MemberRole>,
) -> Result<(), ApiError> {
    if Level::of(chain) != Level::Organization {
        return Ok(());
    }
    if !wb_store::projects::lock_organization(tx, chain.organization_id).await? {
        return Err(ApiError::not_found());
    }
    let current =
        wb_store::projects::get_membership(tx, user, chain.organization_id, None, None).await?;
    if demotes_admin(current.map(|m| m.role), new)
        && wb_store::projects::count_org_admins(tx, chain.organization_id).await? <= 1
    {
        return Err(ApiError::last_admin());
    }
    Ok(())
}

/// `POST /organizations` (`org.create`). The creator gets an explicit `admin` membership in the
/// same transaction (PM-2 (b)); the installation admin has no other access.
#[cfg_attr(not(test), expect(dead_code, reason = "used by B-12 or B-13"))]
pub async fn create_organization(
    state: &AppState,
    caller: &Caller,
    req: &CreateOrganizationRequest,
) -> Result<wb_store::projects::OrgRow, ApiError> {
    let name = slug_and_name(&req.slug, &req.name)?;
    let mut conn = state.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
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
#[cfg_attr(not(test), expect(dead_code, reason = "used by B-12 or B-13"))]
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
#[cfg_attr(not(test), expect(dead_code, reason = "used by B-12 or B-13"))]
pub async fn create_project(
    state: &AppState,
    caller: &Caller,
    chain: &ScopeChain,
    req: &CreateProjectRequest,
) -> Result<wb_store::projects::ProjectRow, ApiError> {
    let input = project_input(req)?;
    let ws = chain
        .workspace_id
        .ok_or_else(|| internal("project create without a workspace scope"))?;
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

/// `PUT /{scope}/{id}/members/{userId}` (`member.manage`). `chain` is the scope's, from the guard.
/// 400 `role`, 404 `userId` (no such user), 409 `conflict.last_admin` (T-16).
#[cfg_attr(not(test), expect(dead_code, reason = "used by B-12 or B-13"))]
pub async fn set_membership(
    state: &AppState,
    caller: &Caller,
    chain: &ScopeChain,
    user: Uuid,
    req: &PutMemberRequest,
) -> Result<wb_store::projects::MembershipRow, ApiError> {
    let role = validate::role(&req.role)?;
    let mut conn = state.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    guard_last_admin(&tx, chain, user, Some(role)).await?;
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
#[expect(dead_code, reason = "used by B-12 or B-13")]
pub async fn remove_membership(
    state: &AppState,
    caller: &Caller,
    chain: &ScopeChain,
    user: Uuid,
) -> Result<(), ApiError> {
    let mut conn = state.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    guard_last_admin(&tx, chain, user, None).await?;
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
        ScopeChain {
            organization_id: Uuid::from_u128(100),
            workspace_id: ws.map(Uuid::from_u128),
            project_id: project.map(Uuid::from_u128),
            org_role: Some(MemberRole::Admin),
            workspace_role: None,
            project_role: None,
        }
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
            "",
        ] {
            let field = invalid_field(project_input(&req(None, Some(url))).unwrap_err());
            assert_eq!(field.as_deref(), Some("repoUrl"), "{url:?}");
        }
        let field = invalid_field(project_input(&req(Some("a\u{7}b"), None)).unwrap_err());
        assert_eq!(field.as_deref(), Some("description"));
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
