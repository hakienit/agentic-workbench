//! Executions and their policy snapshots (docs/specs/WB-011-tasks.md 2.6, 2.8; ADR-0035). The writers
//! are called only from `wb-workflow` `executions` (CI-03): the snapshot is computed by
//! `wb-server::policy` and written here at step E2.
//!
//! CI-03 names every `pub fn` of this file: a writer prefix or a reader prefix.

use serde_json::Value;
use uuid::Uuid;
use wb_domain::entity::AgentExecution;
use wb_domain::ids::{
    AgentDefinitionId, AgentExecutionId, ExecutionPolicySnapshotId, NodeId, OrganizationId,
    ProjectId, WorkerId, WorkflowRunId, WorkflowTaskId, WorkspaceId,
};
use wb_domain::values::AgentFrameworkId;

use crate::db::{GenericClient, StoreError, Tx};

fn bad(what: &'static str) -> StoreError {
    StoreError::Other(format!("stored {what} does not read back"))
}

/// A frozen snapshot. `content` is the whole document including its `hash`; `content_sha256` is the
/// lowercase hex digest of the same hash (the `hash` field without its `sha256:` prefix). `isolation`
/// and `credential_mode` are copies of the document.
pub struct NewPolicySnapshot<'a> {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub project_id: Uuid,
    pub schema_version: i32,
    pub content: &'a Value,
    pub content_sha256: &'a str,
    pub isolation: &'a str,
    pub credential_mode: &'a str,
}

/// The snapshots of step E2, in one statement. The table is append-only (trigger and grants).
pub async fn insert_execution_policy_snapshots(
    tx: &Tx<'_>,
    snapshots: &[NewPolicySnapshot<'_>],
) -> Result<(), StoreError> {
    let ids: Vec<Uuid> = snapshots.iter().map(|s| s.id).collect();
    let organizations: Vec<Uuid> = snapshots.iter().map(|s| s.organization_id).collect();
    let projects: Vec<Uuid> = snapshots.iter().map(|s| s.project_id).collect();
    let versions: Vec<i32> = snapshots.iter().map(|s| s.schema_version).collect();
    let contents: Vec<&Value> = snapshots.iter().map(|s| s.content).collect();
    let hashes: Vec<&str> = snapshots.iter().map(|s| s.content_sha256).collect();
    let isolations: Vec<&str> = snapshots.iter().map(|s| s.isolation).collect();
    let modes: Vec<&str> = snapshots.iter().map(|s| s.credential_mode).collect();
    tx.execute(
        "INSERT INTO execution_policy_snapshot (id, organization_id, project_id, schema_version,
                content, content_sha256, isolation, credential_mode)
         SELECT * FROM unnest($1::uuid[], $2::uuid[], $3::uuid[], $4::int[], $5::jsonb[], $6::text[],
                              $7::text[], $8::text[])",
        &[
            &ids,
            &organizations,
            &projects,
            &versions,
            &contents,
            &hashes,
            &isolations,
            &modes,
        ],
    )
    .await?;
    Ok(())
}

/// An execution at step E2: `queued`, with its snapshot, `fence` 0 and `attempt` 0 (the column
/// defaults). The ids of the run come from the locked run row.
pub struct NewExecution<'a> {
    pub id: Uuid,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub organization_id: Uuid,
    pub workspace_id: Uuid,
    pub project_id: Uuid,
    pub agent_definition_id: Uuid,
    pub framework_id: &'a str,
    pub state: &'a str,
    pub policy_snapshot_id: Uuid,
    pub credential_mode: &'a str,
    pub input: &'a Value,
}

/// The executions of step E2, in one statement. The foreign key to the snapshot needs the snapshot
/// row first, in the same transaction.
pub async fn insert_agent_executions(
    tx: &Tx<'_>,
    executions: &[NewExecution<'_>],
) -> Result<(), StoreError> {
    let ids: Vec<Uuid> = executions.iter().map(|e| e.id).collect();
    let tasks: Vec<Uuid> = executions.iter().map(|e| e.task_id).collect();
    let runs: Vec<Uuid> = executions.iter().map(|e| e.run_id).collect();
    let organizations: Vec<Uuid> = executions.iter().map(|e| e.organization_id).collect();
    let workspaces: Vec<Uuid> = executions.iter().map(|e| e.workspace_id).collect();
    let projects: Vec<Uuid> = executions.iter().map(|e| e.project_id).collect();
    let agents: Vec<Uuid> = executions.iter().map(|e| e.agent_definition_id).collect();
    let frameworks: Vec<&str> = executions.iter().map(|e| e.framework_id).collect();
    let states: Vec<&str> = executions.iter().map(|e| e.state).collect();
    let snapshots: Vec<Uuid> = executions.iter().map(|e| e.policy_snapshot_id).collect();
    let modes: Vec<&str> = executions.iter().map(|e| e.credential_mode).collect();
    let inputs: Vec<&Value> = executions.iter().map(|e| e.input).collect();
    tx.execute(
        "INSERT INTO agent_execution (id, task_id, run_id, organization_id, workspace_id, project_id,
                agent_definition_id, framework_id, state, policy_snapshot_id, credential_mode, input)
         SELECT * FROM unnest($1::uuid[], $2::uuid[], $3::uuid[], $4::uuid[], $5::uuid[], $6::uuid[],
                              $7::uuid[], $8::text[], $9::text[], $10::uuid[], $11::text[],
                              $12::jsonb[])",
        &[
            &ids,
            &tasks,
            &runs,
            &organizations,
            &workspaces,
            &projects,
            &agents,
            &frameworks,
            &states,
            &snapshots,
            &modes,
            &inputs,
        ],
    )
    .await?;
    Ok(())
}

