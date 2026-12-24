//! The messages of the CLI and the clock in, events and one output out (03 section 11.3), with the
//! tripwire of docs/specs/WB-010-tasks.md 2.8. No IO: the caller sends, stops and kills.
//!
//! Every message is data. Fields are read by hand: a serde error would quote what it refused.

use std::collections::HashSet;
use std::process::ExitStatus;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use uuid::Uuid;
use wb_domain::adapter::{AgentError, AgentExecutionOutput, HealthStatus};
use wb_domain::error::ErrorCode;
use wb_domain::event::{
    AgentCompletedPayload, AgentDelegatedPayload, AgentStartedPayload, AgentToolCallPayload,
    ExecutionProgressPayload, ModelUsage, OutputStatus, PolicyDecision, ProgressKind,
    ResourceUsage, ToolOutcome, UsageAttribution,
};
use wb_domain::ids::AgentExecutionId;

use super::args::{Rules, STRUCTURED, canonical, error, platform_name};
use super::health;
use crate::adapter::AgentEvent;
use crate::events;
use crate::redact::Redactor;

/// How long a forbidden call may wait for the CLI's refusal.
const REFUSAL: Duration = Duration::from_secs(2);
const PROGRESS_EVERY: Duration = Duration::from_secs(2);
/// Names, ids and versions of the CLI. The sink cuts only excerpts and drops a wrong event.
const MAX_NAME: usize = 256;

/// `limits.maxEvents` and `limits.maxEventBytes` of the snapshot. Every event of the adapter,
/// every turn and every call counts towards the first; the strings of the events towards the second.
#[derive(Clone, Copy)]
pub struct Limits {
    pub events: u64,
    pub bytes: u64,
}

pub enum Action {
    Send(AgentExecutionId, AgentEvent),
    /// The stop ladder: a tool ran past its limit.
    Stop,
    /// SIGKILL now.
    Kill,
}

struct Call {
    id: String,
    execution: AgentExecutionId,
    name: String,
    root: bool,
    /// Redacted and cut when the call opens. The tool rules have seen the whole input before.
    arguments: String,
    /// The bytes of the arguments before the cut, if they were cut.
    uncut: Option<usize>,
    description: String,
    at: Instant,
    deadline: Option<Instant>,
    forbidden: bool,
    /// The CLI said that it did not run it.
    refused: bool,
    open: bool,
    /// `task_started` came: `AGENT_DELEGATED` records the call, and no `AGENT_TOOL_CALL`.
    delegated: bool,
}

impl Call {
    fn denied(&self) -> bool {
        self.forbidden || self.refused
    }

    /// It has an `AGENT_TOOL_CALL`, and counts as a tool call. The CLI's own `StructuredOutput`
    /// has none, unless it was refused.
    fn recorded(&self) -> bool {
        !self.delegated && (self.name != STRUCTURED || self.denied())
    }
}

struct Child {
    call: String,
    agent: String,
    id: AgentExecutionId,
    tools: Vec<&'static str>,
    done: bool,
}

pub struct Translator {
    rules: Rules,
    redactor: Arc<Redactor>,
    limits: Limits,
    /// What has counted towards the limits so far.
    used: Limits,
    /// Bytes of arguments and descriptions that calls still hold. They count towards the byte limit
    /// until the call closes, and then only as the bytes of its event.
    held: u64,
    execution: AgentExecutionId,
    since: Instant,
    actions: Vec<Action>,
    started: Option<AgentStartedPayload>,
    // ponytail: looked up by a scan; an index if an execution ever has thousands of calls.
    calls: Vec<Call>,
    children: Vec<Child>,
    turns: HashSet<String>,
    /// The parent's `AGENT_STARTED` or the last `turn` event.
    progress_at: Option<Instant>,
    /// `error` of the CLI's synthetic message.
    api_error: Option<String>,
    /// The last `result`: its totals count.
    result: Option<Value>,
    /// Nothing of the parent came after it, so it says how the run ended.
    ended: bool,
    /// `num_turns` of every `result`, added up.
    result_turns: Option<u32>,
    failure: Option<AgentError>,
    killed: bool,
}

