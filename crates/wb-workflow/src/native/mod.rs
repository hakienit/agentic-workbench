//! The native backend on Postgres (ADR-0004, docs/p0/05 section 10, docs/specs/WB-011-tasks.md 2.2
//! and 2.6). One step is one transaction: lock the run, read its state again, decide with the pure
//! functions of `orchestrator`, write the rows, then the events of the step on the run stream, then
//! the audit record (the last lock of `docs/p0/05` section 10).
//!
//! The steps of a submit:
//!
//! | Transaction | Steps |
//! |---|---|
//! | 1 | R1, the run stream, audit `run.submitted` (only when this request made the row) |
//! | 2 | R2 |
//! | 3 | R3 and R5 together, T1, T2 with E1 and E2, R6; or R4 when a check fails |
//!
//! Every later step reads `workflow_run.submitted_by` and never the caller of the request that
//! drives it: another user may send the same key and body again and take on a run that a crash left
//! in `created` or `validating`, and the run stays the first user's.
//!
//! The clock is the database clock (`get_step_clock`); ids are minted by the store. This crate
//! takes neither from the machine (CI-07, `clippy.toml`).

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;

use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;
use wb_domain::entity::{ActorType, AuditOutcome, WorkflowDefinition, WorkflowRun};
use wb_domain::error::ErrorCode;
use wb_domain::event::{
    Actor, ActorKind, EventEnvelope, EventPayload, EventSource, PlatformEvent, SourceType,
    StreamKind, TaskCreatedPayload, WorkflowRunStateChangedPayload,
    WorkflowTaskStateChangedPayload,
};
use wb_domain::ids::{
    AgentDefinitionId, AgentExecutionId, EventId, ExecutionPolicySnapshotId, SecretRefId, StreamId,
    WorkflowRunId, WorkflowTaskId,
};
use wb_domain::policy::{PolicySnapshot, Provider, Timestamp};
use wb_domain::state::WorkflowRunState;
use wb_domain::state::run::{self, RunGuard, RunTrigger};
use wb_store::audit::NewAudit;
use wb_store::db::{Tx, begin, commit};
use wb_store::{Db, StoreError};

use crate::backend::{ExecutionView, RunView, SubmitRun, TaskView, WorkflowBackend, WorkflowError};
use crate::definition::{self, DefinitionError, Spec};
use crate::executions::{self, Frozen};
use crate::freeze::{
    AgentInput, EncodeFn, FreezeFn, FreezeInput, MaySubmitFn, ProjectFn, SubmitterRoles, TaskInput,
    ValidationFailure,
};
use crate::orchestrator::{self, PlanError, Step, TaskNode};

/// A failure of an operation of the native backend.
#[derive(Debug)]
pub enum Error {
    Workflow(WorkflowError),
    Store(StoreError),
}

impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self {
        Error::Store(e)
    }
}

impl From<WorkflowError> for Error {
    fn from(e: WorkflowError) -> Self {
        Error::Workflow(e)
    }
}

fn internal(what: &'static str) -> Error {
    Error::Workflow(WorkflowError::Internal(what))
}

impl From<PlanError> for Error {
    fn from(e: PlanError) -> Self {
        internal(match e {
            PlanError::NoRootTask => "the plan found no task without a dependency",
            PlanError::Refused(_) => "a state table refused a step of the plan",
        })
    }
}

/// What the creation of a definition needs. The scope ids come from the stored project that the
/// guard resolved; `spec` is the SERIALIZED typed value of the request, never its text.
#[derive(Debug, Clone)]
pub struct NewDefinition<'a> {
    pub organization_id: Uuid,
    pub workspace_id: Uuid,
    pub project_id: Uuid,
    pub name: &'a str,
    pub spec: &'a Value,
    pub created_by: Uuid,
    pub client_ip: Option<IpAddr>,
    pub request_id: Option<Uuid>,
}

