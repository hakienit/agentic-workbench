//! The trait `WorkflowBackend` (docs/p0/05 section 9) with the operations that part A of M4 uses:
//! `submit_run` and `query_run` (docs/specs/WB-011-tasks.md 2.6). `signal` and `recover` come with
//! the parts that need them. The one implementation is `native` (ADR-0004).
//!
//! This file names no `wb-store` type (CI-02): the error of an implementation is an associated type.

use std::future::Future;
use std::net::IpAddr;

use serde_json::Value;
use uuid::Uuid;
use wb_domain::entity::{AgentExecution, WorkflowRun, WorkflowTask};
use wb_domain::ids::WorkflowRunId;

use crate::definition::DefinitionError;

/// What a submit needs. The scope ids come from the stored project that the guard resolved, never
/// from the body. `submitter` is the caller of THIS request: it becomes `workflow_run.submitted_by`
/// only when this request makes the row. Later steps, also those that this request drives for a run
/// that another request made, read the submitter from the row.
#[derive(Debug, Clone)]
pub struct SubmitRun {
    pub project_id: Uuid,
    pub workflow_definition_id: Uuid,
    /// A JSON object, without NUL: the handler checked.
    pub inputs: Value,
    /// 1 to 255 printable ASCII characters without a space: the handler checked.
    pub idempotency_key: String,
    pub submitter: Uuid,
    pub client_ip: Option<IpAddr>,
    pub request_id: Option<Uuid>,
}

/// The run, its tasks, and the executions of each task.
#[derive(Debug, Clone)]
pub struct RunView {
    pub run: WorkflowRun,
    pub tasks: Vec<TaskView>,
}

#[derive(Debug, Clone)]
pub struct TaskView {
    pub task: WorkflowTask,
    pub executions: Vec<ExecutionView>,
}

#[derive(Debug, Clone)]
pub struct ExecutionView {
    pub execution: AgentExecution,
    /// The content of the frozen policy snapshot, when E2 has run.
    pub snapshot: Option<Value>,
}

/// Why an operation is refused for a reason of the domain. The rest is the store failing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkflowError {
    /// The definition is not in the project, or it is archived, or it does not exist: one answer.
    DefinitionNotFound,
    /// The `Idempotency-Key` is used in the project with another body (409 `conflict.duplicate`).
    KeyReused,
    /// Another creation of the same name took the version number (409, may be repeated).
    ConcurrentChange,
    /// A rule of 422 for a definition.
    Definition(DefinitionError),
    /// A fault of the code or of stored data: 500. The text names no value.
    Internal(&'static str),
}

pub trait WorkflowBackend {
    type Error;

    /// Steps R1 to R6 (docs/specs/WB-011-tasks.md 2.6): returns the run as it stands when the steps
    /// have run. The same key and body returns the first run; another body is `KeyReused`. A run
    /// that an earlier request left in `created` or `validating` is taken on here.
    fn submit_run(
        &self,
        req: &SubmitRun,
    ) -> impl Future<Output = Result<WorkflowRun, Self::Error>> + Send;

    /// The state of a run and of its tasks and executions. `None`: no such run. The caller decides
    /// from the scope of `run` whether the person may see it.
    fn query_run(
        &self,
        run: WorkflowRunId,
    ) -> impl Future<Output = Result<Option<RunView>, Self::Error>> + Send;
}
