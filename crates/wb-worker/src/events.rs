//! Events of the worker stream: one writer numbers them from 1, redacts and cuts them, and builds
//! each with `PlatformEvent::new`, so that a wrong event cannot leave.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::Value;
use time::OffsetDateTime;
use tokio::sync::mpsc;
use uuid::Uuid;
use wb_domain::event::{
    AgentCompletedPayload, AgentDelegatedPayload, AgentStartedPayload, AgentToolCallPayload,
    EventEnvelope, EventPayload, EventSource, ExecutionProgressPayload, PlatformEvent, SourceType,
    StreamKind,
};
use wb_domain::ids::{AgentExecutionId, EventId};
use wb_proto::Message as _;
use wb_proto::convert::{event_to_proto, payload_from_json, payload_to_json};

use crate::ipc::{Frame, Ids, encode_frame};
use crate::redact::Redactor;

/// 06 section 10: one event, one excerpt, one error message (03 section 3.2).
const MAX_EVENT: usize = 64 * 1024;
const MAX_EXCERPT: usize = 8 * 1024;
const MAX_MESSAGE: usize = 2 * 1024;

/// What goes to the thread that writes stdout; `None` ends it.
pub type Out = mpsc::Sender<Option<Vec<u8>>>;

/// The only events an adapter can send. The runtime sends all `EXECUTION_*` that end a run.
pub enum AgentEvent {
    Started(AgentStartedPayload),
    ToolCall(AgentToolCallPayload),
    Delegated(AgentDelegatedPayload),
    Completed(AgentCompletedPayload),
    Progress(ExecutionProgressPayload),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Above 64 KiB after the cuts.
    TooLarge,
    /// `PlatformEvent::new` refused it, or stdout is gone.
    Invalid,
}

pub struct Events {
    ids: Ids,
    redactor: Arc<Redactor>,
    out: Out,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    sequence: u64,
    children: HashSet<AgentExecutionId>,
}

