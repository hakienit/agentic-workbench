//! The interface between the worker runtime and an agent framework adapter (docs/specs/WB-010-tasks.md
//! 2.4). The runtime decides how a run ends and sends every `EXECUTION_*` event; an adapter maps one
//! framework onto these types. One adapter in part A, chosen by a match on `frameworkId`.

pub mod claude_code;

use std::time::Duration;

use wb_domain::adapter::{AdapterHealth, AgentError, AgentExecutionInput, AgentExecutionOutput};
use wb_domain::ids::AgentExecutionId;
use wb_domain::values::AgentFrameworkId;

use self::claude_code::ClaudeCode;

pub use crate::events::{AgentEvent, EventSink};
pub use crate::process::{AgentLine, AgentProcess, AgentSpawner, base_env};

pub trait AgentFrameworkAdapter {
    fn framework_id(&self) -> AgentFrameworkId;
    fn validate(&self, input: &AgentExecutionInput) -> Result<(), AgentError>;
    async fn execute(
        &self,
        input: AgentExecutionInput,
        ctx: AgentExecutionContext,
    ) -> AgentExecutionOutput;
    async fn cancel(&self, execution_id: AgentExecutionId) -> Result<(), AgentError>;
    async fn health_check(&self) -> AdapterHealth;
}

pub struct AgentExecutionContext {
    pub events: EventSink,
    pub spawner: AgentSpawner,
    /// Becomes true on `Cancel` and at the deadline.
    pub cancel: tokio::sync::watch::Receiver<bool>,
    /// `limits.toolCallTimeoutSeconds`; a smaller `ToolDefinition.timeoutMs` wins.
    pub tool_timeout: Duration,
    /// `limits.maxEvents` of the snapshot.
    pub max_events: u64,
    /// `limits.maxEventBytes` of the snapshot.
    pub max_event_bytes: u64,
}

/// `readOnlyHomeFiles` of each adapter that has its program variable set: what a container mounts
/// read-only. `None`: no adapter has one.
#[cfg(any(target_os = "linux", test))]
pub fn read_only_home_files(
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<Vec<&'static str>> {
    env("WB_ADAPTER_CLAUDE_CODE_BINARY")
        .filter(|binary| !binary.is_empty())
        .map(|_| claude_code::READ_ONLY_HOME_FILES.to_vec())
}

/// The adapter of a framework.
pub fn select(id: &AgentFrameworkId) -> Option<ClaudeCode> {
    (id.as_str() == "claude-code").then(|| ClaudeCode::for_run(|n| std::env::var_os(n)))
}

/// The health of every adapter, for `--capabilities`.
pub async fn capabilities() -> Vec<AdapterHealth> {
    let names = std::env::vars_os().map(|(name, _)| name);
    let adapter = ClaudeCode::for_capabilities(|n| std::env::var_os(n), names);
    vec![adapter.health_check().await]
}
