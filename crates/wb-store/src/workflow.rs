//! Workflow definitions, runs and tasks (docs/specs/WB-011-tasks.md 2.2, 2.6, 2.8). The writers are
//! called only from `wb-workflow` `native` (CI-03). Rows come back as the entities of `wb-domain`;
//! a stored value that does not read back is a `StoreError`, never a wrong value.
//!
//! CI-03 names every `pub fn` of this file: a writer prefix or a reader prefix.

use std::fmt::Write as _;

use serde_json::Value;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use uuid::Uuid;
use wb_domain::entity::{
    AdapterImpl, AgentDefinition, MemberRole, WorkflowDefinition, WorkflowRun, WorkflowTask,
};
use wb_domain::ids::{
    AgentDefinitionId, AgentExecutionId, OrganizationId, ProjectId, UserId, WorkflowDefinitionId,
    WorkflowRunId, WorkflowTaskId, WorkspaceId,
};
use wb_domain::values::AgentFrameworkId;

use crate::db::{GenericClient, StoreError, Tx};

/// Constraint of `UNIQUE (project_id, name, version)`: two creations of the same name at the same
/// moment compute the same version, and the second one loses on this constraint.
pub const DEFINITION_VERSION_CONSTRAINT: &str = "workflow_definition_project_id_name_version_key";

fn bad(what: &'static str) -> StoreError {
    StoreError::Other(format!("stored {what} does not read back"))
}

// ---- clock and ids ----

/// The database clock of the transaction (`now()` is the same for every statement of it) and `ids`
/// new UUIDv7, in ascending order. A step needs every id before its first write.
pub async fn get_step_clock(
    c: &impl GenericClient,
    ids: usize,
) -> Result<(OffsetDateTime, Vec<Uuid>), StoreError> {
    let now: OffsetDateTime = c.query_one("SELECT now()", &[]).await?.try_get(0)?;
    // The caller asks for a few per task; the cap keeps a wrong count from allocating without end.
    let ids = (0..ids.min(100_000)).map(|_| Uuid::now_v7()).collect();
    Ok((now, ids))
}

// ---- definitions ----

fn definition_from(row: &tokio_postgres::Row) -> Result<WorkflowDefinition, StoreError> {
    Ok(WorkflowDefinition {
        id: WorkflowDefinitionId::from_uuid(row.try_get(0)?),
        organization_id: OrganizationId::from_uuid(row.try_get(1)?),
        workspace_id: WorkspaceId::from_uuid(row.try_get(2)?),
        project_id: ProjectId::from_uuid(row.try_get(3)?),
        name: row.try_get(4)?,
        version: u32::try_from(row.try_get::<_, i32>(5)?).map_err(|_| bad("definition version"))?,
        spec: row.try_get(6)?,
        spec_sha256: row.try_get(7)?,
        created_by: UserId::from_uuid(row.try_get(8)?),
        created_at: row.try_get(9)?,
        archived_at: row.try_get(10)?,
    })
}

const DEFINITION_COLUMNS: &str = "id, organization_id, workspace_id, project_id, name, version,
     spec, spec_sha256, created_by, created_at, archived_at";

pub struct NewWorkflowDefinition<'a> {
    pub organization_id: Uuid,
    pub workspace_id: Uuid,
    pub project_id: Uuid,
    pub name: &'a str,
    pub spec: &'a Value,
    pub created_by: Uuid,
}

