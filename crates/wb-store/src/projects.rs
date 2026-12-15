//! Tenancy reads and writes (docs/specs/WB-003-tasks.md 2.5). The scope chain (the guard's read) is
//! B-04; the writes and lists are B-11. Writers are called only from `wb-server` `crate::projects`.

use time::OffsetDateTime;
use uuid::Uuid;
use wb_domain::entity::MemberRole;

use crate::db::{GenericClient, StoreError, Tx};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeRef {
    Organization(Uuid),
    Workspace(Uuid),
    Project(Uuid),
}

/// The ancestors of a scope and the caller's membership role at each level (`None`: no row there).
/// Only `scope_chain` builds one outside tests: a chain made elsewhere would carry ids that no
/// stored row vouched for (`non_exhaustive`; the `test-support` feature adds `for_test`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ScopeChain {
    pub organization_id: Uuid,
    pub workspace_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    pub org_role: Option<MemberRole>,
    pub workspace_role: Option<MemberRole>,
    pub project_role: Option<MemberRole>,
}

#[cfg(feature = "test-support")]
impl ScopeChain {
    /// A chain for a unit test that has no database. `roles` are the organization, workspace and
    /// project roles, in that order.
    pub fn for_test(
        organization_id: Uuid,
        workspace_id: Option<Uuid>,
        project_id: Option<Uuid>,
        roles: [Option<MemberRole>; 3],
    ) -> ScopeChain {
        let [org_role, workspace_role, project_role] = roles;
        ScopeChain {
            organization_id,
            workspace_id,
            project_id,
            org_role,
            workspace_role,
            project_role,
        }
    }
}

/// One statement: the CTE `s(org, ws, prj)` resolves the object and its ancestors and drops it when
/// the object or an ancestor is archived; the role sub-selects use `membership_scope_key`
/// (`user_id, organization_id, workspace_id, project_id`, `NULLS NOT DISTINCT`), so each returns at most one row.
fn chain_sql(cte: &str) -> String {
    format!(
        "WITH s(org, ws, prj) AS ({cte})
         SELECT s.org, s.ws, s.prj,
           (SELECT m.role FROM membership m WHERE m.user_id = $2 AND m.organization_id = s.org
              AND m.workspace_id IS NULL AND m.project_id IS NULL),
           (SELECT m.role FROM membership m WHERE m.user_id = $2 AND m.organization_id = s.org
              AND m.workspace_id = s.ws AND m.project_id IS NULL),
           (SELECT m.role FROM membership m WHERE m.user_id = $2 AND m.organization_id = s.org
              AND m.workspace_id = s.ws AND m.project_id = s.prj)
         FROM s"
    )
}

fn role(row: &tokio_postgres::Row, at: usize) -> Result<Option<MemberRole>, StoreError> {
    let text: Option<String> = row.try_get(at)?;
    text.map(|t| {
        t.parse()
            .map_err(|_| StoreError::Other("unknown member role".into()))
    })
    .transpose()
}

/// `None`: the object does not exist, or it or an ancestor is archived. The roles are the
/// caller's membership rows at each level; the scope comes from the stored row, never from the request.
pub async fn scope_chain(
    c: &impl GenericClient,
    user_id: Uuid,
    scope: ScopeRef,
) -> Result<Option<ScopeChain>, StoreError> {
    let (cte, id) = match scope {
        ScopeRef::Organization(id) => (
            "SELECT o.id, NULL::uuid, NULL::uuid FROM organization o
             WHERE o.id = $1 AND o.archived_at IS NULL",
            id,
        ),
        ScopeRef::Workspace(id) => (
            "SELECT o.id, w.id, NULL::uuid FROM workspace w JOIN organization o ON o.id = w.organization_id
             WHERE w.id = $1 AND w.archived_at IS NULL AND o.archived_at IS NULL",
            id,
        ),
        ScopeRef::Project(id) => (
            "SELECT o.id, w.id, p.id FROM project p
               JOIN workspace w ON w.id = p.workspace_id JOIN organization o ON o.id = p.organization_id
             WHERE p.id = $1 AND p.archived_at IS NULL AND w.archived_at IS NULL AND o.archived_at IS NULL",
            id,
        ),
    };
    let sql = chain_sql(cte);
    let Some(row) = c.query_opt(sql.as_str(), &[&id, &user_id]).await? else {
        return Ok(None);
    };
    Ok(Some(ScopeChain {
        organization_id: row.try_get(0)?,
        workspace_id: row.try_get(1)?,
        project_id: row.try_get(2)?,
        org_role: role(&row, 3)?,
        workspace_role: role(&row, 4)?,
        project_role: role(&row, 5)?,
    }))
}

