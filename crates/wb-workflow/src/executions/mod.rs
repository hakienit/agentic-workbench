//! Step E2: the execution and its frozen policy snapshot, written in the transaction of the step
//! (docs/specs/WB-011-tasks.md 2.6, 2.8; ADR-0035 point 3). The only caller of the writers of
//! `wb_store::executions` (CI-03). The snapshot is computed by `wb-server::policy`; this module
//! never builds or changes a field of it (ADR-0035 point 4): it checks it and writes it.

use serde_json::{Map, Value};
use wb_domain::adapter::{AgentDefinitionSpec, AgentExecutionInput};
use wb_domain::entity::{AgentDefinition, WorkflowRun};
use wb_domain::ids::{AgentExecutionId, ExecutionPolicySnapshotId, UserId, WorkflowTaskId};
use wb_domain::policy::PolicySnapshot;
use wb_domain::state::AgentExecutionState;
use wb_store::db::Tx;

use crate::backend::WorkflowError;
use crate::freeze::ProjectFn;
use crate::native::Error;

/// Everything E2 needs for one task that starts.
#[derive(Debug)]
pub struct Frozen<'a> {
    pub task_id: WorkflowTaskId,
    pub execution_id: AgentExecutionId,
    pub snapshot_id: ExecutionPolicySnapshotId,
    pub snapshot: &'a PolicySnapshot,
    pub agent: &'a AgentDefinition,
    /// `timeoutMs` of the task as the spec sets it; `None`: the task sets none.
    pub task_timeout_ms: Option<u64>,
}

fn refused(what: &'static str) -> Error {
    Error::Workflow(WorkflowError::Internal(what))
}

/// ADR-0035 point 3: the snapshot is valid, its hash is its content, and the ids and the submitter
/// are the ones that this step asked for. Otherwise the step fails and nothing is stored.
fn check(frozen: &Frozen<'_>, submitter: UserId) -> Result<(), Error> {
    let s = frozen.snapshot;
    if s.validate().is_err() {
        return Err(refused("the policy snapshot does not validate"));
    }
    if !s.hash_matches() {
        return Err(refused(
            "the hash of the policy snapshot is not its content",
        ));
    }
    if s.id != frozen.snapshot_id
        || s.agent_execution_id != frozen.execution_id
        || s.submitter_user_id != submitter
    {
        return Err(refused(
            "the policy snapshot is not the one that was asked for",
        ));
    }
    Ok(())
}

/// `AgentExecutionInput` at E2: attempt 0, fence 0, no workspace path yet, the projection of the
/// snapshot, the prompt template unchanged, and the inputs of the run as `context` (data, never
/// instructions: nothing is put into the prompt text).
///
/// `timeoutMs` is the smaller of the value of the task and the wall clock of the snapshot, and the
/// wall clock when the task sets none: the worker refuses an input above its limit.
fn input_of(
    frozen: &Frozen<'_>,
    run_inputs: &Value,
    project: ProjectFn,
) -> Result<AgentExecutionInput, Error> {
    let Value::Object(context) = run_inputs else {
        return Err(refused("the inputs of the run are not an object"));
    };
    let s = frozen.snapshot;
    let wall_clock_ms = s.limits.wall_clock_seconds.saturating_mul(1000);
    let (tools, permissions) = project(s);
    Ok(AgentExecutionInput {
        execution_id: frozen.execution_id,
        task_id: frozen.task_id,
        agent_definition_id: frozen.agent.id,
        prompt: frozen.agent.prompt_template.clone(),
        context: context.clone(),
        tools,
        permissions,
        timeout_ms: frozen
            .task_timeout_ms
            .map_or(wall_clock_ms, |t| t.min(wall_clock_ms)),
        attempt: 0,
        fence: 0,
        policy_snapshot_id: frozen.snapshot_id,
        workspace_path: String::new(),
        credential_mode: s.credential.mode,
        agent_definition: AgentDefinitionSpec {
            version: frozen.agent.version,
            framework_id: frozen.agent.framework_id.clone(),
            model: frozen.agent.model.clone(),
            system_prompt: None,
            max_turns: None,
            output_schema: frozen.agent.output_schema.clone(),
            subagents: Vec::new(),
            framework_options: Map::new(),
        },
    })
}

