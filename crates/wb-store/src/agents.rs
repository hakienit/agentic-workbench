//! Agent registry reads and writes (docs/specs/WB-011-tasks.md 2.2, 2.7, 2.8): `agent_definition` and
//! the read of `agent_framework` and the adapter capabilities of nodes. The writer is called only
//! from `wb-server` `crate::agent_registry`.

use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::db::{GenericClient, StoreError, Tx};

/// Constraint of `UNIQUE (organization_id, name, version)`: two creations of the same name at the
/// same moment compute the same version, and the second one loses on this constraint.
pub const VERSION_CONSTRAINT: &str = "agent_definition_organization_id_name_version_key";

#[derive(Debug, Clone, PartialEq)]
pub struct AgentDefinitionRow {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub workspace_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    pub name: String,
    pub version: i32,
    pub framework_id: String,
    pub prompt_template: String,
    pub tools: Value,
    pub output_schema: Option<Value>,
    pub default_policy: Option<Value>,
    pub model: Option<String>,
    pub created_by: Uuid,
    pub created_at: OffsetDateTime,
}

const COLUMNS: &str = "id, organization_id, workspace_id, project_id, name, version, framework_id,
     prompt_template, tools, output_schema, default_policy, model, created_by, created_at";

fn agent_from(row: &tokio_postgres::Row) -> Result<AgentDefinitionRow, StoreError> {
    Ok(AgentDefinitionRow {
        id: row.try_get(0)?,
        organization_id: row.try_get(1)?,
        workspace_id: row.try_get(2)?,
        project_id: row.try_get(3)?,
        name: row.try_get(4)?,
        version: row.try_get(5)?,
        framework_id: row.try_get(6)?,
        prompt_template: row.try_get(7)?,
        tools: row.try_get(8)?,
        output_schema: row.try_get(9)?,
        default_policy: row.try_get(10)?,
        model: row.try_get(11)?,
        created_by: row.try_get(12)?,
        created_at: row.try_get(13)?,
    })
}

/// What a creation stores. The ids come from the scope chain of the stored project, never from the
/// request.
pub struct NewAgentDefinition<'a> {
    pub organization_id: Uuid,
    pub workspace_id: Uuid,
    pub project_id: Uuid,
    pub name: &'a str,
    pub framework_id: &'a str,
    pub prompt_template: &'a str,
    pub tools: &'a Value,
    pub output_schema: Option<&'a Value>,
    pub default_policy: Option<&'a Value>,
    pub model: Option<&'a str>,
    pub created_by: Uuid,
}

/// Stores the next version of the name in the organization (`max(version) + 1`, archived versions
/// count) in one statement. Two creations at once compute the same number: the second one fails
/// with `UniqueViolation` on `VERSION_CONSTRAINT`, and the caller may send the request again.
pub async fn insert_agent_definition(
    tx: &Tx<'_>,
    new: &NewAgentDefinition<'_>,
) -> Result<AgentDefinitionRow, StoreError> {
    let sql = format!(
        "INSERT INTO agent_definition (id, organization_id, workspace_id, project_id, name, version,
                framework_id, prompt_template, tools, output_schema, default_policy, model, created_by)
         SELECT $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::text, COALESCE(MAX(version), 0) + 1,
                $6::text, $7::text, $8::jsonb, $9::jsonb, $10::jsonb, $11::text, $12::uuid
           FROM agent_definition WHERE organization_id = $2::uuid AND name = $5::text
         RETURNING {COLUMNS}"
    );
    agent_from(
        &tx.query_one(
            sql.as_str(),
            &[
                &Uuid::now_v7(),
                &new.organization_id,
                &new.workspace_id,
                &new.project_id,
                &new.name,
                &new.framework_id,
                &new.prompt_template,
                new.tools,
                &new.output_schema,
                &new.default_policy,
                &new.model,
                &new.created_by,
            ],
        )
        .await?,
    )
}

/// By id, whatever the caller can see: the handler takes the scope from this row and asks the guard.
pub async fn get_agent_definition(
    c: &impl GenericClient,
    id: Uuid,
) -> Result<Option<AgentDefinitionRow>, StoreError> {
    let sql = format!("SELECT {COLUMNS} FROM agent_definition WHERE id = $1");
    c.query_opt(sql.as_str(), &[&id])
        .await?
        .map(|r| agent_from(&r))
        .transpose()
}

/// Definitions of the project that are not archived; id ascending, keyset.
// ponytail: no index on `(project_id, id)` (WB-011-tasks 1: no migration for part A). The scan walks
// `agent_definition`, which holds the versions that maintainers made by hand. Add the index when a
// project passes a few thousand versions.
pub async fn list_agent_definitions(
    c: &impl GenericClient,
    project: Uuid,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<AgentDefinitionRow>, StoreError> {
    let sql = format!(
        "SELECT {COLUMNS} FROM agent_definition
         WHERE project_id = $1 AND id > $2 AND archived_at IS NULL ORDER BY id LIMIT $3"
    );
    let after = after.unwrap_or(Uuid::nil());
    c.query(sql.as_str(), &[&project, &after, &limit])
        .await?
        .iter()
        .map(agent_from)
        .collect()
}

/// `Some(enabled)` for a framework of the installation, `None` for an id that is not one.
pub async fn get_framework_enabled(
    c: &impl GenericClient,
    id: &str,
) -> Result<Option<bool>, StoreError> {
    c.query_opt("SELECT enabled FROM agent_framework WHERE id = $1", &[&id])
        .await?
        .map(|r| r.try_get(0).map_err(StoreError::from))
        .transpose()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameworkRow {
    pub id: String,
    pub display_name: String,
    pub enabled: bool,
}

/// Every framework, id ascending, keyset (`after` is the last id of the previous page).
pub async fn list_frameworks(
    c: &impl GenericClient,
    after: Option<&str>,
    limit: i64,
) -> Result<Vec<FrameworkRow>, StoreError> {
    // The empty text sorts before every id.
    let after = after.unwrap_or("");
    c.query(
        "SELECT id, display_name, enabled FROM agent_framework WHERE id > $1 ORDER BY id LIMIT $2",
        &[&after, &limit],
    )
    .await?
    .iter()
    .map(|r| {
        Ok(FrameworkRow {
            id: r.try_get(0)?,
            display_name: r.try_get(1)?,
            enabled: r.try_get(2)?,
        })
    })
    .collect()
}

/// The `(key, value)` of every capability named in `keys` (`adapter/<id>`) on the online nodes that
/// `user` can see: the one predicate of `nodes::VISIBLE`, so the list never shows a fact of a node
/// that `GET /nodes` would hide. One statement.
// ponytail: one row per visible online node and adapter. At P0 that is a few hundred rows at most;
// reduce in SQL (the best status per key) if nodes pass about 10^4.
pub async fn list_adapter_capabilities(
    c: &impl GenericClient,
    user_id: Uuid,
    keys: &[String],
) -> Result<Vec<(String, Value)>, StoreError> {
    let sql = format!(
        "SELECT cap.key, cap.value
           FROM node_capability cap
           JOIN execution_node n ON n.id = cap.node_id
           JOIN organization o ON o.id = n.organization_id
          WHERE cap.key = ANY($2) AND n.status = 'online' AND {}",
        crate::nodes::VISIBLE
    );
    c.query(sql.as_str(), &[&user_id, &keys])
        .await?
        .iter()
        .map(|r| Ok((r.try_get(0)?, r.try_get(1)?)))
        .collect()
}