impl Events {
    pub fn new(ids: Ids, redactor: Arc<Redactor>, out: Out) -> Self {
        Self {
            ids,
            redactor,
            out,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// An event of the runtime, about the execution of the run.
    pub async fn runtime(&self, payload: EventPayload) -> Result<(), Refused> {
        let sent = self
            .emit(self.ids.execution, SourceType::Worker, payload)
            .await;
        if sent.is_err() {
            crate::log("an event of the runtime was refused and is not sent");
        }
        sent
    }

    pub async fn emit(
        &self,
        execution: AgentExecutionId,
        source: SourceType,
        payload: EventPayload,
    ) -> Result<(), Refused> {
        let payload = clean(&self.redactor, payload)?;
        // Room first, the number after: the order on the pipe is the order of the numbers.
        let room = self.out.reserve().await.map_err(|_| Refused::Invalid)?;
        let mut state = self.state();
        let ids = &self.ids;
        let envelope = EventEnvelope {
            event_id: EventId::from_uuid(Uuid::now_v7()),
            event_type: payload.event_type(),
            schema_version: 1,
            organization_id: ids.organization,
            workspace_id: Some(ids.workspace),
            project_id: Some(ids.project),
            workflow_run_id: Some(ids.run),
            task_id: Some(ids.task),
            execution_id: Some(execution),
            node_id: Some(ids.node),
            worker_id: Some(ids.worker),
            stream_id: ids.stream,
            sequence: state.sequence + 1,
            fence: Some(ids.fence),
            occurred_at: OffsetDateTime::now_utc(),
            recorded_at: None,
            source: EventSource {
                kind: source,
                // 06 section 2: an event of the agent names its execution.
                id: match source {
                    SourceType::Agent => execution.to_string(),
                    _ => ids.worker.to_string(),
                },
            },
            correlation_id: ids.run.as_uuid(),
            causation_id: None,
        };
        let event = PlatformEvent::new(envelope, payload, StreamKind::Worker)
            .map_err(|_| Refused::Invalid)?;
        let wire = event_to_proto(&event);
        if wire.encoded_len() > MAX_EVENT {
            return Err(Refused::TooLarge);
        }
        state.sequence += 1;
        room.send(Some(encode_frame(Frame::Event(wire))));
        Ok(())
    }
}

/// Redacts every string, then cuts the long ones; in this order, or a cut secret would pass.
fn clean(redactor: &Redactor, payload: EventPayload) -> Result<EventPayload, Refused> {
    let event_type = payload.event_type();
    let mut value = payload_to_json(&payload);
    redactor.json(&mut value);
    let mut payload = payload_from_json(event_type, value).map_err(|_| Refused::Invalid)?;
    match &mut payload {
        EventPayload::AgentToolCall(p) => {
            let whole = (p.arguments_excerpt.len() + p.result_excerpt.len()) as u64;
            let cut_arguments = cut(&mut p.arguments_excerpt, MAX_EXCERPT);
            let cut_result = cut(&mut p.result_excerpt, MAX_EXCERPT);
            if cut_arguments || cut_result {
                p.truncated = true;
                p.original_bytes.get_or_insert(whole);
            }
        }
        EventPayload::AgentDelegated(p) => {
            cut(&mut p.purpose, MAX_EXCERPT);
        }
        EventPayload::ExecutionFailed(p) => {
            cut(&mut p.error.message, MAX_MESSAGE);
        }
        _ => {}
    }
    Ok(payload)
}

/// Redacts, then cuts to the limit of an excerpt; true when it cut.
pub fn excerpt(redactor: &Redactor, text: &mut String) -> bool {
    if let Cow::Owned(clean) = redactor.text(text) {
        *text = clean;
    }
    cut(text, MAX_EXCERPT)
}

fn bytes_of_strings(value: &Value) -> usize {
    match value {
        Value::String(s) => s.len(),
        Value::Array(a) => a.iter().map(bytes_of_strings).sum(),
        Value::Object(o) => o.iter().map(|(k, v)| k.len() + bytes_of_strings(v)).sum(),
        Value::Null | Value::Bool(_) | Value::Number(_) => 0,
    }
}

impl AgentEvent {
    fn payload(self) -> EventPayload {
        match self {
            Self::Started(p) => EventPayload::AgentStarted(p),
            Self::ToolCall(p) => EventPayload::AgentToolCall(p),
            Self::Delegated(p) => EventPayload::AgentDelegated(p),
            Self::Completed(p) => EventPayload::AgentCompleted(p),
            Self::Progress(p) => EventPayload::ExecutionProgress(p),
        }
    }

    /// Makes it what will leave, redacted and cut, so that it can wait in a queue. Gives the bytes
    /// of its strings: any encoding of the event holds them, so a count of these is never above
    /// the daemon's count of the same event. A payload that cannot be cleaned stays as it is, and
    /// the writer refuses it with a log line.
    pub fn clean(&mut self, redactor: &Redactor) -> usize {
        let copy = match self {
            Self::Started(p) => Self::Started(p.clone()),
            Self::ToolCall(p) => Self::ToolCall(p.clone()),
            Self::Delegated(p) => Self::Delegated(p.clone()),
            Self::Completed(p) => Self::Completed(p.clone()),
            Self::Progress(p) => Self::Progress(p.clone()),
        };
        if let Ok(cleaned) = clean(redactor, copy.payload()) {
            match (&mut *self, cleaned) {
                (Self::Started(p), EventPayload::AgentStarted(c)) => *p = c,
                (Self::ToolCall(p), EventPayload::AgentToolCall(c)) => *p = c,
                (Self::Delegated(p), EventPayload::AgentDelegated(c)) => *p = c,
                (Self::Completed(p), EventPayload::AgentCompleted(c)) => *p = c,
                (Self::Progress(p), EventPayload::ExecutionProgress(c)) => *p = c,
                _ => {}
            }
        }
        let payload = match self {
            Self::Started(p) => EventPayload::AgentStarted(p.clone()),
            Self::ToolCall(p) => EventPayload::AgentToolCall(p.clone()),
            Self::Delegated(p) => EventPayload::AgentDelegated(p.clone()),
            Self::Completed(p) => EventPayload::AgentCompleted(p.clone()),
            Self::Progress(p) => EventPayload::ExecutionProgress(p.clone()),
        };
        bytes_of_strings(&payload_to_json(&payload))
    }
}

/// Cuts at a character boundary. True when it cut.
fn cut(text: &mut String, max: usize) -> bool {
    if text.len() <= max {
        return false;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    true
}

pub struct EventSink(Arc<Events>);

impl EventSink {
    pub fn new(events: Arc<Events>) -> Self {
        Self(events)
    }

    /// `execution`: the parent, or a child announced before with `Delegated`.
    pub async fn send(&self, execution: AgentExecutionId, event: AgentEvent) {
        let events = &self.0;
        if execution != events.ids.execution && !events.state().children.contains(&execution) {
            crate::log("an event of an execution nobody announced is not sent");
            return;
        }
        let mut child = None;
        if let AgentEvent::Delegated(p) = &event {
            child = Some(p.child_execution_id);
        }
        let payload = event.payload();
        match events.emit(execution, SourceType::Agent, payload).await {
            Ok(()) => events.state().children.extend(child),
            Err(_) => crate::log("an event of the adapter was refused and is not sent"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{events, frames};
    use wb_domain::event::{ExecutionError, ExecutionFailedPayload, PolicyDecision, ToolOutcome};

    fn call(arguments: String) -> AgentToolCallPayload {
        AgentToolCallPayload {
            tool_name: "fs.read".into(),
            arguments_excerpt: arguments,
            result_excerpt: "ok".into(),
            truncated: false,
            original_bytes: None,
            policy_decision: PolicyDecision::Allowed,
            outcome: ToolOutcome::Completed,
            duration_ms: 1,
        }
    }

    #[tokio::test]
    async fn events_are_numbered_without_a_gap_and_an_unannounced_child_is_dropped() {
        let (events, mut out) = events(Redactor::new(None));
        let parent = events.ids.execution;
        let child = AgentExecutionId::from_uuid(Uuid::from_u128(77));
        let sink = EventSink::new(events);
        sink.send(child, AgentEvent::ToolCall(call("a".into())))
            .await;
        sink.send(parent, AgentEvent::ToolCall(call("a".into())))
            .await;
        sink.send(
            parent,
            AgentEvent::Delegated(AgentDelegatedPayload {
                child_execution_id: child,
                parent_execution_id: parent,
                purpose: "p".repeat(MAX_EXCERPT + 1),
                subagent_name: None,
                delegation_ref: None,
            }),
        )
        .await;
        sink.send(child, AgentEvent::ToolCall(call("b".into())))
            .await;
        let sent = frames(&mut out);
        let numbers: Vec<_> = sent.iter().map(|e| e.envelope().sequence).collect();
        assert_eq!(numbers, [1, 2, 3]);
        assert_eq!(sent[2].envelope().execution_id, Some(child));
        assert!(
            sent.iter()
                .all(|e| e.envelope().source.kind == SourceType::Agent)
        );
        assert_eq!(sent[2].envelope().source.id, child.to_string());
        let EventPayload::AgentDelegated(d) = sent[1].payload() else {
            panic!("not a delegation")
        };
        assert_eq!(d.purpose.len(), MAX_EXCERPT);
    }

    #[tokio::test]
    async fn a_payload_is_redacted_before_it_is_cut() {
        let (events, mut out) = events(Redactor::new(None));
        let key = format!("sk-ant-{}", "k".repeat(40));
        // The key lies across the cut: cut first, its front would pass as ordinary text.
        let long = format!("{} {key}", "a".repeat(MAX_EXCERPT - 10));
        let payload = EventPayload::AgentToolCall(call(long));
        let done = events
            .emit(events.ids.execution, SourceType::Agent, payload)
            .await;
        assert!(done.is_ok());
        let failed = EventPayload::ExecutionFailed(ExecutionFailedPayload {
            error: ExecutionError {
                code: "framework.crashed".into(),
                message: format!("{key}{}", "é".repeat(MAX_MESSAGE)),
            },
            worker_spawned: None,
            final_worker_seq: None,
            exit_code: None,
            signal: None,
            reason: None,
        });
        assert!(events.runtime(failed).await.is_ok());
        let sent = frames(&mut out);
        let EventPayload::AgentToolCall(p) = sent[0].payload() else {
            panic!("not a tool call")
        };
        assert!(
            !p.arguments_excerpt.contains("sk-ant"),
            "{}",
            p.arguments_excerpt
        );
        assert_eq!(p.arguments_excerpt.len(), MAX_EXCERPT);
        assert!(p.truncated && p.original_bytes.is_some());
        let EventPayload::ExecutionFailed(p) = sent[1].payload() else {
            panic!("not a failure")
        };
        assert!(p.error.message.starts_with("[REDACTED:anthropic-key]"));
        assert!(p.error.message.len() <= MAX_MESSAGE);
        assert_eq!(sent[1].envelope().source.kind, SourceType::Worker);
    }

    #[tokio::test]
    async fn an_event_above_the_limit_takes_no_number() {
        let (events, mut out) = events(Redactor::new(None));
        let big = EventPayload::AgentStarted(AgentStartedPayload {
            cli_version: "v".repeat(MAX_EVENT),
            model: "m".into(),
            capabilities: Vec::new(),
        });
        let execution = events.ids.execution;
        let refused = events.emit(execution, SourceType::Agent, big).await;
        assert!(refused == Err(Refused::TooLarge));
        let small = EventPayload::AgentToolCall(call("a".into()));
        assert!(events.runtime(small).await.is_ok());
        assert_eq!(frames(&mut out)[0].envelope().sequence, 1);
    }
}