pub struct NativeBackend {
    db: Arc<Db>,
    freeze: FreezeFn,
    project: ProjectFn,
    encode: EncodeFn,
    /// Whether the roles of the submitter hold `run.submit` (12B-26). Required: no default.
    may_submit: MaySubmitFn,
    /// `WB_API_KEY_RELAY_VERIFIED`: off, `api-key` is off for every submitter.
    api_key_relay_verified: bool,
}

impl NativeBackend {
    /// `freeze`, `project`, `encode` and `may_submit` are the functions that `wb-server` gives
    /// (ADR-0035). `may_submit` has no default: a backend without it cannot be built.
    pub fn new(
        db: Arc<Db>,
        freeze: FreezeFn,
        project: ProjectFn,
        encode: EncodeFn,
        may_submit: MaySubmitFn,
        api_key_relay_verified: bool,
    ) -> Self {
        Self {
            db,
            freeze,
            project,
            encode,
            may_submit,
            api_key_relay_verified,
        }
    }

    /// The creation of a definition (docs/specs/WB-011-tasks.md 2.2): the rules of 422 that need no
    /// database again (the one place that stores a spec), then every agent in this project, then
    /// the version, the row and the audit record `workflow_definition.created` in one transaction.
    pub async fn create_definition(
        &self,
        new: &NewDefinition<'_>,
    ) -> Result<WorkflowDefinition, Error> {
        let spec = Spec::parse(new.spec).map_err(WorkflowError::Definition)?;
        definition::check(&spec).map_err(WorkflowError::Definition)?;
        // What is stored is the serialized typed value, never the value that came in (serde reads a
        // JSON array as a struct, so the input can say what the typed value does not).
        let stored = serde_json::to_value(&spec).map_err(|_| internal("the typed spec"))?;
        let mut conn = self.db.client().await?;
        let ids: Vec<Uuid> = spec.agent_ids().iter().map(|a| a.as_uuid()).collect();
        let found = wb_store::workflow::list_project_agents(&conn, new.project_id, &ids).await?;
        // An agent of another project and one that does not exist: the same answer.
        if let Some((i, _)) = spec
            .tasks
            .iter()
            .enumerate()
            .find(|(_, t)| !found.iter().any(|a| a.agent.id == t.agent_definition_id))
        {
            return Err(WorkflowError::Definition(DefinitionError {
                field: format!("spec.tasks[{i}].agentDefinitionId"),
                message: "names an agent that is not in this project",
            })
            .into());
        }
        let tx = begin(&mut conn).await?;
        let row = wb_store::workflow::insert_workflow_definition(
            &tx,
            &wb_store::workflow::NewWorkflowDefinition {
                organization_id: new.organization_id,
                workspace_id: new.workspace_id,
                project_id: new.project_id,
                name: new.name,
                spec: &stored,
                created_by: new.created_by,
            },
        )
        .await
        .map_err(|e| match e {
            StoreError::UniqueViolation { constraint }
                if constraint == wb_store::workflow::DEFINITION_VERSION_CONSTRAINT =>
            {
                Error::Workflow(WorkflowError::ConcurrentChange)
            }
            other => other.into(),
        })?;
        // Name, version and project only: no spec (docs/p0/08 section 12).
        wb_store::audit::append(
            &tx,
            &NewAudit {
                organization_id: Some(new.organization_id),
                actor_type: ActorType::User,
                actor_id: Some(new.created_by),
                action: "workflow_definition.created",
                target_type: "workflow_definition",
                target_id: Some(row.id.to_string()),
                outcome: AuditOutcome::Success,
                correlation_id: new.request_id,
                details: json!({
                    "name": row.name,
                    "version": row.version,
                    "projectId": new.project_id.to_string(),
                }),
                client_ip: new.client_ip,
            },
        )
        .await?;
        commit(tx).await?;
        Ok(row)
    }

    // ---- events ----