/// `spec_sha256`: lowercase hex SHA-256 of `serde_json::to_vec(spec)` (object keys sorted).
///
/// Stores the next version of the name in the project (`max(version) + 1`, archived versions count)
/// in one statement. Two creations at once compute the same number: the second one fails with
/// `UniqueViolation` on `DEFINITION_VERSION_CONSTRAINT`, and the caller may send the request again.
pub async fn insert_workflow_definition(
    tx: &Tx<'_>,
    new: &NewWorkflowDefinition<'_>,
) -> Result<WorkflowDefinition, StoreError> {
    let sql = format!(
        "INSERT INTO workflow_definition (id, organization_id, workspace_id, project_id, name, version,
                spec, spec_sha256, created_by)
         SELECT $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::text, COALESCE(MAX(version), 0) + 1,
                $6::jsonb, $7::text, $8::uuid
           FROM workflow_definition WHERE project_id = $4::uuid AND name = $5::text
         RETURNING {DEFINITION_COLUMNS}"
    );
    let digest = Sha256::digest(serde_json::to_vec(new.spec).map_err(|_| bad("definition spec"))?);
    let spec_sha256 = digest.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    });
    definition_from(
        &tx.query_one(
            sql.as_str(),
            &[
                &Uuid::now_v7(),
                &new.organization_id,
                &new.workspace_id,
                &new.project_id,
                &new.name,
                new.spec,
                &spec_sha256,
                &new.created_by,
            ],
        )
        .await?,
    )
}

/// By id, archived or not: a run reads the exact version that it was submitted with.
pub async fn get_workflow_definition(
    c: &impl GenericClient,
    id: Uuid,
) -> Result<Option<WorkflowDefinition>, StoreError> {
    let sql = format!("SELECT {DEFINITION_COLUMNS} FROM workflow_definition WHERE id = $1");
    c.query_opt(sql.as_str(), &[&id])
        .await?
        .map(|r| definition_from(&r))
        .transpose()
}

/// Definitions of the project that are not archived; id ascending, keyset.
// ponytail: served by `workflow_definition_project_id_name_version_key` for the project filter and a
// sort on `id`; no migration in part A. Add `(project_id, id)` when a project passes a few thousand
// versions.
pub async fn list_workflow_definitions(
    c: &impl GenericClient,
    project: Uuid,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<WorkflowDefinition>, StoreError> {
    let sql = format!(
        "SELECT {DEFINITION_COLUMNS} FROM workflow_definition
         WHERE project_id = $1 AND id > $2 AND archived_at IS NULL ORDER BY id LIMIT $3"
    );
    let after = after.unwrap_or(Uuid::nil());
    c.query(sql.as_str(), &[&project, &after, &limit])
        .await?
        .iter()
        .map(definition_from)
        .collect()
}

// ---- the agents of a project ----

/// An agent of a project with the two facts of its framework that Validating needs.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectAgent {
    pub agent: AgentDefinition,
    pub framework_enabled: bool,
    /// `None`: a framework without an adapter.
    pub adapter_impl: Option<AdapterImpl>,
}

/// The agents among `ids` that belong to this project (`project_id`, not archived): one statement.
/// An id of another project, an organization-level agent and an id that does not exist are all
/// left out, so the caller cannot tell them apart.
pub async fn list_project_agents(
    c: &impl GenericClient,
    project: Uuid,
    ids: &[Uuid],
) -> Result<Vec<ProjectAgent>, StoreError> {
    c.query(
        "SELECT a.id, a.organization_id, a.workspace_id, a.project_id, a.name, a.version,
                a.framework_id, a.prompt_template, a.tools, a.output_schema, a.default_policy,
                a.model, a.created_by, a.created_at, a.archived_at, f.enabled, f.adapter_impl
           FROM agent_definition a JOIN agent_framework f ON f.id = a.framework_id
          WHERE a.project_id = $1 AND a.id = ANY($2) AND a.archived_at IS NULL",
        &[&project, &ids],
    )
    .await?
    .iter()
    .map(|r| {
        let adapter: Option<String> = r.try_get(16)?;
        Ok(ProjectAgent {
            agent: AgentDefinition {
                id: AgentDefinitionId::from_uuid(r.try_get(0)?),
                organization_id: OrganizationId::from_uuid(r.try_get(1)?),
                workspace_id: r.try_get::<_, Option<Uuid>>(2)?.map(WorkspaceId::from_uuid),
                project_id: r.try_get::<_, Option<Uuid>>(3)?.map(ProjectId::from_uuid),
                name: r.try_get(4)?,
                version: u32::try_from(r.try_get::<_, i32>(5)?)
                    .map_err(|_| bad("agent version"))?,
                framework_id: AgentFrameworkId::parse(&r.try_get::<_, String>(6)?)
                    .map_err(|_| bad("framework id"))?,
                prompt_template: r.try_get(7)?,
                tools: r.try_get(8)?,
                output_schema: r.try_get(9)?,
                default_policy: r.try_get(10)?,
                model: r.try_get(11)?,
                created_by: UserId::from_uuid(r.try_get(12)?),
                created_at: r.try_get(13)?,
                archived_at: r.try_get(14)?,
            },
            framework_enabled: r.try_get(15)?,
            adapter_impl: adapter
                .map(|a| a.parse().map_err(|_| bad("adapter implementation")))
                .transpose()?,
        })
    })
    .collect()
}

