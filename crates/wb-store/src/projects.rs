//! Tenancy reads and writes (docs/specs/WB-003-tasks.md 2.5). This file holds the reads of B-04 (the
//! guard's scope chain); the writes and lists are added by B-11.

use uuid::Uuid;
use wb_domain::entity::MemberRole;

use crate::db::{GenericClient, StoreError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeRef {
    Organization(Uuid),
    Workspace(Uuid),
    Project(Uuid),
}

/// The ancestors of a scope and the caller's membership role at each level (`None`: no row there).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeChain {
    pub organization_id: Uuid,
    pub workspace_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    pub org_role: Option<MemberRole>,
    pub workspace_role: Option<MemberRole>,
    pub project_role: Option<MemberRole>,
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