/// E1 and E2 for each of `items`: the snapshots first, then the executions in `state` (`queued`,
/// from the plan of the orchestrator), in the transaction of the step. The ids of the run come from
/// the locked row; the submitter is `workflow_run.submitted_by`, never the caller of the request.
pub async fn insert_queued(
    tx: &Tx<'_>,
    run: &WorkflowRun,
    items: &[Frozen<'_>],
    state: AgentExecutionState,
    project: ProjectFn,
) -> Result<(), Error> {
    let mut contents = Vec::with_capacity(items.len());
    let mut inputs = Vec::with_capacity(items.len());
    for item in items {
        check(item, run.submitted_by)?;
        contents
            .push(serde_json::to_value(item.snapshot).map_err(|_| refused("the policy snapshot"))?);
        inputs.push(
            serde_json::to_value(input_of(item, &run.inputs, project)?)
                .map_err(|_| refused("the execution input"))?,
        );
    }
    let hashes: Vec<String> = items
        .iter()
        .map(|i| {
            i.snapshot
                .hash
                .strip_prefix("sha256:")
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    let snapshots: Vec<wb_store::executions::NewPolicySnapshot<'_>> = items
        .iter()
        .zip(&contents)
        .zip(&hashes)
        .map(|((item, content), hash)| {
            Ok(wb_store::executions::NewPolicySnapshot {
                id: item.snapshot_id.as_uuid(),
                organization_id: run.organization_id.as_uuid(),
                project_id: run.project_id.as_uuid(),
                schema_version: i32::try_from(item.snapshot.schema_version)
                    .map_err(|_| refused("the policy schema version"))?,
                content,
                content_sha256: hash,
                isolation: item.snapshot.isolation.as_str(),
                credential_mode: item.snapshot.credential.mode.as_str(),
            })
        })
        .collect::<Result<_, Error>>()?;
    let executions: Vec<wb_store::executions::NewExecution<'_>> = items
        .iter()
        .zip(&inputs)
        .map(|(item, input)| wb_store::executions::NewExecution {
            id: item.execution_id.as_uuid(),
            task_id: item.task_id.as_uuid(),
            run_id: run.id.as_uuid(),
            organization_id: run.organization_id.as_uuid(),
            workspace_id: run.workspace_id.as_uuid(),
            project_id: run.project_id.as_uuid(),
            agent_definition_id: item.agent.id.as_uuid(),
            framework_id: item.agent.framework_id.as_str(),
            state: state.as_str(),
            policy_snapshot_id: item.snapshot_id.as_uuid(),
            credential_mode: item.snapshot.credential.mode.as_str(),
            input,
        })
        .collect();
    wb_store::executions::insert_execution_policy_snapshots(tx, &snapshots).await?;
    wb_store::executions::insert_agent_executions(tx, &executions).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use uuid::Uuid;
    use wb_domain::policy::{PolicySnapshot, SCHEMA_VERSION};
    use wb_domain::values::AgentFrameworkId;

    fn uid(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    /// A snapshot as `freeze` would make it, written by hand: this crate cannot call the real one.
    fn snapshot(wall_clock_seconds: u64) -> PolicySnapshot {
        let json = json!({
            "schemaVersion": SCHEMA_VERSION,
            "id": uid(1).to_string(),
            "agentExecutionId": uid(2).to_string(),
            "createdAt": "2026-12-26T10:00:00.000000Z",
            "hash": format!("sha256:{}", "0".repeat(64)),
            "sources": [],
            "submitterUserId": uid(3).to_string(),
            "isolation": "container",
            "credential": {"mode": "api-key", "provider": "anthropic", "secretRef": uid(9).to_string()},
            "filesystem": {"workspace": "rw", "readOnly": [], "deny": [], "repoAgentConfig": "ignore"},
            "network": {"allow": [], "allowIpLiterals": false, "allowPrivateRanges": false,
                        "allowPlainHttp": false},
            "shell": {"mode": "deny", "allow": [], "approvalTimeoutSeconds": 900},
            "tools": {"allow": ["fs.read"], "deny": [], "mcpServers": []},
            "secrets": [],
            "subagents": {"allowed": false, "maxDepth": 1},
            "limits": {
                "wallClockSeconds": wall_clock_seconds, "toolCallTimeoutSeconds": 60,
                "memoryMb": 1024, "maxProcesses": 64, "cpuCores": 2, "maxFileBytes": 1048576,
                "maxEventBytes": 65536, "maxEvents": 10000, "maxArtifactBytes": 1048576,
                "maxPolicyDenials": 20
            },
        });
        serde_json::from_value::<PolicySnapshot>(json)
            .expect("a snapshot of the documented shape")
            .sealed()
    }

    fn agent() -> AgentDefinition {
        AgentDefinition {
            id: wb_domain::ids::AgentDefinitionId::from_uuid(uid(8)),
            organization_id: wb_domain::ids::OrganizationId::from_uuid(uid(4)),
            workspace_id: None,
            project_id: None,
            name: "a".into(),
            version: 2,
            framework_id: AgentFrameworkId::parse("custom").unwrap(),
            prompt_template: "Analyse {{x}}".into(),
            tools: json!(["fs.read"]),
            output_schema: Some(json!({"type": "object"})),
            default_policy: None,
            model: Some("m".into()),
            created_by: UserId::from_uuid(uid(3)),
            created_at: time::OffsetDateTime::UNIX_EPOCH,
            archived_at: None,
        }
    }

    fn project(
        _: &PolicySnapshot,
    ) -> (
        Vec<wb_domain::adapter::ToolDefinition>,
        Vec<wb_domain::adapter::Permission>,
    ) {
        (Vec::new(), Vec::new())
    }

    fn frozen<'a>(s: &'a PolicySnapshot, a: &'a AgentDefinition, t: Option<u64>) -> Frozen<'a> {
        Frozen {
            task_id: WorkflowTaskId::from_uuid(uid(7)),
            execution_id: AgentExecutionId::from_uuid(uid(2)),
            snapshot_id: ExecutionPolicySnapshotId::from_uuid(uid(1)),
            snapshot: s,
            agent: a,
            task_timeout_ms: t,
        }
    }

    #[test]
    fn timeout_is_the_smaller_of_the_task_and_the_wall_clock_and_the_wall_clock_when_unset() {
        let (s, a) = (snapshot(600), agent());
        let timeout = |t| {
            input_of(&frozen(&s, &a, t), &json!({}), project)
                .unwrap()
                .timeout_ms
        };
        assert_eq!(timeout(None), 600_000);
        assert_eq!(timeout(Some(1_000)), 1_000);
        assert_eq!(timeout(Some(600_000)), 600_000);
        // Above the wall clock: never above the limit that the worker enforces.
        assert_eq!(timeout(Some(3_600_000)), 600_000);
        assert_eq!(timeout(Some(u64::MAX)), 600_000);
    }

    #[test]
    fn the_input_holds_the_template_the_inputs_as_context_and_a_closed_start() {
        let (s, a) = (snapshot(600), agent());
        let input = input_of(
            &frozen(&s, &a, None),
            &json!({"repo": "r", "n": 1}),
            project,
        )
        .unwrap();
        assert_eq!(input.prompt, "Analyse {{x}}");
        assert_eq!(input.context["repo"], "r");
        assert_eq!((input.attempt, input.fence), (0, 0));
        assert_eq!(input.workspace_path, "");
        assert_eq!(input.policy_snapshot_id, s.id);
        assert_eq!(input.agent_definition.version, 2);
        assert!(input_of(&frozen(&s, &a, None), &json!([1]), project).is_err());
    }

    #[test]
    fn a_snapshot_that_is_not_the_one_asked_for_is_refused() {
        let (s, a) = (snapshot(600), agent());
        let submitter = UserId::from_uuid(uid(3));
        assert!(check(&frozen(&s, &a, None), submitter).is_ok());
        // Another submitter: the takeover case. The snapshot says user 3, the run says user 5.
        assert!(check(&frozen(&s, &a, None), UserId::from_uuid(uid(5))).is_err());
        let mut f = frozen(&s, &a, None);
        f.execution_id = AgentExecutionId::from_uuid(uid(99));
        assert!(check(&f, submitter).is_err());
        let mut f = frozen(&s, &a, None);
        f.snapshot_id = ExecutionPolicySnapshotId::from_uuid(uid(99));
        assert!(check(&f, submitter).is_err());
        // A hash that is not the content.
        let mut tampered = s.clone();
        tampered.limits.memory_mb += 1;
        assert!(check(&frozen(&tampered, &a, None), submitter).is_err());
    }
}