// ---- what Validating reads besides the definition ----

/// `default_policy` of the three tiers above a project, as stored.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TierPolicies {
    pub organization: Option<Value>,
    pub workspace: Option<Value>,
    pub project: Option<Value>,
}

/// One statement, three primary-key lookups.
pub async fn get_tier_policies(
    c: &impl GenericClient,
    organization: Uuid,
    workspace: Uuid,
    project: Uuid,
) -> Result<TierPolicies, StoreError> {
    let row = c
        .query_one(
            "SELECT (SELECT default_policy FROM organization WHERE id = $1),
                    (SELECT default_policy FROM workspace WHERE id = $2),
                    (SELECT default_policy FROM project WHERE id = $3)",
            &[&organization, &workspace, &project],
        )
        .await?;
    Ok(TierPolicies {
        organization: row.try_get(0)?,
        workspace: row.try_get(1)?,
        project: row.try_get(2)?,
    })
}

/// The installation keys for model providers that are enabled: no organization, purpose
/// `model_api_key`, not disabled. At most one per provider: the oldest (`created_at`, then `id`), so
/// that the choice never depends on the order of the rows. `(provider, secret_ref id)`.
pub async fn list_installation_model_keys(
    c: &impl GenericClient,
) -> Result<Vec<(String, Uuid)>, StoreError> {
    c.query(
        "SELECT DISTINCT ON (provider) provider, id FROM secret_ref
          WHERE organization_id IS NULL AND purpose = 'model_api_key' AND disabled_at IS NULL
          ORDER BY provider, created_at, id",
        &[],
    )
    .await?
    .iter()
    .map(|r| Ok((r.try_get(0)?, r.try_get(1)?)))
    .collect()
}

// ---- runs ----

const RUN_COLUMNS: &str = "id, organization_id, workspace_id, project_id, workflow_definition_id,
     backend, state, sub_state, inputs, result, failure, cancel_requested_at, cancel_requested_by,
     submitted_by, idempotency_key, created_at, started_at, ended_at";

fn run_from(row: &tokio_postgres::Row) -> Result<WorkflowRun, StoreError> {
    let state: String = row.try_get(6)?;
    let sub_state: Option<String> = row.try_get(7)?;
    Ok(WorkflowRun {
        id: WorkflowRunId::from_uuid(row.try_get(0)?),
        organization_id: OrganizationId::from_uuid(row.try_get(1)?),
        workspace_id: WorkspaceId::from_uuid(row.try_get(2)?),
        project_id: ProjectId::from_uuid(row.try_get(3)?),
        workflow_definition_id: WorkflowDefinitionId::from_uuid(row.try_get(4)?),
        backend: row.try_get(5)?,
        state: state.parse().map_err(|_| bad("run state"))?,
        sub_state: sub_state
            .map(|s| s.parse().map_err(|_| bad("run sub-state")))
            .transpose()?,
        inputs: row.try_get(8)?,
        result: row.try_get(9)?,
        failure: row.try_get(10)?,
        cancel_requested_at: row.try_get(11)?,
        cancel_requested_by: row.try_get::<_, Option<Uuid>>(12)?.map(UserId::from_uuid),
        submitted_by: UserId::from_uuid(row.try_get(13)?),
        idempotency_key: row.try_get(14)?,
        created_at: row.try_get(15)?,
        started_at: row.try_get(16)?,
        ended_at: row.try_get(17)?,
    })
}