const COLUMNS: &str = "e.id, e.task_id, e.run_id, e.organization_id, e.workspace_id, e.project_id,
     e.parent_execution_id, e.agent_definition_id, e.framework_id, e.state, e.policy_snapshot_id,
     e.credential_mode, e.input, e.output, e.error, e.usage, e.cancel_unconfirmed, e.deferred_exit,
     e.created_at, e.started_at, e.ended_at, e.node_id, e.fence, e.attempt, e.lease_expires_at,
     e.assigned_at, e.current_worker_id, e.last_rejected_node_id, e.last_rejected_at,
     e.reconcile_started_at";

fn execution_from(row: &tokio_postgres::Row) -> Result<AgentExecution, StoreError> {
    let state: String = row.try_get(9)?;
    let mode: Option<String> = row.try_get(11)?;
    Ok(AgentExecution {
        id: AgentExecutionId::from_uuid(row.try_get(0)?),
        task_id: WorkflowTaskId::from_uuid(row.try_get(1)?),
        run_id: WorkflowRunId::from_uuid(row.try_get(2)?),
        organization_id: OrganizationId::from_uuid(row.try_get(3)?),
        workspace_id: WorkspaceId::from_uuid(row.try_get(4)?),
        project_id: ProjectId::from_uuid(row.try_get(5)?),
        parent_execution_id: row
            .try_get::<_, Option<Uuid>>(6)?
            .map(AgentExecutionId::from_uuid),
        agent_definition_id: AgentDefinitionId::from_uuid(row.try_get(7)?),
        framework_id: AgentFrameworkId::parse(&row.try_get::<_, String>(8)?)
            .map_err(|_| bad("framework id"))?,
        state: state.parse().map_err(|_| bad("execution state"))?,
        policy_snapshot_id: row
            .try_get::<_, Option<Uuid>>(10)?
            .map(ExecutionPolicySnapshotId::from_uuid),
        credential_mode: mode
            .map(|m| m.parse().map_err(|_| bad("credential mode")))
            .transpose()?,
        input: row.try_get(12)?,
        output: row.try_get(13)?,
        error: row.try_get(14)?,
        usage: row.try_get(15)?,
        cancel_unconfirmed: row.try_get(16)?,
        deferred_exit: row.try_get(17)?,
        created_at: row.try_get(18)?,
        started_at: row.try_get(19)?,
        ended_at: row.try_get(20)?,
        node_id: row.try_get::<_, Option<Uuid>>(21)?.map(NodeId::from_uuid),
        fence: u64::try_from(row.try_get::<_, i64>(22)?).map_err(|_| bad("fence"))?,
        attempt: u64::try_from(row.try_get::<_, i32>(23)?).map_err(|_| bad("attempt"))?,
        lease_expires_at: row.try_get(24)?,
        assigned_at: row.try_get(25)?,
        current_worker_id: row.try_get::<_, Option<Uuid>>(26)?.map(WorkerId::from_uuid),
        last_rejected_node_id: row.try_get::<_, Option<Uuid>>(27)?.map(NodeId::from_uuid),
        last_rejected_at: row.try_get(28)?,
        reconcile_started_at: row.try_get(29)?,
    })
}

/// The executions of the given tasks (the root rows and their subagent rows), oldest first, each
/// with the content of its frozen snapshot (`None` before E2). Served by `agent_execution_task_idx`
/// and the primary key of the snapshot; `run_id` has no index, so the caller passes the task ids.
pub async fn list_executions_of_tasks(
    c: &impl GenericClient,
    tasks: &[Uuid],
) -> Result<Vec<(AgentExecution, Option<Value>)>, StoreError> {
    let sql = format!(
        "SELECT {COLUMNS}, s.content
           FROM agent_execution e
           LEFT JOIN execution_policy_snapshot s ON s.id = e.policy_snapshot_id
          WHERE e.task_id = ANY($1) ORDER BY e.created_at, e.id"
    );
    c.query(sql.as_str(), &[&tasks])
        .await?
        .iter()
        .map(|r| Ok((execution_from(r)?, r.try_get(30)?)))
        .collect()
}