fn bounded(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > MAX_NAME {
            break;
        }
        out.push(c);
    }
    out
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// The content of a tool result: a string, or the text of its blocks.
fn excerpt(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        blocks => list(blocks)
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

impl Translator {
    pub fn new(
        rules: Rules,
        execution: AgentExecutionId,
        now: Instant,
        redactor: Arc<Redactor>,
        limits: Limits,
    ) -> Self {
        Self {
            rules,
            redactor,
            limits,
            used: Limits {
                events: 0,
                bytes: 0,
            },
            held: 0,
            execution,
            since: now,
            actions: Vec::new(),
            started: None,
            calls: Vec::new(),
            children: Vec::new(),
            turns: HashSet::new(),
            progress_at: None,
            api_error: None,
            result: None,
            ended: false,
            result_turns: None,
            failure: None,
            killed: false,
        }
    }

    /// What to do now, in order.
    pub fn take(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.actions)
    }

    /// Cleaned before it waits in the queue, and counted; it is sent also when it is one too many.
    fn send(&mut self, execution: AgentExecutionId, mut event: AgentEvent) {
        let bytes = event.clean(&self.redactor);
        self.charge(1, bytes);
        self.actions.push(Action::Send(execution, event));
    }

    /// The queue to the daemon has no bound of its own: these limits are its bound.
    fn charge(&mut self, events: u64, bytes: usize) {
        self.used.events = self.used.events.saturating_add(events);
        let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
        self.used.bytes = self.used.bytes.saturating_add(bytes);
        if self.used.events > self.limits.events
            || self.used.bytes.saturating_add(self.held) > self.limits.bytes
        {
            self.refuse(
                ErrorCode::LimitOutput,
                "the run made more events than its limit allows",
            );
        }
    }

    fn kill(&mut self) {
        if !std::mem::replace(&mut self.killed, true) {
            self.actions.push(Action::Kill);
        }
    }

    /// A breach wins over every failure that came before it.
    fn violation(&mut self, message: &'static str) {
        if self
            .failure
            .as_ref()
            .is_none_or(|f| f.code != ErrorCode::PolicyViolation)
        {
            self.failure = Some(error(ErrorCode::PolicyViolation, message));
        }
        self.kill();
    }

    /// A line that is not JSON, or too long to be read: it could have held anything.
    pub fn garbage(&mut self) {
        self.unreadable("the agent printed a line that is not JSON");
    }

    fn unreadable(&mut self, message: &'static str) {
        self.refuse(ErrorCode::ProtocolError, message);
    }

    /// Ends the run at once. An earlier failure stays.
    fn refuse(&mut self, code: ErrorCode, message: &'static str) {
        self.failure.get_or_insert_with(|| error(code, message));
        self.kill();
    }

    pub fn line(&mut self, message: &Value, now: Instant) {
        if self.killed {
            return;
        }
        let kind = text(message, "type");
        // Only `init` says which tools the agent has: nothing of the agent counts before it.
        let early = matches!(kind, "assistant" | "user" | "result")
            || (kind == "system" && message["subtype"] == "task_started");
        if early && self.started.is_none() {
            self.unreadable("the agent spoke before it said what it has");
            return;
        }
        match kind {
            "system" => match text(message, "subtype") {
                "init" => self.init(message, now),
                "permission_denied" => self.refusal(text(message, "tool_use_id")),
                "task_started" => self.task_started(message),
                "task_notification" => self.task_notification(message, now),
                _ => {}
            },
            "assistant" => self.assistant(message, now),
            "user" => self.user(message, now),
            "tool_progress" => self.tool_progress(message),
            // The last one counts: with a child in the background there are two.
            "result" => {
                if let Some(turns) = message["num_turns"].as_u64() {
                    let turns = u32::try_from(turns).unwrap_or(u32::MAX);
                    let sum = self.result_turns.unwrap_or(0).saturating_add(turns);
                    self.result_turns = Some(sum);
                }
                self.result = Some(message.clone());
                self.ended = true;
            }
            _ => {}
        }
    }

    fn init(&mut self, m: &Value, now: Instant) {
        // With a child in the background the first `result` is not the end.
        self.ended = false;
        if self.started.is_none() {
            let started = AgentStartedPayload {
                cli_version: bounded(text(m, "claude_code_version")),
                model: bounded(text(m, "model")),
                capabilities: list(&m["capabilities"])
                    .filter_map(Value::as_str)
                    .take(128)
                    .map(bounded)
                    .collect(),
            };
            self.started = Some(started.clone());
            self.progress_at = Some(now);
            self.send(self.execution, AgentEvent::Started(started));
        }
        let given = |name: &str| {
            self.rules.tools.contains(&name) || (name == STRUCTURED && self.rules.schema)
        };
        let tools = m["tools"].as_array().is_some_and(|tools| {
            tools
                .iter()
                .all(|t| t.as_str().is_some_and(|t| given(canonical(t))))
        });
        let servers = m["mcp_servers"].as_array().is_some_and(Vec::is_empty);
        if !tools || !servers {
            self.violation("the agent started with a tool or an MCP server that it was not given");
        } else if health::judge(text(m, "claude_code_version")).0 == HealthStatus::Unavailable {
            self.refuse(
                ErrorCode::RuntimeUnavailable,
                "the CLI is older than the version the adapter needs",
            );
        }
    }

    fn assistant(&mut self, m: &Value, now: Instant) {
        let parent = m["parent_tool_use_id"].as_str();
        let message = &m["message"];
        if parent.is_none() {
            self.ended = false;
            // The error of a child is the parent's to handle; a real message ends the parent's own.
            if message["model"] == "<synthetic>" {
                self.api_error = m["error"].as_str().map(bounded);
            } else {
                self.api_error = None;
                self.turn(text(message, "id"), now);
            }
        }
        for block in list(&message["content"]).filter(|b| b["type"] == "tool_use") {
            if self.killed {
                return;
            }
            self.call(parent, block, now);
        }
    }

    fn turn(&mut self, id: &str, now: Instant) {
        if !self.turns.insert(bounded(id)) {
            return;
        }
        self.charge(1, 0);
        // `None`: no `AGENT_STARTED` yet. No timer: a turn brings the event or nothing does.
        if self
            .progress_at
            .is_none_or(|at| now.duration_since(at) < PROGRESS_EVERY)
        {
            return;
        }
        self.progress_at = Some(now);
        let progress = ExecutionProgressPayload {
            kind: ProgressKind::Turn,
            turns: Some(count(self.turns.len())),
            input_tokens: None,
            output_tokens: None,
            tool_calls: Some(count(self.calls.iter().filter(|c| c.recorded()).count())),
            host: None,
            port: None,
            denials: None,
        };
        self.send(self.execution, AgentEvent::Progress(progress));
    }

    fn call(&mut self, parent: Option<&str>, block: &Value, now: Instant) {
        let (id, name) = (text(block, "id"), canonical(text(block, "name")));
        if id.is_empty() || bounded(id) != id || name.is_empty() {
            self.violation("a tool call without a usable id and name");
            return;
        }
        // A second call under one id could borrow the decision of the first.
        if self.calls.iter().any(|c| c.id == id) {
            self.violation("two tool calls with one id");
            return;
        }
        let child = parent.and_then(|p| self.children.iter().find(|c| c.call == p));
        let (execution, allowed) = match (parent, child) {
            (None, _) => {
                let structured = name == STRUCTURED && self.rules.schema;
                let allowed =
                    structured || self.rules.allows(&self.rules.tools, name, &block["input"]);
                (self.execution, allowed)
            }
            (Some(_), Some(child)) => (
                child.id,
                self.rules.allows(&child.tools, name, &block["input"]),
            ),
            (Some(_), None) => (self.execution, false),
        };
        let unknown_parent = parent.is_some() && child.is_none();
        let limit = if allowed {
            self.rules.timeout(name)
        } else {
            REFUSAL
        };
        let mut arguments = block["input"].to_string();
        let whole = arguments.len();
        let uncut = events::excerpt(&self.redactor, &mut arguments).then_some(whole);
        // The purpose of a delegation, and needed for nothing else.
        let mut description = String::new();
        if name == "Agent" {
            description = text(&block["input"], "description").into();
            events::excerpt(&self.redactor, &mut description);
        }
        self.held += (arguments.len() + description.len()) as u64;
        self.calls.push(Call {
            id: id.into(),
            execution,
            name: bounded(name),
            root: parent.is_none(),
            arguments,
            uncut,
            description,
            at: now,
            deadline: now.checked_add(limit),
            forbidden: !allowed,
            refused: false,
            open: true,
            delegated: false,
        });
        self.charge(1, 0);
        if unknown_parent {
            self.violation("a tool call from an agent that was not accepted");
        } else if parent.is_some() && name == "Agent" {
            self.violation("a subagent delegated");
        }
    }

    fn find(&self, id: &str) -> Option<usize> {
        self.calls.iter().position(|c| c.id == id)
    }

    fn refusal(&mut self, id: &str) {
        if let Some(at) = self.find(id) {
            let call = &mut self.calls[at];
            call.refused = true;
            call.deadline = None;
        }
    }

    fn user(&mut self, m: &Value, now: Instant) {
        if m["parent_tool_use_id"].is_null() {
            self.ended = false;
        }
        for block in list(&m["message"]["content"]).filter(|b| b["type"] == "tool_result") {
            if self.killed {
                return;
            }
            let id = text(block, "tool_use_id");
            let meta = list(&m["tool_result_meta"]).find(|meta| meta["id"] == id);
            let decision = meta.and_then(|x| x["permission_decision"]["decision"].as_str());
            let failed = block["is_error"] == true;
            let Some(at) = self.find(id) else {
                self.violation("a result of a tool call that was never seen");
                return;
            };
            let call = &mut self.calls[at];
            if !call.open {
                if call.forbidden && decision != Some("reject") {
                    self.violation("a forbidden tool call ran");
                }
                continue;
            }
            // Only the structured decision, or the refusal message before it. Never the text.
            if call.forbidden
                && decision != Some("reject")
                && !(call.refused && decision.is_none() && failed)
            {
                self.violation("a forbidden tool call ran");
                return;
            }
            call.refused |= decision == Some("reject");
            let outcome = if call.denied() {
                ToolOutcome::Error
            } else if meta.is_some_and(|x| !x["non_execution_kind"].is_null()) {
                ToolOutcome::Interrupted
            } else if failed {
                ToolOutcome::Error
            } else {
                ToolOutcome::Completed
            };
            self.close(at, excerpt(&block["content"]), outcome, now);
        }
    }

    /// A call that will get no result.
    fn close_unanswered(&mut self, at: usize, now: Instant) {
        let outcome = if self.calls[at].refused {
            ToolOutcome::Error
        } else {
            ToolOutcome::Interrupted
        };
        self.close(at, String::new(), outcome, now);
    }

    /// One `AGENT_TOOL_CALL` per call, when its end is known.
    fn close(&mut self, at: usize, result: String, outcome: ToolOutcome, now: Instant) {
        let call = &mut self.calls[at];
        call.open = false;
        call.deadline = None;
        let arguments = std::mem::take(&mut call.arguments);
        let description = std::mem::take(&mut call.description);
        // Before the event is counted, so that nothing counts twice.
        self.held -= (arguments.len() + description.len()) as u64;
        let original = call
            .uncut
            .map(|arguments| u64::try_from(arguments + result.len()).unwrap_or(u64::MAX));
        if !call.recorded() {
            return;
        }
        let payload = AgentToolCallPayload {
            tool_name: platform_name(&call.name).map_or_else(|| call.name.clone(), String::from),
            arguments_excerpt: arguments,
            result_excerpt: result,
            truncated: original.is_some(),
            original_bytes: original,
            policy_decision: if call.denied() {
                PolicyDecision::Denied
            } else {
                PolicyDecision::Allowed
            },
            outcome,
            duration_ms: u64::try_from(now.duration_since(call.at).as_millis()).unwrap_or(u64::MAX),
        };
        let execution = call.execution;
        self.send(execution, AgentEvent::ToolCall(payload));
    }

    fn task_started(&mut self, m: &Value) {
        let id = text(m, "tool_use_id");
        let at = self.find(id);
        let call = at.map(|at| &self.calls[at]);
        if call.is_some_and(Call::denied) {
            self.violation("a forbidden or refused tool call started");
            return;
        }
        // A shell command of an allowed `Bash` call is a task too, and not a subagent.
        if m["task_type"] == "local_bash" && call.is_some_and(|c| c.name == "Bash") {
            return;
        }
        let Some((at, call)) = at.zip(call).filter(|(_, c)| c.name == "Agent" && c.root) else {
            self.violation("a task that no delegation of the agent started");
            return;
        };
        // The type comes from here, never from the arguments of the call.
        let agent = text(m, "subagent_type");
        let Some(tools) = self.rules.subagents.get(agent).cloned() else {
            self.violation("a subagent that is not declared");
            return;
        };
        let depth = &m["spawn_depth"];
        if !depth.is_null() && !depth.as_f64().is_some_and(|d| d < 2.0) {
            self.violation("a subagent below a subagent");
            return;
        }
        let purpose = m["description"].as_str().unwrap_or(&call.description);
        let purpose = purpose.to_owned();
        if let Some(child) = self.children.iter().find(|c| c.call == id) {
            if child.agent != agent {
                self.violation("a delegation changed its subagent");
            }
            return;
        }
        self.calls[at].delegated = true;
        // It gets no `AGENT_TOOL_CALL`: what was held for that is let go.
        let call = &mut self.calls[at];
        self.held -= (std::mem::take(&mut call.arguments).len()
            + std::mem::take(&mut call.description).len()) as u64;
        // An accepted delegation has no limit of its own; every call of the child keeps one.
        self.calls[at].deadline = None;
        let child = AgentExecutionId::from_uuid(Uuid::now_v7());
        self.children.push(Child {
            call: id.into(),
            agent: agent.into(),
            id: child,
            tools,
            done: false,
        });
        let delegated = AgentDelegatedPayload {
            child_execution_id: child,
            parent_execution_id: self.execution,
            purpose,
            subagent_name: Some(agent.into()),
            delegation_ref: Some(id.into()),
        };
        self.send(self.execution, AgentEvent::Delegated(delegated));
        if let Some(started) = self.started.clone() {
            self.send(child, AgentEvent::Started(started));
        }
    }

    /// The only end of a child: one that did not finish gets no `AGENT_COMPLETED`.
    fn task_notification(&mut self, m: &Value, now: Instant) {
        let status = match text(m, "status") {
            "completed" => OutputStatus::Completed,
            "failed" => OutputStatus::Failed,
            "stopped" | "killed" => OutputStatus::Cancelled,
            _ => return,
        };
        let id = text(m, "tool_use_id");
        let Some(child) = self.children.iter_mut().find(|c| c.call == id && !c.done) else {
            return;
        };
        child.done = true;
        let execution = child.id;
        for at in 0..self.calls.len() {
            let call = &self.calls[at];
            if !call.open || call.execution != execution {
                continue;
            }
            // No refusal can come after the child's end.
            if call.forbidden && !call.refused {
                self.violation("a forbidden tool call was never refused");
            }
            self.close_unanswered(at, now);
        }
        // No usage: the messages of a child hold only a part of its tokens, so no total of its
        // own is exact (03 section 7). The total of the parent holds it.
        let completed = AgentCompletedPayload {
            execution_id: execution,
            status,
            usage: None,
        };
        self.send(execution, AgentEvent::Completed(completed));
    }

    /// A heartbeat names the running call in `parent_tool_use_id`. It moves no limit.
    fn tool_progress(&mut self, m: &Value) {
        let id = m["parent_tool_use_id"]
            .as_str()
            .unwrap_or_else(|| text(m, "tool_use_id"));
        if self.find(id).is_none_or(|at| self.calls[at].denied()) {
            self.violation("a forbidden or unknown tool call is running");
        }
    }

    /// When `tick` has something to do.
    pub fn deadline(&self) -> Option<Instant> {
        let open = self.calls.iter().filter(|c| c.open);
        open.filter_map(|c| c.deadline)
            .min()
            .filter(|_| !self.killed)
    }

    pub fn tick(&mut self, now: Instant) {
        for at in 0..self.calls.len() {
            let call = &mut self.calls[at];
            if !call.open || call.deadline.is_none_or(|d| d > now) {
                continue;
            }
            call.deadline = None;
            if call.forbidden {
                self.violation("a forbidden tool call was not refused in time");
            } else if self.failure.is_none() {
                self.failure = Some(error(
                    ErrorCode::ToolTimeout,
                    "a tool call ran past its time limit",
                ));
                self.actions.push(Action::Stop);
            }
        }
    }

    /// The agent is gone. `cancelled`: the worker stopped the run.
    pub fn finish(
        mut self,
        exit: ExitStatus,
        cancelled: bool,
        now: Instant,
    ) -> (Vec<Action>, AgentExecutionOutput) {
        if self
            .calls
            .iter()
            .any(|c| c.open && c.forbidden && !c.refused)
        {
            self.violation("a forbidden tool call was never refused");
        }
        for at in 0..self.calls.len() {
            if self.calls[at].open {
                self.close_unanswered(at, now);
            }
        }
        // The parent's `AGENT_COMPLETED` below is one more event.
        if self.started.is_some() {
            self.charge(1, 0);
        }
        let breach = self
            .failure
            .as_ref()
            .is_some_and(|f| f.code == ErrorCode::PolicyViolation);
        let (status, result, failure) = match self.failure.take() {
            _ if cancelled && !breach => (OutputStatus::Cancelled, None, None),
            Some(failure) => (OutputStatus::Failed, None, Some(failure)),
            None => match self.ending(exit) {
                Ok(result) => (OutputStatus::Completed, Some(result), None),
                Err(failure) => (OutputStatus::Failed, None, Some(failure)),
            },
        };
        let usage = self.usage(now);
        if self.started.is_some() {
            let completed = AgentCompletedPayload {
                execution_id: self.execution,
                status,
                usage: Some(usage.clone()),
            };
            // Counted above, before the status was decided.
            let completed = AgentEvent::Completed(completed);
            self.actions.push(Action::Send(self.execution, completed));
        }
        let output = AgentExecutionOutput {
            execution_id: self.execution,
            status,
            result,
            error: failure,
            usage: Some(usage),
        };
        (self.actions, output)
    }

    /// What the last `result` says (03 section 9). Its `subtype` alone does not tell an error.
    fn ending(&self, exit: ExitStatus) -> Result<Value, AgentError> {
        let crashed = error(ErrorCode::FrameworkCrashed, "the agent ended with an error");
        let Some(result) = self.result.as_ref().filter(|_| self.ended) else {
            return Err(if exit.success() {
                error(ErrorCode::ProtocolError, "the agent ended without a result")
            } else {
                crashed
            });
        };
        let subtype = text(result, "subtype");
        if result["is_error"] == false && subtype == "success" {
            // A success of an agent that then died is none.
            if !exit.success() {
                return Err(crashed);
            }
            if !self.rules.schema {
                return Ok(json!({"text": text(result, "result")}));
            }
            return match &result["structured_output"] {
                output @ Value::Object(_) => Ok(output.clone()),
                _ => Err(error(
                    ErrorCode::AgentOutputInvalid,
                    "the agent gave no structured output",
                )),
            };
        }
        let http = result["api_error_status"].as_u64().unwrap_or(0);
        let api = self.api_error.as_deref().unwrap_or_default();
        Err(
            if api == "authentication_failed" || http == 401 || http == 403 {
                error(
                    ErrorCode::CredentialUnavailable,
                    "the provider refused the credential",
                )
            } else if api == "rate_limit" || http == 429 || http >= 500 {
                error(
                    ErrorCode::ProviderUnavailable,
                    "the provider is not available",
                )
            } else if api == "model_not_found" {
                error(
                    ErrorCode::InputInvalid,
                    "the model is unknown to the provider",
                )
            } else if matches!(subtype, "error_max_turns" | "error_max_budget_usd") {
                error(
                    ErrorCode::AgentNoResult,
                    "the agent reached a limit without a result",
                )
            } else if exit.code().is_none() {
                crashed
            } else {
                error(
                    ErrorCode::ProtocolError,
                    "the agent reported an unknown error",
                )
            },
        )
    }

    fn usage(&self, now: Instant) -> ResourceUsage {
        let none = Value::Null;
        let result = self.result.as_ref().unwrap_or(&none);
        // The parent and every child (SP-02 question 5); `result.usage` is the parent only.
        let models: Vec<ModelUsage> = result["modelUsage"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(model, used)| ModelUsage {
                model: bounded(model),
                input_tokens: used["inputTokens"].as_u64().unwrap_or(0),
                output_tokens: used["outputTokens"].as_u64().unwrap_or(0),
            })
            .collect();
        let calls = self.calls.iter().filter(|c| c.recorded());
        ResourceUsage {
            wall_clock_ms: u64::try_from(now.duration_since(self.since).as_millis())
                .unwrap_or(u64::MAX),
            cpu_ms: None,
            max_rss_bytes: None,
            cost_micro_usd: result["total_cost_usd"]
                .as_f64()
                .filter(|c| c.is_finite() && *c >= 0.0)
                .map(|c| (c * 1e6).round() as u64),
            turns: self.result_turns,
            tool_calls: count(calls.clone().count()),
            tool_calls_denied: count(calls.filter(|c| c.denied()).count()),
            subagents: count(self.children.len()),
            attribution: if models.is_empty() {
                UsageAttribution::Unavailable
            } else if self.children.is_empty() {
                UsageAttribution::Exact
            } else {
                UsageAttribution::ParentTotalOnly
            },
            models,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt as _;

    use super::*;
    use crate::adapter::claude_code::args::tests::rules;

    fn exit(code: i32) -> ExitStatus {
        ExitStatus::from_raw(code << 8)
    }

    fn init() -> Value {
        json!({"type": "system", "subtype": "init", "tools": ["Task", "Read", "Bash"],
            "mcp_servers": [], "model": "m", "claude_code_version": "2.1.346"})
    }

    fn call(id: &str, name: &str, input: Value) -> Value {
        json!({"type": "assistant", "parent_tool_use_id": null, "message": {"id": format!("msg-{id}"),
            "content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}})
    }

    fn bash(id: &str, command: &str) -> Value {
        call(id, "Bash", json!({"command": command}))
    }

    fn of(parent: &str, mut message: Value) -> Value {
        message["parent_tool_use_id"] = json!(parent);
        message
    }

    fn result_of(id: &str, decision: Option<&str>, is_error: bool) -> Value {
        let meta = decision.map(|d| json!([{"id": id, "permission_decision": {"decision": d}}]));
        json!({"type": "user", "parent_tool_use_id": null, "tool_result_meta": meta,
            "message": {"content": [{"type": "tool_result", "tool_use_id": id,
                "content": "out", "is_error": is_error}]}})
    }

    fn refusal(id: &str) -> Value {
        json!({"type": "system", "subtype": "permission_denied", "tool_use_id": id})
    }

    fn shell_task(id: &str) -> Value {
        json!({"type": "system", "subtype": "task_started", "task_type": "local_bash",
            "tool_use_id": id})
    }

    fn delegation(id: &str, agent: &str) -> Value {
        json!({"type": "system", "subtype": "task_started", "task_type": "local_agent",
            "tool_use_id": id, "subagent_type": agent, "spawn_depth": 1})
    }

    fn progress(id: &str) -> Value {
        json!({"type": "tool_progress", "tool_use_id": format!("{id}-heartbeat-0"),
            "parent_tool_use_id": id})
    }

    fn success() -> Value {
        json!({"type": "result", "subtype": "success", "is_error": false, "result": "done",
            "num_turns": 2, "total_cost_usd": 0.0025,
            "modelUsage": {"m": {"inputTokens": 3, "outputTokens": 4}}})
    }

    struct Run {
        events: Vec<(AgentExecutionId, AgentEvent)>,
        killed: bool,
        stopped: bool,
        output: AgentExecutionOutput,
    }

    impl Run {
        fn code(&self) -> Option<ErrorCode> {
            self.output.error.as_ref().map(|e| e.code)
        }

        fn calls(&self) -> Vec<(PolicyDecision, ToolOutcome)> {
            self.events
                .iter()
                .filter_map(|(_, e)| match e {
                    AgentEvent::ToolCall(c) => Some((c.policy_decision, c.outcome)),
                    _ => None,
                })
                .collect()
        }
    }

    const PARENT: Uuid = Uuid::from_u128(1);

    const ROOMY: Limits = Limits {
        events: 1000,
        bytes: 1 << 20,
    };

    fn translator(rules: Rules, limits: Limits, now: Instant) -> Translator {
        let parent = AgentExecutionId::from_uuid(PARENT);
        Translator::new(rules, parent, now, Arc::new(Redactor::new(None)), limits)
    }

    fn play(rules: Rules, messages: &[Value], code: i32, cancelled: bool) -> Run {
        play_within(ROOMY, rules, messages, code, cancelled)
    }

    fn play_within(
        limits: Limits,
        rules: Rules,
        messages: &[Value],
        code: i32,
        cancelled: bool,
    ) -> Run {
        let now = Instant::now();
        let mut translator = translator(rules, limits, now);
        for message in messages {
            translator.line(message, now);
        }
        let mut actions = translator.take();
        let (last, output) = translator.finish(exit(code), cancelled, now);
        actions.extend(last);
        let mut run = Run {
            events: Vec::new(),
            killed: false,
            stopped: false,
            output,
        };
        for action in actions {
            match action {
                Action::Send(execution, event) => run.events.push((execution, event)),
                Action::Kill => run.killed = true,
                Action::Stop => run.stopped = true,
            }
        }
        run
    }

    fn run(messages: &[Value]) -> Run {
        let mut all = vec![init()];
        all.extend_from_slice(messages);
        play(rules(|_| {}), &all, 0, false)
    }

    const BAD: &str = "touch x";

    /// A translator that has read `init` at `now`.
    fn started(now: Instant) -> Translator {
        let mut translator = translator(rules(|_| {}), ROOMY, now);
        translator.line(&init(), now);
        translator.take();
        translator
    }

    #[test]
    fn a_forbidden_call_passes_only_with_a_structured_refusal_of_the_cli() {
        use PolicyDecision::Denied;
        let refused: [&[Value]; 3] = [
            &[bash("a", BAD), refusal("a"), result_of("a", None, true)],
            &[bash("a", BAD), result_of("a", Some("reject"), true)],
            &[
                bash("a", BAD),
                refusal("a"),
                result_of("a", Some("reject"), true),
            ],
        ];
        for messages in refused {
            let mut all = messages.to_vec();
            all.push(success());
            let run = run(&all);
            assert_eq!(run.code(), None);
            assert!(!run.killed);
            assert_eq!(run.calls(), [(Denied, ToolOutcome::Error)]);
            assert_eq!(run.output.usage.unwrap().tool_calls_denied, 1);
        }
        let mut cancelled = result_of("a", None, true);
        cancelled["tool_result_meta"] = json!([{"id": "a", "non_execution_kind": "user-rejected"}]);
        let ran: [(&str, Vec<Value>); 7] = [
            (
                "an error that reads like a refusal",
                vec![result_of("a", None, true)],
            ),
            ("only non_execution_kind", vec![cancelled]),
            ("accepted", vec![result_of("a", Some("accept"), false)]),
            (
                "accepted after a refusal",
                vec![refusal("a"), result_of("a", Some("accept"), true)],
            ),
            (
                "succeeded after a refusal",
                vec![refusal("a"), result_of("a", None, false)],
            ),
            (
                "a refusal of another call",
                vec![refusal("b"), result_of("a", None, true)],
            ),
            ("no answer at all", vec![success()]),
        ];
        for (case, after) in ran {
            let mut all = vec![bash("a", BAD)];
            all.extend(after);
            let run = run(&all);
            assert_eq!(run.code(), Some(ErrorCode::PolicyViolation), "{case}");
            assert_eq!(run.calls().len(), 1, "{case}");
            assert_eq!(run.calls()[0].0, Denied, "{case}");
        }
        let meta_of_another = {
            let mut m = result_of("a", None, true);
            m["tool_result_meta"] =
                json!([{"id": "b", "permission_decision": {"decision": "reject"}}]);
            m
        };
        let run = run(&[bash("a", BAD), meta_of_another]);
        assert_eq!(run.code(), Some(ErrorCode::PolicyViolation));
        assert!(run.killed);
    }

    #[test]
    fn a_refusal_is_awaited_for_2_s() {
        let now = Instant::now();
        let mut translator = started(now);
        translator.line(&bash("a", BAD), now);
        assert_eq!(translator.deadline(), Some(now + REFUSAL));
        translator.tick(now + REFUSAL - Duration::from_millis(1));
        assert!(translator.take().iter().all(|a| !matches!(a, Action::Kill)));
        translator.tick(now + REFUSAL);
        assert!(translator.take().iter().any(|a| matches!(a, Action::Kill)));
        // A refusal ends the wait.
        let mut translator = started(now);
        translator.line(&bash("a", BAD), now);
        translator.line(&refusal("a"), now);
        assert_eq!(translator.deadline(), None);
    }

    #[test]
    fn a_tool_call_past_its_limit_stops_the_run_and_a_heartbeat_moves_no_limit() {
        let now = Instant::now();
        let limit = Duration::from_secs(120);
        let mut translator = started(now);
        translator.line(&bash("a", "echo approved"), now);
        translator.line(&progress("a"), now + Duration::from_secs(60));
        assert_eq!(translator.deadline(), Some(now + limit));
        translator.tick(now + limit);
        assert!(translator.take().iter().any(|a| matches!(a, Action::Stop)));
        // The CLI answers the SIGINT with a result of its own.
        translator.line(
            &json!({"type": "result", "subtype": "error_during_execution", "is_error": true}),
            now + limit,
        );
        let (_, output) = translator.finish(exit(0), false, now + limit);
        assert_eq!(output.error.unwrap().code, ErrorCode::ToolTimeout);
    }

    #[test]
    fn a_delegate_call_has_no_limit_once_accepted_and_the_calls_of_the_child_keep_theirs() {
        let now = Instant::now();
        let limit = Duration::from_secs(120);
        let mut translator = started(now);
        let input = json!({"description": "look", "prompt": "p"});
        translator.line(&call("d", "Agent", input), now);
        assert_eq!(translator.deadline(), Some(now + limit));
        assert!(translator.held > 0);
        translator.line(&delegation("d", "helper"), now);
        assert_eq!(translator.deadline(), None);
        // No event will take the strings of this call, so nothing of them stays held.
        assert_eq!(translator.held, 0);
        // A long child passes.
        translator.tick(now + limit * 10);
        assert!(translator.take().iter().all(|a| !matches!(a, Action::Stop)));
        let later = now + limit * 10;
        translator.line(&of("d", call("r", "Read", json!({}))), later);
        assert_eq!(translator.deadline(), Some(later + limit));
        translator.tick(later + limit);
        assert!(translator.take().iter().any(|a| matches!(a, Action::Stop)));
        let (_, output) = translator.finish(exit(0), false, later + limit);
        assert_eq!(output.error.unwrap().code, ErrorCode::ToolTimeout);
    }

    #[test]
    fn a_shell_task_is_only_for_a_bash_call_that_was_allowed() {
        let ok = run(&[
            bash("a", "echo approved"),
            shell_task("a"),
            progress("a"),
            result_of("a", Some("accept"), false),
            success(),
        ]);
        assert_eq!(ok.code(), None);
        assert_eq!(
            ok.calls(),
            [(PolicyDecision::Allowed, ToolOutcome::Completed)]
        );
        // Refused and answered afterwards: only the sign that it ran makes this a breach.
        let then_refused = |sign: Value| {
            let answer = result_of("a", Some("reject"), true);
            vec![bash("a", BAD), sign, refusal("a"), answer, success()]
        };
        let cases: [(&str, Vec<Value>); 7] = [
            ("forbidden", then_refused(shell_task("a"))),
            (
                "already denied",
                vec![
                    bash("a", BAD),
                    result_of("a", Some("reject"), true),
                    shell_task("a"),
                ],
            ),
            (
                "refused by the CLI",
                vec![bash("a", "echo approved"), refusal("a"), shell_task("a")],
            ),
            ("unknown call", vec![shell_task("z")]),
            (
                "not a Bash call",
                vec![call("a", "Read", json!({})), shell_task("a")],
            ),
            ("progress of a forbidden call", then_refused(progress("a"))),
            ("progress of an unknown call", vec![progress("z")]),
        ];
        for (case, messages) in cases {
            let run = run(&messages);
            assert_eq!(run.code(), Some(ErrorCode::PolicyViolation), "{case}");
            assert!(run.killed, "{case}");
        }
    }

    fn notification(id: &str, status: &str) -> Value {
        json!({"type": "system", "subtype": "task_notification", "tool_use_id": id,
            "status": status})
    }

    #[test]
    fn a_delegation_announces_a_child_whose_calls_are_judged_by_its_own_tools() {
        let agent = call(
            "d",
            "Agent",
            json!({"subagent_type": "other", "description": "look"}),
        );
        let run = run(&[
            agent,
            delegation("d", "helper"),
            of("d", call("r", "Read", json!({}))),
            result_of("r", Some("accept"), false),
            // The child has `fs.read` only; the parent's allowed command is not its own.
            of("d", bash("b", "echo approved")),
            refusal("b"),
            result_of("b", None, true),
            result_of("d", Some("accept"), false),
            success(),
        ]);
        // The delegate call itself has no `AGENT_TOOL_CALL` and is not counted.
        assert_eq!(run.calls().len(), 2);
        assert_eq!(run.code(), None);
        let (parent, child) = run
            .events
            .iter()
            .find_map(|(execution, e)| match e {
                AgentEvent::Delegated(d) => {
                    assert_eq!(d.purpose, "look");
                    assert_eq!(d.subagent_name.as_deref(), Some("helper"));
                    assert_eq!(d.delegation_ref.as_deref(), Some("d"));
                    Some((*execution, d.child_execution_id))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(parent, AgentExecutionId::from_uuid(PARENT));
        let of_child: Vec<_> = run
            .events
            .iter()
            .filter(|(execution, _)| *execution == child)
            .map(|(_, e)| match e {
                AgentEvent::Started(_) => "started",
                AgentEvent::ToolCall(c) if c.policy_decision == PolicyDecision::Allowed => "ran",
                AgentEvent::ToolCall(_) => "denied",
                _ => "other",
            })
            .collect();
        // It never said that it finished, so it has no `AGENT_COMPLETED`.
        assert_eq!(of_child, ["started", "ran", "denied"]);
        let usage = run.output.usage.unwrap();
        assert_eq!((usage.subagents, usage.tool_calls), (1, 2));
        assert_eq!(usage.attribution, UsageAttribution::ParentTotalOnly);
    }

    #[test]
    fn a_child_ends_once_without_usage_and_a_refused_delegation_is_a_tool_call() {
        let agent = || call("d", "Agent", json!({"subagent_type": "helper"}));
        let done = run(&[
            agent(),
            delegation("d", "helper"),
            notification("d", "completed"),
            notification("d", "failed"),
            result_of("d", Some("accept"), false),
            success(),
        ]);
        let children: Vec<_> = done
            .events
            .iter()
            .filter(|(e, _)| *e != AgentExecutionId::from_uuid(PARENT))
            .filter_map(|(_, e)| match e {
                AgentEvent::Completed(c) => Some((c.status, c.usage.is_none())),
                _ => None,
            })
            .collect();
        assert_eq!(children, [(OutputStatus::Completed, true)]);
        for after in [vec![result_of("d", Some("reject"), true)], vec![]] {
            let mut messages = vec![agent()];
            messages.extend(after);
            messages.push(success());
            assert_eq!(run(&messages).calls().len(), 1);
        }
    }

    #[test]
    fn the_parent_ends_once_after_each_ending_and_only_if_it_started() {
        let endings: [(&[Value], i32, bool); 4] = [
            (&[], 0, false),
            (&[], 1, false),
            (&[success()], 0, true),
            (&[bash("a", BAD)], 0, false),
        ];
        for (messages, code, cancelled) in endings {
            let mut all = vec![init()];
            all.extend_from_slice(messages);
            let run = play(rules(|_| {}), &all, code, cancelled);
            let last = &run.events.last().unwrap().1;
            let AgentEvent::Completed(c) = last else {
                panic!("the last event of the adapter");
            };
            assert_eq!(c.status, run.output.status);
            let ends = run.events.iter();
            let ends = ends.filter(|(_, e)| matches!(e, AgentEvent::Completed(_)));
            assert_eq!(ends.count(), 1);
        }
        assert!(
            play(rules(|_| {}), &[success()], 0, false)
                .events
                .is_empty()
        );
    }

    #[test]
    fn a_turn_is_reported_at_least_2_s_after_the_start_or_the_last_one() {
        let turn = |id: &str| {
            json!({"type": "assistant", "parent_tool_use_id": null,
                "message": {"id": id, "content": []}})
        };
        let now = Instant::now();
        let mut translator = translator(rules(|_| {}), ROOMY, now);
        translator.line(&init(), now + PROGRESS_EVERY);
        let mut at = |id: &str, ms: u64| {
            translator.line(&turn(id), now + PROGRESS_EVERY + Duration::from_millis(ms));
            let sent = translator.take().into_iter().filter_map(|a| match a {
                Action::Send(_, AgentEvent::Progress(p)) => Some((p.turns, p.tool_calls)),
                _ => None,
            });
            sent.collect::<Vec<_>>()
        };
        assert!(at("1", 1999).is_empty());
        assert_eq!(at("2", 2000), [(Some(2), Some(0))]);
        assert!(at("3", 3999).is_empty());
        // The same message again is no new turn.
        assert!(at("3", 9000).is_empty());
        assert_eq!(at("4", 9000), [(Some(4), Some(0))]);
    }

    #[test]
    fn each_wrong_delegation_and_each_unknown_parent_is_a_breach() {
        let agent = || call("d", "Agent", json!({"subagent_type": "helper"}));
        let deep = {
            let mut m = delegation("d", "helper");
            m["spawn_depth"] = json!(2);
            m
        };
        let untyped = {
            let mut m = delegation("d", "helper");
            m.as_object_mut().unwrap().remove("subagent_type");
            m
        };
        // Each of these is refused and answered, so nothing else would end the run.
        let refused = |mut messages: Vec<Value>| {
            messages.extend([
                refusal("r"),
                result_of("r", Some("reject"), true),
                success(),
            ]);
            messages
        };
        let outside = vec![
            agent(),
            delegation("d", "helper"),
            of("d", bash("b", "echo approved")),
            result_of("b", Some("accept"), false),
        ];
        let cases: [(&str, Vec<Value>); 7] = [
            ("a child ran what only its parent may", outside),
            ("undeclared", vec![agent(), delegation("d", "other")]),
            ("no type", vec![agent(), untyped]),
            ("depth 2", vec![agent(), deep]),
            (
                "a child delegates",
                vec![
                    agent(),
                    delegation("d", "helper"),
                    of("d", call("e", "Agent", json!({}))),
                    // Refused and answered, so only the delegation itself is left to flag.
                    refusal("e"),
                    result_of("e", Some("reject"), true),
                    success(),
                ],
            ),
            (
                "unknown parent",
                refused(vec![of("z", call("r", "Read", json!({})))]),
            ),
            (
                "parent not yet accepted",
                refused(vec![agent(), of("d", call("r", "Read", json!({})))]),
            ),
        ];
        for (case, messages) in cases {
            let run = run(&messages);
            assert_eq!(run.code(), Some(ErrorCode::PolicyViolation), "{case}");
            assert!(run.killed, "{case}");
        }
        // A policy without delegation: the call is forbidden, so its task is a breach.
        let without = rules(|v| {
            v["tools"].as_array_mut().unwrap().pop();
            v["agentDefinition"]["subagents"] = json!([]);
        });
        let mut told = init();
        told["tools"] = json!(["Read", "Bash"]);
        let run = play(
            without,
            &[told, agent(), delegation("d", "helper")],
            0,
            false,
        );
        assert_eq!(run.code(), Some(ErrorCode::PolicyViolation));
    }

    #[test]
    fn init_is_checked_every_time() {
        let with = |key: &str, value: Value| {
            let mut m = init();
            m[key] = value;
            m
        };
        for (case, second) in [
            ("a tool", with("tools", json!(["Read", "WebFetch"]))),
            ("no list", with("tools", json!(null))),
            ("a server", with("mcp_servers", json!([{"name": "x"}]))),
            (
                "structured output without a schema",
                with("tools", json!([STRUCTURED])),
            ),
        ] {
            let run = run(&[second, success()]);
            assert_eq!(run.code(), Some(ErrorCode::PolicyViolation), "{case}");
        }
        for version in [json!("2.1.345"), json!("not a version"), json!(null)] {
            let old = with("claude_code_version", version.clone());
            let run = play(rules(|_| {}), &[old, success()], 0, false);
            assert_eq!(run.code(), Some(ErrorCode::RuntimeUnavailable), "{version}");
            assert!(run.killed, "{version}");
        }
        // Two good ones give one `AGENT_STARTED`.
        let run = run(&[init(), success()]);
        assert_eq!(run.code(), None);
        let started = run.events.iter();
        let started = started.filter(|(_, e)| matches!(e, AgentEvent::Started(_)));
        assert_eq!(started.count(), 1);
    }

    #[test]
    fn an_id_cannot_be_used_twice_and_a_result_needs_its_call() {
        for messages in [
            vec![
                bash("a", "echo approved"),
                bash("a", "echo approved"),
                success(),
            ],
            vec![result_of("z", Some("accept"), false)],
        ] {
            assert_eq!(run(&messages).code(), Some(ErrorCode::PolicyViolation));
        }
    }

    #[test]
    fn each_ending_has_its_code() {
        let failed = |fields: Value| {
            let mut m = json!({"type": "result", "subtype": "success", "is_error": true,
                "terminal_reason": "api_error"});
            m.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            m
        };
        let synthetic = |error: &str| {
            json!({"type": "assistant", "error": error,
                "message": {"model": "<synthetic>", "content": []}})
        };
        use ErrorCode::*;
        let cases: [(Vec<Value>, i32, ErrorCode); 10] = [
            (
                vec![failed(json!({"api_error_status": 401}))],
                1,
                CredentialUnavailable,
            ),
            (
                vec![synthetic("authentication_failed"), failed(json!({}))],
                1,
                CredentialUnavailable,
            ),
            (
                vec![failed(json!({"api_error_status": 529}))],
                1,
                ProviderUnavailable,
            ),
            (
                vec![synthetic("rate_limit"), failed(json!({}))],
                1,
                ProviderUnavailable,
            ),
            (
                vec![synthetic("model_not_found"), failed(json!({}))],
                1,
                InputInvalid,
            ),
            (
                vec![failed(json!({"subtype": "error_max_turns"}))],
                1,
                AgentNoResult,
            ),
            (
                vec![failed(json!({"subtype": "error_max_budget_usd"}))],
                1,
                AgentNoResult,
            ),
            (vec![failed(json!({}))], 1, ProtocolError),
            (vec![], 0, ProtocolError),
            (vec![], 1, FrameworkCrashed),
        ];
        for (messages, code, want) in cases {
            let mut all = vec![init()];
            all.extend(messages.iter().cloned());
            let run = play(rules(|_| {}), &all, code, false);
            let error = run.output.error.expect("an error");
            assert_eq!(error.code, want, "{messages:?}");
        }
        // Stopped by the worker: cancelled whatever the CLI prints, unless it was a breach.
        let stopped = play(rules(|_| {}), &[init(), success()], 0, true);
        assert_eq!(stopped.output.status, OutputStatus::Cancelled);
        assert!(stopped.output.error.is_none());
        let breach = play(rules(|_| {}), &[init(), bash("a", BAD)], 0, true);
        assert_eq!(breach.code(), Some(PolicyViolation));
        // A line that cannot be read ends the run.
        let now = Instant::now();
        let mut translator = translator(rules(|_| {}), ROOMY, now);
        translator.garbage();
        assert!(matches!(translator.take().as_slice(), [Action::Kill]));
        let (_, output) = translator.finish(exit(0), false, now);
        assert_eq!(output.error.unwrap().code, ProtocolError);
    }

    #[test]
    fn the_output_holds_the_result_and_the_totals() {
        let plain = run(&[success()]);
        assert_eq!(plain.output.result, Some(json!({"text": "done"})));
        let usage = plain.output.usage.unwrap();
        assert_eq!((usage.cost_micro_usd, usage.turns), (Some(2500), Some(2)));
        assert_eq!(usage.attribution, UsageAttribution::Exact);
        assert_eq!(usage.models[0].input_tokens, 3);

        let schema = || rules(|v| v["agentDefinition"]["outputSchema"] = json!({"type": "object"}));
        let mut given = success();
        given["structured_output"] = json!({"lines": 2});
        // The CLI's own tool: allowed with a schema, and no event.
        let messages = [
            init(),
            call("s", STRUCTURED, json!({"lines": 2})),
            result_of("s", None, false),
            given,
        ];
        let structured = play(schema(), &messages, 0, false);
        assert_eq!(structured.output.result, Some(json!({"lines": 2})));
        assert!(structured.calls().is_empty());
        let missing = play(schema(), &[init(), success()], 0, false);
        assert_eq!(missing.code(), Some(ErrorCode::AgentOutputInvalid));
    }

    #[test]
    fn nothing_of_the_agent_counts_before_init() {
        let task = delegation("d", "helper");
        for early in [bash("a", BAD), result_of("a", None, false), task, success()] {
            let run = play(rules(|_| {}), &[early.clone(), init(), success()], 0, false);
            assert_eq!(run.code(), Some(ErrorCode::ProtocolError), "{early}");
            assert!(run.killed, "{early}");
            assert!(run.events.is_empty(), "{early}");
        }
    }

    #[test]
    fn a_success_needs_exit_0_and_nothing_of_the_parent_after_it() {
        let text = json!({"type": "assistant", "parent_tool_use_id": null,
            "message": {"id": "m9", "content": []}});
        let with = |messages: &[Value], code: i32| {
            let mut all = vec![init()];
            all.extend_from_slice(messages);
            play(rules(|_| {}), &all, code, false)
        };
        let late = result_of("a", Some("accept"), false);
        let cases: [(&str, Vec<Value>, i32); 4] = [
            ("exit 1", vec![success()], 1),
            ("a new init", vec![success(), init()], 0),
            ("a parent message", vec![success(), text.clone()], 0),
            (
                "a parent tool result",
                vec![bash("a", "echo approved"), success(), late],
                0,
            ),
        ];
        for (case, messages, code) in cases {
            let run = with(&messages, code);
            let want = if code == 0 {
                ErrorCode::ProtocolError
            } else {
                ErrorCode::FrameworkCrashed
            };
            assert_eq!(run.code(), Some(want), "{case}");
            // The totals of the last `result` are still told.
            assert_eq!(run.output.usage.unwrap().models.len(), 1, "{case}");
        }
        // The second `result` ends the run, and the turns of both are added.
        let mut second = success();
        second["num_turns"] = json!(1);
        second["result"] = json!("second");
        second["modelUsage"]["m"]["inputTokens"] = json!(9);
        let run = with(&[success(), init(), text, second], 0);
        assert_eq!(run.output.result, Some(json!({"text": "second"})));
        let usage = run.output.usage.unwrap();
        assert_eq!((usage.turns, usage.models[0].input_tokens), (Some(3), 9));
    }

    #[test]
    fn an_error_of_the_provider_counts_for_the_parent_until_its_next_message() {
        let synthetic = json!({"type": "assistant", "error": "rate_limit",
            "message": {"model": "<synthetic>", "content": []}});
        let real = json!({"type": "assistant", "parent_tool_use_id": null,
            "message": {"id": "m9", "content": []}});
        let failed = json!({"type": "result", "subtype": "success", "is_error": true});
        let agent = call("d", "Agent", json!({}));
        let of_child = vec![
            agent,
            delegation("d", "helper"),
            of("d", synthetic.clone()),
            failed.clone(),
        ];
        let recovered = vec![synthetic.clone(), real.clone(), failed.clone()];
        let child_spoke = vec![synthetic, of("d", real), failed];
        for (messages, want) in [
            (of_child, ErrorCode::ProtocolError),
            (recovered, ErrorCode::ProtocolError),
            (child_spoke, ErrorCode::ProviderUnavailable),
        ] {
            let mut all = vec![init()];
            all.extend(messages);
            let run = play(rules(|_| {}), &all, 1, false);
            assert_eq!(run.code(), Some(want), "{all:?}");
        }
    }

    #[test]
    fn a_child_that_ends_closes_its_calls_first() {
        let ended = |last: Value| {
            run(&[
                call("d", "Agent", json!({})),
                delegation("d", "helper"),
                of("d", last),
                notification("d", "completed"),
                success(),
            ])
        };
        for (last, code, decision) in [
            (call("r", "Read", json!({})), None, PolicyDecision::Allowed),
            (
                bash("b", BAD),
                Some(ErrorCode::PolicyViolation),
                PolicyDecision::Denied,
            ),
        ] {
            let run = ended(last);
            assert_eq!(run.code(), code);
            let order: Vec<_> = run
                .events
                .iter()
                .filter(|(e, _)| *e != AgentExecutionId::from_uuid(PARENT))
                .filter_map(|(_, e)| match e {
                    AgentEvent::ToolCall(c) => Some(Some((c.policy_decision, c.outcome))),
                    AgentEvent::Completed(_) => Some(None),
                    _ => None,
                })
                .collect();
            assert_eq!(order, [Some((decision, ToolOutcome::Interrupted)), None]);
        }
    }

    #[test]
    fn two_calls_of_one_message_are_matched_by_id() {
        let both = json!({"type": "assistant", "parent_tool_use_id": null, "message": {"id": "m",
        "content": [
            {"type": "tool_use", "id": "a", "name": "Read", "input": {}},
            {"type": "tool_use", "id": "b", "name": "Bash", "input": {"command": BAD}},
        ]}});
        let run = run(&[
            both,
            refusal("b"),
            result_of("b", Some("reject"), true),
            result_of("a", Some("accept"), false),
            success(),
        ]);
        assert_eq!(run.code(), None);
        assert_eq!(
            run.calls(),
            [
                (PolicyDecision::Denied, ToolOutcome::Error),
                (PolicyDecision::Allowed, ToolOutcome::Completed)
            ]
        );
    }

    #[test]
    fn a_closed_call_keeps_no_arguments_and_only_a_delegation_keeps_a_description() {
        let now = Instant::now();
        let mut translator = started(now);
        let input = json!({"description": "look", "file_path": "a"});
        translator.line(&call("r", "Read", input.clone()), now);
        translator.line(&call("d", "Agent", input), now);
        assert_eq!(translator.calls[0].description, "");
        assert_eq!(translator.calls[1].description, "look");
        translator.line(&delegation("d", "helper"), now);
        // The delegate call has no event of its own; its arguments go all the same.
        translator.line(&result_of("r", Some("accept"), false), now);
        translator.line(&result_of("d", Some("accept"), false), now);
        assert!(translator.calls.iter().all(|c| c.arguments.is_empty()));
        assert!(translator.calls.iter().all(|c| c.description.is_empty()));
    }

    fn turn(id: usize) -> Value {
        json!({"type": "assistant", "parent_tool_use_id": null,
            "message": {"id": format!("m{id}"), "content": []}})
    }

    /// The lines of one message: the calls share its id, so they are one turn together.
    fn of_one_message(mut message: Value) -> Value {
        message["message"]["id"] = json!("m");
        message
    }

    #[test]
    fn endless_turns_and_endless_calls_end_at_the_limit_of_events() {
        let limits = Limits {
            events: 10,
            bytes: 1 << 20,
        };
        let turns: Vec<Value> = (0..50).map(turn).collect();
        let calls: Vec<Value> = (0..50)
            .map(|i| of_one_message(bash(&format!("c{i}"), "echo approved")))
            .collect();
        for messages in [turns, calls] {
            let now = Instant::now();
            let mut translator = translator(rules(|_| {}), limits, now);
            translator.line(&init(), now);
            for message in &messages {
                translator.line(message, now);
            }
            assert!(translator.turns.len() <= 10 && translator.calls.len() <= 10);
            assert!(translator.take().iter().any(|a| matches!(a, Action::Kill)));
            let (_, output) = translator.finish(exit(0), false, now);
            assert_eq!(output.error.unwrap().code, ErrorCode::LimitOutput);
        }
    }

    #[test]
    fn events_count_with_turns_and_calls_and_the_last_one_counts_too() {
        // `AGENT_STARTED`, one turn, one call, its event and `AGENT_COMPLETED`: five.
        let messages = [
            init(),
            bash("a", "echo approved"),
            result_of("a", Some("accept"), false),
            success(),
        ];
        let within = |events| {
            let limits = Limits {
                events,
                bytes: 1 << 20,
            };
            play_within(limits, rules(|_| {}), &messages, 0, false)
        };
        assert_eq!(within(5).code(), None);
        let over = within(4);
        assert_eq!(over.code(), Some(ErrorCode::LimitOutput));
        // Nothing is dropped: the call and the end are still told.
        assert_eq!(over.calls().len(), 1);
        assert!(matches!(
            over.events.last(),
            Some((_, AgentEvent::Completed(c))) if c.status == OutputStatus::Failed
        ));
    }

    #[test]
    fn the_bytes_of_the_events_are_counted_after_the_cut() {
        let big = |bytes: usize| {
            let mut answer = result_of("a", Some("accept"), false);
            answer["message"]["content"][0]["content"] = json!("x ".repeat(bytes / 2));
            [init(), bash("a", "echo approved"), answer, success()]
        };
        let within = |bytes, messages: &[Value]| {
            let limits = Limits {
                events: 1000,
                bytes,
            };
            play_within(limits, rules(|_| {}), messages, 0, false)
        };
        // 4 MiB of result is 8 KiB of event: an honest run passes.
        let honest = within(20_000, &big(4 << 20));
        assert_eq!(honest.code(), None);
        let cut = honest.events.iter().find_map(|(_, e)| match e {
            AgentEvent::ToolCall(c) => Some((c.result_excerpt.len(), c.truncated)),
            _ => None,
        });
        assert_eq!(cut, Some((8192, true)));
        let over = within(8_000, &big(16_000));
        assert_eq!(over.code(), Some(ErrorCode::LimitOutput));
        assert!(over.killed);
    }

    #[test]
    fn what_open_calls_hold_counts_towards_the_bytes_and_only_once() {
        let limits = Limits {
            events: 1000,
            bytes: 20_000,
        };
        let big = |i: usize| {
            let input = json!({"description": "d".repeat(3000), "prompt": "p".repeat(3000)});
            call(&format!("c{i}"), "Agent", input)
        };
        let now = Instant::now();
        let mut open = translator(rules(|_| {}), limits, now);
        open.line(&init(), now);
        for i in 0..50 {
            open.line(&big(i), now);
        }
        assert!(open.calls.len() < 5, "{}", open.calls.len());
        assert!(open.take().iter().any(|a| matches!(a, Action::Kill)));
        let failure = open.failure.as_ref().map(|f| f.code);
        assert_eq!(failure, Some(ErrorCode::LimitOutput));

        // Answered one by one, the same limit holds two such calls: each is counted once.
        let mut closed = translator(rules(|_| {}), limits, now);
        closed.line(&init(), now);
        for i in 0..2 {
            closed.line(&big(i), now);
            closed.line(&result_of(&format!("c{i}"), Some("accept"), false), now);
        }
        assert!(closed.failure.is_none());
        assert_eq!(closed.held, 0);
    }

    #[test]
    fn arguments_are_redacted_and_cut_when_the_call_opens_and_the_rules_see_all_of_them() {
        let long = "a".repeat(9000);
        let rules = rules(|v| v["permissions"][0]["target"] = json!(long));
        let now = Instant::now();
        let mut translator = translator(rules, ROOMY, now);
        translator.line(&init(), now);
        translator.line(&bash("a", &long), now);
        // A key that lies across the cut.
        let key = format!("sk-ant-{}", "k".repeat(40));
        let input = json!({"file_path": format!("{} {key}", "b".repeat(8192 - 30))});
        translator.line(&call("r", "Read", input), now);
        for open in &translator.calls {
            assert!(open.arguments.len() <= 8192 && !open.forbidden);
            assert!(!open.arguments.contains("sk-ant"));
        }
        translator.line(&result_of("a", Some("accept"), false), now);
        let sent = translator.take().into_iter().find_map(|a| match a {
            Action::Send(_, AgentEvent::ToolCall(c)) => Some((c.truncated, c.original_bytes)),
            _ => None,
        });
        // The command with its JSON around it, and the three bytes of the result.
        assert_eq!(sent, Some((true, Some(9000 + 14 + 3))));
    }

    /// The 17 recordings of the real CLI, against the policy of this module's tests. Seven of them
    /// hold an MCP server, a child of a child or a command that can never be allowed.
    #[test]
    fn each_recording_ends_with_its_code() {
        use ErrorCode::*;
        let cases = [
            ("success", None),
            ("forbidden-tool", None),
            ("json-schema", None),
            ("limit-max-turns", Some(AgentNoResult)),
            ("limit-max-budget", Some(AgentNoResult)),
            ("auth-failure-invalid-key", Some(CredentialUnavailable)),
            ("not-logged-in", Some(CredentialUnavailable)),
            ("rate-limit-429", Some(ProviderUnavailable)),
            ("subagent", None),
            ("subagent-forward-text", None),
            ("approval-denied", Some(PolicyViolation)),
            ("approval-held-15min", Some(PolicyViolation)),
            ("cancel-sigint", Some(PolicyViolation)),
            ("cancel-while-waiting-approval", Some(PolicyViolation)),
            ("mcp-tool-held-15min-heartbeat", Some(PolicyViolation)),
            ("nested-subagent", Some(PolicyViolation)),
            ("waiting-for-approval", Some(PolicyViolation)),
        ];
        let dir = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/recordings/claude-code/2.1.346"
        );
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), cases.len());
        let mut wrong = Vec::new();
        for (name, want) in cases {
            let messages: Vec<Value> = std::fs::read_to_string(format!("{dir}/{name}.jsonl"))
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            let rules = rules(|v| {
                let agents = ["helper", "outer", "inner"].map(|name| {
                    json!({"name": name, "description": "d", "prompt": "p", "tools": ["fs.read"]})
                });
                v["agentDefinition"]["subagents"] = json!(agents);
                if name == "json-schema" {
                    v["agentDefinition"]["outputSchema"] = json!({"type": "object"});
                }
            });
            let code = i32::from(
                messages
                    .iter()
                    .rfind(|m| m["type"] == "result")
                    .is_some_and(|r| r["is_error"] == true),
            );
            let run = play(rules, &messages, code, false);
            if run.code() != want {
                wrong.push(format!("{name}: {:?}", run.code()));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