    /// Appends `pending` to the run stream, in order, as the events of one step. The stream row is
    /// locked here, after every other row of the step (the lock order of `docs/p0/05` section 10).
    /// `PlatformEvent::new` of `wb-domain` checks each event against the rules of `docs/p0/06`.
    async fn append_events(
        &self,
        tx: &Tx<'_>,
        run: &WorkflowRun,
        now: OffsetDateTime,
        pending: Vec<Pending>,
    ) -> Result<(), Error> {
        let Some(count) = i64::try_from(pending.len()).ok().filter(|n| *n > 0) else {
            return Ok(());
        };
        let first = wb_store::events::update_stream_last_seq_by(tx, run.id.as_uuid(), count)
            .await?
            .ok_or_else(|| internal("the run has no event stream"))?;
        let mut rows = Vec::with_capacity(pending.len());
        for (offset, p) in pending.into_iter().enumerate() {
            let seq = first + i64::try_from(offset).map_err(|_| internal("event count"))?;
            let envelope = EventEnvelope {
                event_id: EventId::from_uuid(p.id),
                event_type: p.payload.event_type(),
                schema_version: 1,
                organization_id: run.organization_id,
                workspace_id: Some(run.workspace_id),
                project_id: Some(run.project_id),
                workflow_run_id: Some(run.id),
                task_id: p.task,
                execution_id: p.execution,
                node_id: None,
                worker_id: None,
                stream_id: StreamId::from_uuid(run.id.as_uuid()),
                sequence: u64::try_from(seq).map_err(|_| internal("event sequence"))?,
                // No execution has run yet: fence 0, on the events that name one (06 section 2.1).
                fence: p.execution.map(|_| 0),
                occurred_at: now,
                recorded_at: None,
                source: EventSource {
                    kind: SourceType::Platform,
                    id: "wb-server".to_owned(),
                },
                correlation_id: run.id.as_uuid(),
                causation_id: None,
            };
            let event = PlatformEvent::new(envelope, p.payload, StreamKind::Run)
                .map_err(|_| internal("an event of the run is refused by the domain rules"))?;
            rows.push((
                seq,
                event.envelope().clone(),
                (self.encode)(event.payload()),
            ));
        }
        let new: Vec<wb_store::events::NewRunEvent<'_>> = rows
            .iter()
            .map(|(seq, env, payload)| wb_store::events::NewRunEvent {
                seq: *seq,
                event_id: env.event_id.as_uuid(),
                event_type: env.event_type.as_str(),
                schema_version: 1,
                task_id: env.task_id.map(|t| t.as_uuid()),
                execution_id: env.execution_id.map(|e| e.as_uuid()),
                fence: env.fence.and_then(|f| i64::try_from(f).ok()),
                occurred_at: now,
                payload,
            })
            .collect();
        let ctx = wb_store::events::RunStreamContext {
            run_id: run.id.as_uuid(),
            organization_id: run.organization_id.as_uuid(),
            workspace_id: run.workspace_id.as_uuid(),
            project_id: run.project_id.as_uuid(),
        };
        wb_store::events::insert_run_events(tx, &ctx, &new).await?;
        Ok(())
    }

    // ---- transaction 1 ----