pub struct NewWorkflowRun<'a> {
    pub id: Uuid,
    /// The project of the request, from the stored scope chain.
    pub project_id: Uuid,
    pub workflow_definition_id: Uuid,
    pub inputs: &'a Value,
    /// The caller of the request that makes the row: the submitter for good.
    pub submitted_by: Uuid,
    pub idempotency_key: &'a str,
}

/// Step R1: the run in `created`. The organization and workspace ids are those of the definition,
/// which belongs to `project_id`. `None`: the key is already used in the project, or the definition
/// is not in the project or is archived. The conflict is decided by the unique key, so two requests
/// at the same moment make one row; the loser waits for the winner to commit.
pub async fn insert_workflow_run(
    tx: &Tx<'_>,
    new: &NewWorkflowRun<'_>,
) -> Result<Option<WorkflowRun>, StoreError> {
    let sql = format!(
        "INSERT INTO workflow_run (id, organization_id, workspace_id, project_id,
                workflow_definition_id, state, inputs, submitted_by, idempotency_key)
         SELECT $1::uuid, d.organization_id, d.workspace_id, d.project_id, d.id, 'created',
                $3::jsonb, $4::uuid, $5::text
           FROM workflow_definition d
          WHERE d.id = $2::uuid AND d.project_id = $6::uuid AND d.archived_at IS NULL
         ON CONFLICT (project_id, idempotency_key) DO NOTHING
         RETURNING {RUN_COLUMNS}"
    );
    tx.query_opt(
        sql.as_str(),
        &[
            &new.id,
            &new.workflow_definition_id,
            new.inputs,
            &new.submitted_by,
            &new.idempotency_key,
            &new.project_id,
        ],
    )
    .await?
    .map(|r| run_from(&r))
    .transpose()
}

/// The run that holds `key` in the project, and whether the request is the same body: the same
/// definition id and `jsonb` equality of `inputs` (key order and white space do not count, numbers
/// compare by value, the order of a list counts). Decided in SQL on the stored columns.
pub async fn get_workflow_run_by_key(
    c: &impl GenericClient,
    project: Uuid,
    key: &str,
    workflow_definition_id: Uuid,
    inputs: &Value,
) -> Result<Option<(WorkflowRun, bool)>, StoreError> {
    let sql = format!(
        "SELECT {RUN_COLUMNS}, (workflow_definition_id = $3::uuid AND inputs = $4::jsonb)
           FROM workflow_run WHERE project_id = $1 AND idempotency_key = $2"
    );
    c.query_opt(
        sql.as_str(),
        &[&project, &key, &workflow_definition_id, inputs],
    )
    .await?
    .map(|r| Ok((run_from(&r)?, r.try_get(18)?)))
    .transpose()
}

pub async fn get_workflow_run(
    c: &impl GenericClient,
    id: Uuid,
) -> Result<Option<WorkflowRun>, StoreError> {
    let sql = format!("SELECT {RUN_COLUMNS} FROM workflow_run WHERE id = $1");
    c.query_opt(sql.as_str(), &[&id])
        .await?
        .map(|r| run_from(&r))
        .transpose()
}

/// The row lock of every step that changes the run (`docs/p0/05` section 10). The caller reads the
/// state again under it.
pub async fn lock_workflow_run(tx: &Tx<'_>, id: Uuid) -> Result<Option<WorkflowRun>, StoreError> {
    let sql = format!("SELECT {RUN_COLUMNS} FROM workflow_run WHERE id = $1 FOR UPDATE");
    tx.query_opt(sql.as_str(), &[&id])
        .await?
        .map(|r| run_from(&r))
        .transpose()
}

/// The membership roles of the submitter of a run at each level of the chain of its project.
/// `None`: no row at that level (rows of sibling scopes are never read).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SubmitterScopeRoles {
    pub organization: Option<MemberRole>,
    pub workspace: Option<MemberRole>,
    pub project: Option<MemberRole>,
}