// ---- rows ----

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrgRow {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub created_at: OffsetDateTime,
    pub archived_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRow {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub slug: String,
    pub name: String,
    pub created_at: OffsetDateTime,
    pub archived_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRow {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub workspace_id: Uuid,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub repo_url: Option<String>,
    pub created_by: Uuid,
    pub created_at: OffsetDateTime,
    pub archived_at: Option<OffsetDateTime>,
}

/// A membership row with the member's email and display name (joined from `app_user`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MembershipRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub organization_id: Uuid,
    pub workspace_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    pub role: MemberRole,
    pub created_by: Option<Uuid>,
    pub created_at: OffsetDateTime,
    pub email: String,
    pub display_name: String,
}

const ORG_COLUMNS: &str = "id, slug, name, created_at, archived_at";
const WORKSPACE_COLUMNS: &str = "id, organization_id, slug, name, created_at, archived_at";
const PROJECT_COLUMNS: &str = "id, organization_id, workspace_id, slug, name, description, repo_url, created_by, created_at, archived_at";
/// `m` is the alias of the membership rows (or of the CTE that returned them), `u` of `app_user`.
const MEMBER_COLUMNS: &str = "m.id, m.user_id, m.organization_id, m.workspace_id, m.project_id, m.role, m.created_by, m.created_at, u.email::text, u.display_name";
const MEMBER_COLUMNS_RETURNED: &str =
    "id, user_id, organization_id, workspace_id, project_id, role, created_by, created_at";

fn org_from(row: &tokio_postgres::Row) -> Result<OrgRow, StoreError> {
    Ok(OrgRow {
        id: row.try_get(0)?,
        slug: row.try_get(1)?,
        name: row.try_get(2)?,
        created_at: row.try_get(3)?,
        archived_at: row.try_get(4)?,
    })
}

fn workspace_from(row: &tokio_postgres::Row) -> Result<WorkspaceRow, StoreError> {
    Ok(WorkspaceRow {
        id: row.try_get(0)?,
        organization_id: row.try_get(1)?,
        slug: row.try_get(2)?,
        name: row.try_get(3)?,
        created_at: row.try_get(4)?,
        archived_at: row.try_get(5)?,
    })
}

fn project_from(row: &tokio_postgres::Row) -> Result<ProjectRow, StoreError> {
    Ok(ProjectRow {
        id: row.try_get(0)?,
        organization_id: row.try_get(1)?,
        workspace_id: row.try_get(2)?,
        slug: row.try_get(3)?,
        name: row.try_get(4)?,
        description: row.try_get(5)?,
        repo_url: row.try_get(6)?,
        created_by: row.try_get(7)?,
        created_at: row.try_get(8)?,
        archived_at: row.try_get(9)?,
    })
}

fn member_from(row: &tokio_postgres::Row) -> Result<MembershipRow, StoreError> {
    let role: String = row.try_get(5)?;
    Ok(MembershipRow {
        id: row.try_get(0)?,
        user_id: row.try_get(1)?,
        organization_id: row.try_get(2)?,
        workspace_id: row.try_get(3)?,
        project_id: row.try_get(4)?,
        role: role
            .parse()
            .map_err(|_| StoreError::Other("unknown member role".into()))?,
        created_by: row.try_get(6)?,
        created_at: row.try_get(7)?,
        email: row.try_get(8)?,
        display_name: row.try_get(9)?,
    })
}

// ---- writes (called only from `wb-server` `crate::projects`; ids are UUIDv7 made here) ----

/// A duplicate slug is `UniqueViolation` on `organization_slug_key` (slugs are unique across the installation).
pub async fn insert_organization(
    tx: &Tx<'_>,
    slug: &str,
    name: &str,
) -> Result<OrgRow, StoreError> {
    let sql = format!(
        "INSERT INTO organization (id, slug, name) VALUES ($1, $2, $3) RETURNING {ORG_COLUMNS}"
    );
    org_from(
        &tx.query_one(sql.as_str(), &[&Uuid::now_v7(), &slug, &name])
            .await?,
    )
}

/// A duplicate slug in the organization is `UniqueViolation` on `workspace_organization_id_slug_key`.
pub async fn insert_workspace(
    tx: &Tx<'_>,
    org: Uuid,
    slug: &str,
    name: &str,
) -> Result<WorkspaceRow, StoreError> {
    let sql = format!(
        "INSERT INTO workspace (id, organization_id, slug, name) VALUES ($1, $2, $3, $4)
         RETURNING {WORKSPACE_COLUMNS}"
    );
    workspace_from(
        &tx.query_one(sql.as_str(), &[&Uuid::now_v7(), &org, &slug, &name])
            .await?,
    )
}

/// The caller passes `org` and `ws` from the stored workspace row; the composite foreign key
/// `(workspace_id, organization_id)` refuses a pair that does not match. A duplicate slug in the
/// workspace is `UniqueViolation` on `project_workspace_id_slug_key`.
#[allow(clippy::too_many_arguments)]
pub async fn insert_project(
    tx: &Tx<'_>,
    org: Uuid,
    ws: Uuid,
    slug: &str,
    name: &str,
    description: Option<&str>,
    repo_url: Option<&str>,
    created_by: Uuid,
) -> Result<ProjectRow, StoreError> {
    let sql = format!(
        "INSERT INTO project (id, organization_id, workspace_id, slug, name, description, repo_url, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING {PROJECT_COLUMNS}"
    );
    project_from(
        &tx.query_one(
            sql.as_str(),
            &[
                &Uuid::now_v7(),
                &org,
                &ws,
                &slug,
                &name,
                &description,
                &repo_url,
                &created_by,
            ],
        )
        .await?,
    )
}

/// Inserts the membership or, when the user already has a row at that scope, replaces its role
/// (`created_by` and `created_at` stay). `NULL` scope columns conflict because
/// `membership_scope_key` is `NULLS NOT DISTINCT` and the conflict target names its columns, so two
/// identical concurrent calls leave one row. An unknown `user` is `ForeignKey` on
/// `membership_user_id_fkey`.
pub async fn upsert_membership(
    tx: &Tx<'_>,
    user: Uuid,
    org: Uuid,
    ws: Option<Uuid>,
    project: Option<Uuid>,
    role: MemberRole,
    created_by: Uuid,
) -> Result<MembershipRow, StoreError> {
    let sql = format!(
        "WITH m AS (
           INSERT INTO membership (id, user_id, organization_id, workspace_id, project_id, role, created_by)
           VALUES ($1, $2, $3, $4, $5, $6, $7)
           ON CONFLICT (user_id, organization_id, workspace_id, project_id)
             DO UPDATE SET role = EXCLUDED.role
           RETURNING {MEMBER_COLUMNS_RETURNED})
         SELECT {MEMBER_COLUMNS} FROM m JOIN app_user u ON u.id = m.user_id"
    );
    member_from(
        &tx.query_one(
            sql.as_str(),
            &[
                &Uuid::now_v7(),
                &user,
                &org,
                &ws,
                &project,
                &role.as_str(),
                &created_by,
            ],
        )
        .await?,
    )
}