    /// R1. The run that this request made, or the run that holds the key with the same body.
    async fn first_step(&self, req: &SubmitRun) -> Result<WorkflowRun, Error> {
        let mut conn = self.db.client().await?;
        let tx = begin(&mut conn).await?;
        let (now, ids) = wb_store::workflow::get_step_clock(&tx, 2).await?;
        let [run_id, event_id] = ids[..] else {
            return Err(internal("the store gave too few ids"));
        };
        let new = wb_store::workflow::NewWorkflowRun {
            id: run_id,
            project_id: req.project_id,
            workflow_definition_id: req.workflow_definition_id,
            inputs: &req.inputs,
            submitted_by: req.submitter,
            idempotency_key: &req.idempotency_key,
        };
        let Some(run) = wb_store::workflow::insert_workflow_run(&tx, &new).await? else {
            // The key is used, or the definition is not in the project. Nothing was written.
            return match wb_store::workflow::get_workflow_run_by_key(
                &tx,
                req.project_id,
                &req.idempotency_key,
                req.workflow_definition_id,
                &req.inputs,
            )
            .await?
            {
                Some((run, true)) => Ok(run),
                Some((_, false)) => Err(WorkflowError::KeyReused.into()),
                None => Err(WorkflowError::DefinitionNotFound.into()),
            };
        };
        // The caller was checked by the guard (`submit_permitted`), and the key was unused.
        let step = run::transition(
            None,
            RunTrigger::Submit,
            &RunGuard {
                submit_permitted: true,
                idempotency_key_unused: true,
                ..RunGuard::default()
            },
        )
        .map_err(|_| internal("R1 was refused"))?;
        wb_store::events::insert_run_stream(&tx, run_id, run.organization_id.as_uuid()).await?;
        let created = Pending {
            id: event_id,
            task: None,
            execution: None,
            payload: run_changed(&run, None, step.to, None, step.row),
        };
        self.append_events(&tx, &run, now, vec![created]).await?;
        // The audit lock is the last one of the transaction. No input: it may hold anything.
        wb_store::audit::append(
            &tx,
            &NewAudit {
                organization_id: Some(run.organization_id.as_uuid()),
                actor_type: ActorType::User,
                actor_id: Some(req.submitter),
                action: "run.submitted",
                target_type: "workflow_run",
                target_id: Some(run_id.to_string()),
                outcome: AuditOutcome::Success,
                correlation_id: Some(run_id),
                details: json!({
                    "workflowDefinitionId": req.workflow_definition_id.to_string(),
                    "projectId": req.project_id.to_string(),
                    "requestId": req.request_id.map(|r| r.to_string()),
                }),
                client_ip: req.client_ip,
            },
        )
        .await?;
        commit(tx).await?;
        Ok(run)
    }

    // ---- transaction 2 ----

    /// R2, if the run is still in `created` and has no cancel flag.
    async fn validating_step(&self, run_id: Uuid) -> Result<(), Error> {
        let mut conn = self.db.client().await?;
        let tx = begin(&mut conn).await?;
        let run = wb_store::workflow::lock_workflow_run(&tx, run_id)
            .await?
            .ok_or_else(|| internal("the run is gone"))?;
        let Some(Step::Run { to, row, .. }) =
            orchestrator::begin_validation(run.state, run.cancel_requested_at.is_some())
        else {
            return Ok(());
        };
        let (now, ids) = wb_store::workflow::get_step_clock(&tx, 1).await?;
        wb_store::workflow::update_workflow_run_state(
            &tx,
            run_id,
            &wb_store::workflow::RunUpdate {
                state: to.as_str(),
                sub_state: None,
                failure: None,
                started: false,
                ended: false,
            },
        )
        .await?;
        let event = Pending {
            id: *ids.first().ok_or_else(|| internal("no id"))?,
            task: None,
            execution: None,
            payload: run_changed(&run, Some(run.state), to, None, row),
        };
        self.append_events(&tx, &run, now, vec![event]).await?;
        commit(tx).await?;
        Ok(())
    }

    // ---- transaction 3 ----

    /// R3 and R5 with the tasks, or R4. Every check and every `freeze` runs before the first write,
    /// so a run with a bad second task stores no execution.
    async fn start_step(&self, run_id: Uuid) -> Result<(), Error> {
        let mut conn = self.db.client().await?;
        let tx = begin(&mut conn).await?;
        let run = wb_store::workflow::lock_workflow_run(&tx, run_id)
            .await?
            .ok_or_else(|| internal("the run is gone"))?;
        if run.state != WorkflowRunState::Validating {
            // Another request took the step.
            return Ok(());
        }
        let (clock, checked) = self.check_run(&tx, &run).await?;
        match checked {
            Checked::Fail(failure) => self.fail_run(&tx, &run, &clock, &failure).await?,
            Checked::Pass(prepared) => self.start_run(&tx, &run, &clock, *prepared).await?,
        }
        commit(tx).await?;
        Ok(())
    }

