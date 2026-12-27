//! The port of the policy freeze (ADR-0035 point 1): the input and the failure of
//! `wb-server::policy::freeze`, which `wb-workflow` receives as a function value.
//!
//! This module reads no policy. Every `default_policy` travels as the raw JSON text that the row
//! holds, together with the name of its tier, and `freeze` parses it (docs/specs/WB-011-tasks.md
//! 2.4). Pure data: no IO, no clock, no random value. Ids and the time are fields.

use std::fmt;

use wb_domain::adapter::{Permission, ToolDefinition};
use wb_domain::entity::{AdapterImpl, MemberRole};
use wb_domain::error::ErrorCode;
use wb_domain::event::EventPayload;
use wb_domain::ids::{
    AgentDefinitionId, AgentExecutionId, ExecutionPolicySnapshotId, OrganizationId, ProjectId,
    SecretRefId, UserId, WorkflowTaskId, WorkspaceId,
};
use wb_domain::policy::{PolicySnapshot, Provider, Timestamp};

/// What `native` reads in the transaction of step E2 and hands to `freeze`.
#[derive(Debug, Clone)]
pub struct FreezeInput {
    pub snapshot_id: ExecutionPolicySnapshotId,
    pub execution_id: AgentExecutionId,
    pub now: Timestamp,
    /// `workflow_run.submitted_by`, never the caller of the request (ADR-0035 point 3).
    pub submitter: UserId,
    pub organization_id: OrganizationId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    pub task_id: WorkflowTaskId,
    /// `default_policy` of the organization, as stored (JSON text). `None`: the column is empty.
    pub organization_policy: Option<String>,
    pub workspace_policy: Option<String>,
    pub project_policy: Option<String>,
    pub agent: AgentInput,
    pub task: TaskInput,
    /// The enabled installation keys, one per provider at most (`secret_ref`, purpose
    /// `model_api_key`, no organization). `freeze` takes the one of the provider of the adapter.
    pub provider_keys: Vec<(Provider, SecretRefId)>,
    /// `WB_API_KEY_RELAY_VERIFIED`. Off: `api-key` is off for every submitter.
    pub api_key_relay_verified: bool,
}

#[derive(Debug, Clone)]
pub struct AgentInput {
    pub id: AgentDefinitionId,
    pub version: u32,
    /// The platform tool names of the definition: the one source of `tools.allow` of the request.
    pub tools: Vec<String>,
    /// `default_policy` of the definition, as stored (JSON text).
    pub policy: Option<String>,
    /// `agent_framework.adapter_impl`; `None`: a framework without an adapter.
    pub adapter_impl: Option<AdapterImpl>,
    /// `agent_framework.enabled`.
    pub framework_enabled: bool,
}

/// The timeouts of the task, in milliseconds. `None`: the task sets none. A ceiling then narrows
/// the baseline and the run goes on (docs/specs/WB-011-tasks.md 2.4 step 3); it never fails for a
/// value that nobody set.
#[derive(Debug, Clone, Copy)]
pub struct TaskInput {
    pub timeout_ms: Option<u64>,
    pub approval_timeout_ms: Option<u64>,
}

/// The run does not pass Validating (step R4). The text names a field, never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationFailure {
    pub code: ErrorCode,
    pub text: String,
}

impl ValidationFailure {
    pub fn new(code: ErrorCode, text: impl Into<String>) -> Self {
        Self {
            code,
            text: text.into(),
        }
    }
}

impl fmt::Display for ValidationFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.text)
    }
}

impl std::error::Error for ValidationFailure {}

/// The function that `wb-server` gives to the backend at construction.
pub type FreezeFn = fn(&FreezeInput) -> Result<PolicySnapshot, ValidationFailure>;

/// The stored JSON form of the payload of a run event (ADR-0035 point 1): `wb-server` gives the
/// wrapper of `payload_to_json`, which `wb-workflow` may not name.
pub type EncodeFn = fn(&EventPayload) -> serde_json::Value;

/// The `tools` and `permissions` of `AgentExecutionInput` as a pure function of the frozen
/// snapshot (`docs/p0/08` section 3): `wb-server::policy::projection`, given at construction like
/// `freeze`. ADR-0035 names this one with `freeze`, the event encoder and `may_submit`: four functions
/// that `wb-server` gives at construction.
pub type ProjectFn = fn(&PolicySnapshot) -> (Vec<ToolDefinition>, Vec<Permission>);

/// The roles of the submitter on the chain of the project of a run, read under a lock
/// (`wb_store::workflow::lock_run_submitter`): the membership of exactly that organization,
/// workspace and project. A level without a row is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SubmitterRoles {
    pub organization: Option<MemberRole>,
    pub workspace: Option<MemberRole>,
    pub project: Option<MemberRole>,
}

/// Whether these roles hold `run.submit` (`wb-server::policy::may_submit`): the fourth function
/// that `wb-server` gives at construction (ADR-0035 point 6). It has no default that allows.
pub type MaySubmitFn = fn(&SubmitterRoles) -> bool;