/// The deleted row, or `None` when the user had no membership exactly at that scope.
pub async fn delete_membership(
    tx: &Tx<'_>,
    user: Uuid,
    org: Uuid,
    ws: Option<Uuid>,
    project: Option<Uuid>,
) -> Result<Option<MembershipRow>, StoreError> {
    let sql = format!(
        "WITH m AS (
           DELETE FROM membership
           WHERE user_id = $1 AND organization_id = $2
             AND workspace_id IS NOT DISTINCT FROM $3::uuid AND project_id IS NOT DISTINCT FROM $4::uuid
           RETURNING {MEMBER_COLUMNS_RETURNED})
         SELECT {MEMBER_COLUMNS} FROM m JOIN app_user u ON u.id = m.user_id"
    );
    tx.query_opt(sql.as_str(), &[&user, &org, &ws, &project])
        .await?
        .map(|r| member_from(&r))
        .transpose()
}

/// `SELECT ... FOR NO KEY UPDATE` on the organization row (T-16; it serialises admin changes without blocking foreign-key inserts that only take KEY SHARE). `false`: no such organization, or it is
/// archived. Take it before any other lock of the change, and before `audit::append`.
pub async fn lock_organization(tx: &Tx<'_>, org: Uuid) -> Result<bool, StoreError> {
    Ok(tx
        .query_opt(
            "SELECT id FROM organization WHERE id = $1 AND archived_at IS NULL FOR NO KEY UPDATE",
            &[&org],
        )
        .await?
        .is_some())
}