    /// Everything that Validating reads (docs/p0/05 section 2.1) and `freeze` for every task.
    /// A fault of the data is `Checked::Fail`; a failing store is an `Err`. The submitter comes
    /// first, under the lock of the run and before the definition is read (12B-26): a lock error or
    /// a lock timeout is an `Err`, so the transaction rolls back and the run stays in `validating`.
    async fn check_run(&self, tx: &Tx<'_>, run: &WorkflowRun) -> Result<(Clock, Checked), Error> {
        let roles = wb_store::workflow::lock_run_submitter(
            tx,
            run.submitted_by.as_uuid(),
            run.organization_id.as_uuid(),
            run.workspace_id.as_uuid(),
            run.project_id.as_uuid(),
        )
        .await?;
        let allowed = roles.is_some_and(|r| {
            (self.may_submit)(&SubmitterRoles {
                organization: r.organization,
                workspace: r.workspace,
                project: r.project,
            })
        });
        if !allowed {
            // One text for a disabled user, no membership and a role without `run.submit`: it
            // names no user, no role and no cause.
            let (now, ids) = wb_store::workflow::get_step_clock(tx, 1).await?;
            let clock = Clock { now, ids, tasks: 0 };
            let failure = ValidationFailure::new(ErrorCode::ValidationSubmitter, SUBMITTER_TEXT);
            return Ok((clock, Checked::Fail(failure)));
        }
        let fail = |text: String| {
            Checked::Fail(ValidationFailure::new(
                ErrorCode::ValidationDefinition,
                text,
            ))
        };
        let definition =
            wb_store::workflow::get_workflow_definition(tx, run.workflow_definition_id.as_uuid())
                .await?;
        let spec = match definition {
            None => Err("the definition cannot be read".to_owned()),
            Some(d) => Spec::parse(&d.spec)
                .and_then(|s| definition::check(&s).map(|()| s))
                .map_err(|e| format!("the definition is not valid at {}", e.field)),
        };
        let tasks = spec.as_ref().map_or(0, |s| s.tasks.len());
        // Ids: a task, an execution and a snapshot per task, then the events (at most 3 + 3 per task).
        let (now, ids) = wb_store::workflow::get_step_clock(tx, 6 * tasks + 4).await?;
        let clock = Clock { now, ids, tasks };
        let spec = match spec {
            Ok(spec) => spec,
            Err(text) => return Ok((clock, fail(text))),
        };

        let agent_ids: Vec<Uuid> = spec.agent_ids().iter().map(|a| a.as_uuid()).collect();
        let agents: BTreeMap<AgentDefinitionId, wb_store::workflow::ProjectAgent> =
            wb_store::workflow::list_project_agents(tx, run.project_id.as_uuid(), &agent_ids)
                .await?
                .into_iter()
                .map(|a| (a.agent.id, a))
                .collect();
        let tiers = wb_store::workflow::get_tier_policies(
            tx,
            run.organization_id.as_uuid(),
            run.workspace_id.as_uuid(),
            run.project_id.as_uuid(),
        )
        .await?;
        // At most one enabled key per provider, the oldest: the choice never depends on row order.
        let provider_keys: Vec<(Provider, SecretRefId)> =
            wb_store::workflow::list_installation_model_keys(tx)
                .await?
                .into_iter()
                .filter_map(|(provider, id)| {
                    Some((provider.parse().ok()?, SecretRefId::from_uuid(id)))
                })
                .collect();
        let created = Timestamp::new(now).map_err(|_| internal("the database clock"))?;
        let to_text = |v: &Option<Value>| v.as_ref().map(Value::to_string);

        let mut snapshots = Vec::with_capacity(spec.tasks.len());
        for (i, task) in spec.tasks.iter().enumerate() {
            let Some(agent) = agents.get(&task.agent_definition_id) else {
                return Ok((
                    clock,
                    fail(format!("the agent of task {i} is not in the project")),
                ));
            };
            let Ok(tools) = serde_json::from_value::<Vec<String>>(agent.agent.tools.clone()) else {
                return Ok((
                    clock,
                    fail(format!("the tools of the agent of task {i} do not read")),
                ));
            };
            let input = FreezeInput {
                snapshot_id: clock.snapshot_id(i),
                execution_id: clock.execution_id(i),
                now: created,
                // The submitter of the run, never the caller of this request (ADR-0035 point 3).
                submitter: run.submitted_by,
                organization_id: run.organization_id,
                workspace_id: run.workspace_id,
                project_id: run.project_id,
                task_id: clock.task_id(i),
                organization_policy: to_text(&tiers.organization),
                workspace_policy: to_text(&tiers.workspace),
                project_policy: to_text(&tiers.project),
                agent: AgentInput {
                    id: agent.agent.id,
                    version: agent.agent.version,
                    tools,
                    policy: to_text(&agent.agent.default_policy),
                    adapter_impl: agent.adapter_impl,
                    framework_enabled: agent.framework_enabled,
                },
                // What the spec sets, as set: no default goes into the freeze (a value that nobody
                // set is not compared with a ceiling).
                task: TaskInput {
                    timeout_ms: task.timeout_ms,
                    approval_timeout_ms: task.approval.as_ref().and_then(|a| a.timeout_ms),
                },
                provider_keys: provider_keys.clone(),
                api_key_relay_verified: self.api_key_relay_verified,
            };
            match (self.freeze)(&input) {
                Ok(snapshot) => snapshots.push(snapshot),
                Err(failure) => return Ok((clock, Checked::Fail(failure))),
            }
        }
        Ok((
            clock,
            Checked::Pass(Box::new(Prepared {
                spec,
                agents,
                snapshots,
            })),
        ))
    }