/// Validating (12B-26): locks the submitter and reads the roles on exactly this chain. The user row
/// is read `status = 'active' FOR SHARE` (the check of the status is inside the locking statement),
/// then the memberships of this organization, this workspace and this project `FOR SHARE OF m`. The
/// two modes conflict with a disable and with a change of a role (both are updates of the row), so
/// a change that commits first is seen, and one that waits for this transaction lands after it.
/// `None`: the user is not active (or does not exist). Lock order: the run, then the user, then the
/// memberships (`docs/p0/05` section 10); never an organization, workspace or project row. An
/// unknown role string is an `Err`, never a role.
pub async fn lock_run_submitter(
    tx: &Tx<'_>,
    user: Uuid,
    organization: Uuid,
    workspace: Uuid,
    project: Uuid,
) -> Result<Option<SubmitterScopeRoles>, StoreError> {
    if tx
        .query_opt(
            "SELECT 1 FROM app_user WHERE id = $1 AND status = 'active' FOR SHARE",
            &[&user],
        )
        .await?
        .is_none()
    {
        return Ok(None);
    }
    let rows = tx
        .query(
            "SELECT m.workspace_id, m.project_id, m.role FROM membership m
             WHERE m.user_id = $1 AND m.organization_id = $2
               AND ((m.workspace_id IS NULL AND m.project_id IS NULL)
                 OR (m.workspace_id = $3 AND m.project_id IS NULL)
                 OR (m.workspace_id = $3 AND m.project_id = $4))
             FOR SHARE OF m",
            &[&user, &organization, &workspace, &project],
        )
        .await?;
    let mut roles = SubmitterScopeRoles::default();
    for r in &rows {
        let (ws, pr): (Option<Uuid>, Option<Uuid>) = (r.try_get(0)?, r.try_get(1)?);
        let role: String = r.try_get(2)?;
        let role: MemberRole = role.parse().map_err(|_| bad("member role"))?;
        match (ws, pr) {
            (None, _) => roles.organization = Some(role),
            (Some(_), None) => roles.workspace = Some(role),
            (Some(_), Some(_)) => roles.project = Some(role),
        }
    }
    Ok(Some(roles))
}

/// What a step writes into a locked run. `started` and `ended` stamp the database clock.
pub struct RunUpdate<'a> {
    pub state: &'a str,
    pub sub_state: Option<&'a str>,
    pub failure: Option<&'a Value>,
    pub started: bool,
    pub ended: bool,
}

pub async fn update_workflow_run_state(
    tx: &Tx<'_>,
    id: Uuid,
    to: &RunUpdate<'_>,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE workflow_run
            SET state = $2, sub_state = $3, failure = COALESCE($4::jsonb, failure),
                started_at = CASE WHEN $5 THEN now() ELSE started_at END,
                ended_at = CASE WHEN $6 THEN now() ELSE ended_at END
          WHERE id = $1",
        &[
            &id,
            &to.state,
            &to.sub_state,
            &to.failure,
            &to.started,
            &to.ended,
        ],
    )
    .await?;
    Ok(())
}

// ---- tasks ----

const TASK_COLUMNS: &str = "id, run_id, organization_id, workspace_id, project_id, task_key, state,
     depends_on, agent_definition_id, idempotent, retry_policy, retry_counts, current_execution_id,
     result, failure, created_at, started_at, ended_at";

fn task_from(row: &tokio_postgres::Row) -> Result<WorkflowTask, StoreError> {
    let state: String = row.try_get(6)?;
    Ok(WorkflowTask {
        id: WorkflowTaskId::from_uuid(row.try_get(0)?),
        run_id: WorkflowRunId::from_uuid(row.try_get(1)?),
        organization_id: OrganizationId::from_uuid(row.try_get(2)?),
        workspace_id: WorkspaceId::from_uuid(row.try_get(3)?),
        project_id: ProjectId::from_uuid(row.try_get(4)?),
        task_key: row.try_get(5)?,
        state: state.parse().map_err(|_| bad("task state"))?,
        depends_on: row.try_get(7)?,
        agent_definition_id: AgentDefinitionId::from_uuid(row.try_get(8)?),
        idempotent: row.try_get(9)?,
        retry_policy: row.try_get(10)?,
        retry_counts: row.try_get(11)?,
        current_execution_id: row
            .try_get::<_, Option<Uuid>>(12)?
            .map(AgentExecutionId::from_uuid),
        result: row.try_get(13)?,
        failure: row.try_get(14)?,
        created_at: row.try_get(15)?,
        started_at: row.try_get(16)?,
        ended_at: row.try_get(17)?,
    })
}