/// Organization-level rows (no workspace, no project) with role `admin` whose user is `active` (D-1:
/// the row of a disabled user does not count). Read it after `lock_organization`: the lock is what
/// makes the count stable until commit. No row lock here: Postgres refuses `FOR SHARE` on an aggregate.
pub async fn count_org_admins(tx: &Tx<'_>, org: Uuid) -> Result<i64, StoreError> {
    Ok(tx
        .query_one(
            "SELECT count(*) FROM membership m JOIN app_user u ON u.id = m.user_id
             WHERE m.organization_id = $1 AND m.workspace_id IS NULL AND m.project_id IS NULL
               AND m.role = 'admin' AND u.status = 'active'",
            &[&org],
        )
        .await?
        .get(0))
}

/// Like `count_org_admins`, without the row of `user`: the active admins that stay when `user`
/// loses the role (or is already disabled). Same locking rule.
pub async fn count_other_active_org_admins(
    tx: &Tx<'_>,
    org: Uuid,
    user: Uuid,
) -> Result<i64, StoreError> {
    Ok(tx
        .query_one(
            "SELECT count(*) FROM membership m JOIN app_user u ON u.id = m.user_id
             WHERE m.organization_id = $1 AND m.workspace_id IS NULL AND m.project_id IS NULL
               AND m.role = 'admin' AND u.status = 'active' AND m.user_id <> $2",
            &[&org, &user],
        )
        .await?
        .get(0))
}

/// The live organizations where `user` is an active user with an organization-level `admin` row, id
/// ascending (the order in which `lock_organization` must be called). Takes no lock.
pub async fn list_admin_org_ids(tx: &Tx<'_>, user: Uuid) -> Result<Vec<Uuid>, StoreError> {
    let rows = tx
        .query(
            "SELECT m.organization_id FROM membership m
               JOIN organization o ON o.id = m.organization_id
               JOIN app_user u ON u.id = m.user_id
             WHERE m.user_id = $1 AND m.workspace_id IS NULL AND m.project_id IS NULL
               AND m.role = 'admin' AND o.archived_at IS NULL AND u.status = 'active'
             ORDER BY m.organization_id",
            &[&user],
        )
        .await?;
    rows.iter()
        .map(|r| r.try_get(0).map_err(StoreError::from))
        .collect()
}

/// `SELECT ... FOR UPDATE` on the user row: the disable path, after its organization locks. `false`:
/// no such user. Lock order (D-1): organization rows in id order, then the user row; never an
/// organization lock after this one.
pub async fn lock_user_for_update(tx: &Tx<'_>, user: Uuid) -> Result<bool, StoreError> {
    Ok(tx
        .query_opt("SELECT id FROM app_user WHERE id = $1 FOR UPDATE", &[&user])
        .await?
        .is_some())
}

/// `SELECT ... FOR KEY SHARE` on the user row, which waits for a disable that holds
/// `lock_user_for_update` and then reads the committed status. `Some(true)`: the user is active;
/// `None`: no such user. For a write that makes `user` an organization admin or creates an organization.
pub async fn lock_user_key_share(tx: &Tx<'_>, user: Uuid) -> Result<Option<bool>, StoreError> {
    tx.query_opt(
        "SELECT status = 'active' FROM app_user WHERE id = $1 FOR KEY SHARE",
        &[&user],
    )
    .await?
    .map(|r| r.try_get(0).map_err(StoreError::from))
    .transpose()
}

// ---- reads ----