    /// R4: the one event of a failed validation, and the `failure` of the run.
    async fn fail_run(
        &self,
        tx: &Tx<'_>,
        run: &WorkflowRun,
        clock: &Clock,
        failure: &ValidationFailure,
    ) -> Result<(), Error> {
        let Step::Run { from, to, .. } = orchestrator::fail_validation()? else {
            return Err(internal("R4 is a run step"));
        };
        let body = json!({
            "code": failure.code.as_str(),
            "class": failure.code.retry_class().as_str(),
            "message": failure.text,
        });
        wb_store::workflow::update_workflow_run_state(
            tx,
            run.id.as_uuid(),
            &wb_store::workflow::RunUpdate {
                state: to.as_str(),
                sub_state: None,
                failure: Some(&body),
                started: false,
                ended: true,
            },
        )
        .await?;
        let event = Pending {
            id: clock.event_id(0)?,
            task: None,
            execution: None,
            // The reason of R4 is the code: it is what a reader of the stream looks for.
            payload: run_changed(run, from, to, None, failure.code.as_str()),
        };
        self.append_events(tx, run, clock.now, vec![event]).await
    }

    /// R3, R5, T1, T2 with E1 and E2, R6: rows in lock order (run, tasks, executions), then the
    /// events in the order of the table of `docs/p0/05` section 12.1.
    async fn start_run(
        &self,
        tx: &Tx<'_>,
        run: &WorkflowRun,
        clock: &Clock,
        prepared: Prepared,
    ) -> Result<(), Error> {
        let Prepared {
            spec,
            agents,
            snapshots,
        } = prepared;
        let nodes: Vec<TaskNode<'_>> = spec
            .tasks
            .iter()
            .map(|t| TaskNode {
                key: &t.task_key,
                depends_on: &t.depends_on,
            })
            .collect();
        let plan = orchestrator::plan_start(&nodes)?;

        // Rows. The run is locked; the new rows have nobody else to wait for.
        wb_store::workflow::update_workflow_run_state(
            tx,
            run.id.as_uuid(),
            &wb_store::workflow::RunUpdate {
                state: WorkflowRunState::Running.as_str(),
                sub_state: plan.sub_state.as_ref().map(|s| s.as_str()),
                failure: None,
                started: true,
                ended: false,
            },
        )
        .await?;
        let policies: Vec<Value> = spec.tasks.iter().map(definition::task_policy).collect();
        let new_tasks: Vec<wb_store::workflow::NewWorkflowTask<'_>> = spec
            .tasks
            .iter()
            .zip(&policies)
            .enumerate()
            .map(|(i, (t, policy))| wb_store::workflow::NewWorkflowTask {
                id: clock.task_id(i).as_uuid(),
                task_key: &t.task_key,
                depends_on: &t.depends_on,
                agent_definition_id: t.agent_definition_id.as_uuid(),
                idempotent: t.idempotent,
                retry_policy: policy,
            })
            .collect();
        wb_store::workflow::insert_workflow_tasks(tx, run, &new_tasks).await?;
        let mut frozen = Vec::with_capacity(plan.started.len());
        for &i in &plan.started {
            let task = &spec.tasks[i];
            let agent = agents
                .get(&task.agent_definition_id)
                .ok_or_else(|| internal("an agent of a started task is missing"))?;
            frozen.push(Frozen {
                task_id: clock.task_id(i),
                execution_id: clock.execution_id(i),
                snapshot_id: clock.snapshot_id(i),
                snapshot: &snapshots[i],
                agent: &agent.agent,
                task_timeout_ms: task.timeout_ms,
            });
        }
        executions::insert_queued(tx, run, &frozen, plan.execution_state, self.project).await?;
        let started: Vec<(Uuid, Uuid)> = plan
            .started
            .iter()
            .map(|&i| (clock.task_id(i).as_uuid(), clock.execution_id(i).as_uuid()))
            .collect();
        let updated = wb_store::workflow::update_workflow_tasks_running(tx, &started).await?;
        if usize::try_from(updated).ok() != Some(started.len()) {
            return Err(internal("a started task was not in pending"));
        }

        // Events, in the order of the plan.
        let mut pending = Vec::with_capacity(plan.steps.len());
        for (n, step) in plan.steps.iter().enumerate() {
            let id = clock.event_id(n)?;
            pending.push(match step {
                Step::Run {
                    from,
                    to,
                    sub_state,
                    row,
                } => Pending {
                    id,
                    task: None,
                    execution: None,
                    payload: run_changed(run, *from, *to, *sub_state, row),
                },
                Step::TaskCreated { task } => Pending {
                    id,
                    task: Some(clock.task_id(*task)),
                    execution: None,
                    payload: EventPayload::TaskCreated(TaskCreatedPayload {
                        task_key: spec.tasks[*task].task_key.clone(),
                        depends_on: spec.tasks[*task].depends_on.clone(),
                    }),
                },
                Step::Task {
                    task,
                    from,
                    to,
                    execution,
                    row,
                } => {
                    let execution = execution.then(|| clock.execution_id(*task));
                    Pending {
                        id,
                        task: Some(clock.task_id(*task)),
                        execution,
                        payload: EventPayload::WorkflowTaskStateChanged(
                            WorkflowTaskStateChangedPayload {
                                task_id: clock.task_id(*task),
                                from: *from,
                                to: *to,
                                execution_id: execution,
                                // The first attempt has number 0 until a node takes it (E3).
                                attempt: execution.map(|_| 0),
                                reason: (*row).to_owned(),
                                actor: actor_of(run),
                            },
                        ),
                    }
                }
            });
        }
        self.append_events(tx, run, clock.now, pending).await
    }