pub struct NewWorkflowTask<'a> {
    pub id: Uuid,
    pub task_key: &'a str,
    pub depends_on: &'a [String],
    pub agent_definition_id: Uuid,
    pub idempotent: bool,
    /// The spec of the task merged with the defaults of `docs/p0/05` section 6.1.
    pub retry_policy: &'a Value,
}

/// Step T1 for every task of a run, in `pending`: one statement. The ids of the run come from the
/// locked run row, never from the caller.
pub async fn insert_workflow_tasks(
    tx: &Tx<'_>,
    run: &WorkflowRun,
    tasks: &[NewWorkflowTask<'_>],
) -> Result<(), StoreError> {
    let ids: Vec<Uuid> = tasks.iter().map(|t| t.id).collect();
    let keys: Vec<&str> = tasks.iter().map(|t| t.task_key).collect();
    // `unnest` cannot take a list of lists of different lengths: each `depends_on` is a JSON array.
    let depends: Vec<Value> = tasks
        .iter()
        .map(|t| Value::from(t.depends_on.to_vec()))
        .collect();
    let agents: Vec<Uuid> = tasks.iter().map(|t| t.agent_definition_id).collect();
    let idempotent: Vec<bool> = tasks.iter().map(|t| t.idempotent).collect();
    let policies: Vec<&Value> = tasks.iter().map(|t| t.retry_policy).collect();
    tx.execute(
        "INSERT INTO workflow_task (id, run_id, organization_id, workspace_id, project_id, task_key,
                state, depends_on, agent_definition_id, idempotent, retry_policy)
         SELECT t.id, $1, $2, $3, $4, t.task_key, 'pending',
                ARRAY(SELECT jsonb_array_elements_text(t.depends_on)), t.agent_definition_id,
                t.idempotent, t.retry_policy
           FROM unnest($5::uuid[], $6::text[], $7::jsonb[], $8::uuid[], $9::bool[], $10::jsonb[])
                AS t (id, task_key, depends_on, agent_definition_id, idempotent, retry_policy)",
        &[
            &run.id.as_uuid(),
            &run.organization_id.as_uuid(),
            &run.workspace_id.as_uuid(),
            &run.project_id.as_uuid(),
            &ids,
            &keys,
            &depends,
            &agents,
            &idempotent,
            &policies,
        ],
    )
    .await?;
    Ok(())
}

/// Step T2 for the tasks that start: `running`, with their execution, stamped with the database
/// clock. `started` is `(task id, execution id)`. A task that is not `pending` any more is not
/// touched, and the count tells the caller.
pub async fn update_workflow_tasks_running(
    tx: &Tx<'_>,
    started: &[(Uuid, Uuid)],
) -> Result<u64, StoreError> {
    let tasks: Vec<Uuid> = started.iter().map(|s| s.0).collect();
    let executions: Vec<Uuid> = started.iter().map(|s| s.1).collect();
    Ok(tx
        .execute(
            "UPDATE workflow_task t SET state = 'running', current_execution_id = s.execution,
                    started_at = now()
               FROM unnest($1::uuid[], $2::uuid[]) AS s (task, execution)
              WHERE t.id = s.task AND t.state = 'pending'",
            &[&tasks, &executions],
        )
        .await?)
}

/// The tasks of a run in the order they were made (their ids ascend in the order of the
/// definition). The filter on `run_id` uses the index of `UNIQUE (run_id, task_key)`; a run has few
/// tasks, so the sort on `id` is small.
pub async fn list_workflow_tasks(
    c: &impl GenericClient,
    run: Uuid,
) -> Result<Vec<WorkflowTask>, StoreError> {
    let sql = format!("SELECT {TASK_COLUMNS} FROM workflow_task WHERE run_id = $1 ORDER BY id");
    c.query(sql.as_str(), &[&run])
        .await?
        .iter()
        .map(task_from)
        .collect()
}