/// The membership of `user` exactly at that scope (not inherited). Not in 2.5: the last-admin rule
/// needs the role a change replaces.
pub async fn get_membership(
    c: &impl GenericClient,
    user: Uuid,
    org: Uuid,
    ws: Option<Uuid>,
    project: Option<Uuid>,
) -> Result<Option<MembershipRow>, StoreError> {
    let sql = format!(
        "SELECT {MEMBER_COLUMNS} FROM membership m JOIN app_user u ON u.id = m.user_id
         WHERE m.user_id = $1 AND m.organization_id = $2
           AND m.workspace_id IS NOT DISTINCT FROM $3::uuid AND m.project_id IS NOT DISTINCT FROM $4::uuid"
    );
    c.query_opt(sql.as_str(), &[&user, &org, &ws, &project])
        .await?
        .map(|r| member_from(&r))
        .transpose()
}

/// By id, archived or not (the guard's `scope_chain` already hides an archived project).
pub async fn get_project(
    c: &impl GenericClient,
    id: Uuid,
) -> Result<Option<ProjectRow>, StoreError> {
    let sql = format!("SELECT {PROJECT_COLUMNS} FROM project WHERE id = $1");
    c.query_opt(sql.as_str(), &[&id])
        .await?
        .map(|r| project_from(&r))
        .transpose()
}

// The nil UUID sorts before every UUIDv7 and the key columns serve the range scans below.

/// Organizations where the user has a membership at any level, not archived; id ascending. The
/// sub-select reads the user's own rows through `membership_scope_key` (its first column is the user).
pub async fn list_organizations_for(
    c: &impl GenericClient,
    user: Uuid,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<OrgRow>, StoreError> {
    let sql = format!(
        "SELECT {} FROM organization o
           JOIN (SELECT DISTINCT organization_id FROM membership WHERE user_id = $1 AND organization_id > $2) mo
             ON mo.organization_id = o.id
         WHERE o.archived_at IS NULL ORDER BY o.id LIMIT $3",
        ORG_COLUMNS
            .split(", ")
            .map(|c| format!("o.{c}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let after = after.unwrap_or(Uuid::nil());
    c.query(sql.as_str(), &[&user, &after, &limit])
        .await?
        .iter()
        .map(org_from)
        .collect()
}

/// Workspaces of the organization, not archived; id ascending.
pub async fn list_workspaces(
    c: &impl GenericClient,
    org: Uuid,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<WorkspaceRow>, StoreError> {
    let sql = format!(
        "SELECT {WORKSPACE_COLUMNS} FROM workspace
         WHERE organization_id = $1 AND id > $2 AND archived_at IS NULL ORDER BY id LIMIT $3"
    );
    let after = after.unwrap_or(Uuid::nil());
    c.query(sql.as_str(), &[&org, &after, &limit])
        .await?
        .iter()
        .map(workspace_from)
        .collect()
}

/// Projects of the workspace, not archived; id ascending.
pub async fn list_projects(
    c: &impl GenericClient,
    ws: Uuid,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<ProjectRow>, StoreError> {
    let sql = format!(
        "SELECT {PROJECT_COLUMNS} FROM project
         WHERE workspace_id = $1 AND id > $2 AND archived_at IS NULL ORDER BY id LIMIT $3"
    );
    let after = after.unwrap_or(Uuid::nil());
    c.query(sql.as_str(), &[&ws, &after, &limit])
        .await?
        .iter()
        .map(project_from)
        .collect()
}

/// The rows exactly at the scope of `scope` (the deepest level it names), not inherited ones;
/// `user_id` ascending, `after` is the last `user_id` of the previous page. At most one row per user.
pub async fn list_members(
    c: &impl GenericClient,
    scope: &ScopeChain,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<MembershipRow>, StoreError> {
    let sql = format!(
        "SELECT {MEMBER_COLUMNS} FROM membership m JOIN app_user u ON u.id = m.user_id
         WHERE m.organization_id = $1
           AND m.workspace_id IS NOT DISTINCT FROM $2::uuid AND m.project_id IS NOT DISTINCT FROM $3::uuid
           AND m.user_id > $4
         ORDER BY m.user_id LIMIT $5"
    );
    let after = after.unwrap_or(Uuid::nil());
    c.query(
        sql.as_str(),
        &[
            &scope.organization_id,
            &scope.workspace_id,
            &scope.project_id,
            &after,
            &limit,
        ],
    )
    .await?
    .iter()
    .map(member_from)
    .collect()
}