    /// Steps 2 and 3 for a run that exists, whoever made it.
    async fn advance(&self, run: WorkflowRun) -> Result<WorkflowRun, Error> {
        let id = run.id.as_uuid();
        match run.state {
            WorkflowRunState::Created => {
                self.validating_step(id).await?;
                self.start_step(id).await?;
            }
            WorkflowRunState::Validating => self.start_step(id).await?,
            // Ready, running, ended: nothing for this request to do.
            _ => return Ok(run),
        }
        let conn = self.db.client().await?;
        wb_store::workflow::get_workflow_run(&conn, id)
            .await?
            .ok_or_else(|| internal("the run is gone"))
    }
}

impl WorkflowBackend for NativeBackend {
    type Error = Error;

    async fn submit_run(&self, req: &SubmitRun) -> Result<WorkflowRun, Error> {
        let run = self.first_step(req).await?;
        self.advance(run).await
    }

    // ponytail: three statements outside one snapshot. A run that moves between them shows a task
    // list one step ahead of the run row for one read; the next read is right. Use one
    // repeatable-read transaction when a screen polls a running run.
    async fn query_run(&self, run: WorkflowRunId) -> Result<Option<RunView>, Error> {
        let conn = self.db.client().await?;
        let Some(row) = wb_store::workflow::get_workflow_run(&conn, run.as_uuid()).await? else {
            return Ok(None);
        };
        let tasks = wb_store::workflow::list_workflow_tasks(&conn, run.as_uuid()).await?;
        let task_ids: Vec<Uuid> = tasks.iter().map(|t| t.id.as_uuid()).collect();
        let mut by_task: BTreeMap<WorkflowTaskId, Vec<ExecutionView>> = BTreeMap::new();
        for (execution, snapshot) in
            wb_store::executions::list_executions_of_tasks(&conn, &task_ids).await?
        {
            by_task
                .entry(execution.task_id)
                .or_default()
                .push(ExecutionView {
                    execution,
                    snapshot,
                });
        }
        let tasks = tasks
            .into_iter()
            .map(|task| TaskView {
                executions: by_task.remove(&task.id).unwrap_or_default(),
                task,
            })
            .collect();
        Ok(Some(RunView { run: row, tasks }))
    }
}

// ---- helpers ----

/// One event of a step, before it has a number.
struct Pending {
    id: Uuid,
    task: Option<WorkflowTaskId>,
    execution: Option<AgentExecutionId>,
    payload: EventPayload,
}

/// The failure text of 12B-26: the same for every cause, so that it tells nothing about the user.
const SUBMITTER_TEXT: &str = "submitter_not_allowed";

/// The ids of transaction 3, all taken before the first write: `tasks` task ids, then `tasks`
/// execution ids, then `tasks` snapshot ids, then the event ids.
struct Clock {
    now: OffsetDateTime,
    ids: Vec<Uuid>,
    tasks: usize,
}

impl Clock {
    fn task_id(&self, i: usize) -> WorkflowTaskId {
        WorkflowTaskId::from_uuid(self.ids[i])
    }

    fn execution_id(&self, i: usize) -> AgentExecutionId {
        AgentExecutionId::from_uuid(self.ids[self.tasks + i])
    }

    fn snapshot_id(&self, i: usize) -> ExecutionPolicySnapshotId {
        ExecutionPolicySnapshotId::from_uuid(self.ids[2 * self.tasks + i])
    }

    fn event_id(&self, n: usize) -> Result<Uuid, Error> {
        self.ids
            .get(3 * self.tasks + n)
            .copied()
            .ok_or_else(|| internal("the step needs more ids than it took"))
    }
}

enum Checked {
    Fail(ValidationFailure),
    Pass(Box<Prepared>),
}

/// What transaction 3 writes when every check passed.
struct Prepared {
    spec: Spec,
    agents: BTreeMap<AgentDefinitionId, wb_store::workflow::ProjectAgent>,
    /// One frozen snapshot per task, in the order of the spec. Only started tasks store theirs.
    snapshots: Vec<PolicySnapshot>,
}

/// The actor of every step of a run: the submitter of the row, never the caller of the request that
/// drives the step.
fn actor_of(run: &WorkflowRun) -> Actor {
    Actor {
        kind: ActorKind::User,
        id: run.submitted_by.to_string(),
    }
}

fn run_changed(
    run: &WorkflowRun,
    from: Option<WorkflowRunState>,
    to: WorkflowRunState,
    sub_state: Option<wb_domain::state::RunSubState>,
    reason: &str,
) -> EventPayload {
    EventPayload::WorkflowRunStateChanged(WorkflowRunStateChangedPayload {
        from,
        to,
        sub_state,
        reason: reason.to_owned(),
        actor: actor_of(run),
        cancel_requested: run.cancel_requested_at.is_some(),
    })
}
