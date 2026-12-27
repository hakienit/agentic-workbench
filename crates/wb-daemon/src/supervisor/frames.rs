//! The checks of the events of one worker (docs/specs/WB-010-tasks.md 10.6, 04 section 4.3): the
//! worker runs beside the agent and is not trusted.

use std::collections::{BTreeSet, HashSet};

use uuid::Uuid;
use wb_domain::event::{
    EventPayload, EventType, EvidenceCreatedPayload, PlatformEvent, SourceType, StreamKind,
};
use wb_domain::redact::Redactor;
use wb_proto::Message as _;
use wb_proto::convert::{event_from_proto, event_to_proto, payload_from_json, payload_to_json};
use wb_proto::pb;

use super::journal::Entry;

/// The largest event (06 section 10).
pub const EVENT_MAX: usize = 64 * 1024;
/// The allowance of the events that do not count against the policy: the 10,000 entries of the
/// worker's scan and its two files, and their bytes with the start and the end event.
const EVIDENCE_MAX: u64 = 10_002;
const OWN_BYTES_MAX: u64 = 32 << 20;
pub const RESULT: &str = "result.json";

#[derive(Debug, PartialEq, Eq)]
pub enum Broken {
    /// The rule, in fixed words.
    Protocol(&'static str),
    /// A limit of the policy or of the allowance.
    Limit,
}

/// An event that passed, redacted.
#[derive(Debug)]
pub struct Good {
    pub event: pb::PlatformEvent,
    pub event_type: EventType,
    /// As announced: the path that names the file in `out/`.
    pub evidence: Option<EvidenceCreatedPayload>,
}

impl Good {
    pub fn ends(&self) -> bool {
        ends(self.event_type)
    }
}

fn ends(t: EventType) -> bool {
    matches!(
        t,
        EventType::ExecutionCompleted | EventType::ExecutionFailed | EventType::ExecutionCancelled
    )
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Counts {
    pub events: u64,
    pub bytes: u64,
    pub evidence: u64,
    pub own_bytes: u64,
}

pub struct Check {
    entry: Entry,
    max_events: u64,
    max_bytes: u64,
    /// The number of the last event that passed.
    pub last: u64,
    pub counts: Counts,
    ended: bool,
    children: BTreeSet<Uuid>,
    /// Of the events that passed: at most `maxEvents` and the allowance.
    ids: HashSet<Uuid>,
    paths: HashSet<String>,
}

impl Check {
    pub fn new(entry: Entry, max_events: u64, max_bytes: u64) -> Check {
        Check {
            entry,
            max_events,
            max_bytes,
            last: 0,
            counts: Counts::default(),
            ended: false,
            children: BTreeSet::new(),
            ids: HashSet::new(),
            paths: HashSet::new(),
        }
    }

    /// `taken`: a command of this node has named the execution.
    pub fn event(
        &mut self,
        raw: pb::PlatformEvent,
        redactor: &Redactor,
        taken: &dyn Fn(Uuid) -> bool,
    ) -> Result<Good, Broken> {
        let broken = |rule| Err(Broken::Protocol(rule));
        if raw.encoded_len() > EVENT_MAX {
            return broken("an event above 64 KiB");
        }
        let Ok(event) = event_from_proto(raw, StreamKind::Worker) else {
            return broken("an event that is not a worker event");
        };
        let v = event.envelope().clone();
        let e = &self.entry;
        if v.sequence != self.last + 1 {
            return broken("the number");
        }
        let same = v.stream_id.as_uuid() == e.stream
            && v.worker_id.map(|i| i.as_uuid()) == Some(e.worker)
            && v.node_id.map(|i| i.as_uuid()) == Some(e.node)
            && v.workflow_run_id.map(|i| i.as_uuid()) == Some(e.correlation)
            && v.correlation_id == e.correlation
            && v.fence == Some(e.fence)
            && v.organization_id.as_uuid() == e.organization
            && v.workspace_id.map(|i| i.as_uuid()) == Some(e.workspace)
            && v.project_id.map(|i| i.as_uuid()) == Some(e.project)
            && v.task_id.map(|i| i.as_uuid()) == Some(e.task);
        if !same {
            return broken("an id or the fence");
        }
        let event_id = v.event_id.as_uuid();
        if self.ids.contains(&event_id) {
            return broken("an event id twice");
        }
        let Some(execution) = v.execution_id.map(|i| i.as_uuid()) else {
            return broken("the execution");
        };
        let parent = execution == e.execution;
        if !parent && !self.children.contains(&execution) {
            return broken("the execution");
        }
        use EventType as T;
        let (kind, source_id) = match v.event_type {
            T::ExecutionStarted
            | T::ExecutionCompleted
            | T::ExecutionFailed
            | T::ExecutionCancelled
            | T::EvidenceCreated
                if parent =>
            {
                (SourceType::Worker, e.worker)
            }
            T::AgentStarted
            | T::AgentToolCall
            | T::AgentDelegated
            | T::AgentCompleted
            | T::ExecutionProgress => (SourceType::Agent, execution),
            // Approvals come with M5.
            _ => return broken("the event type"),
        };
        if v.source.kind != kind || v.source.id != source_id.to_string() {
            return broken("the source");
        }
        let first_ok = match (self.last, v.event_type) {
            (0, T::ExecutionStarted | T::ExecutionFailed) => true,
            (0, _) | (_, T::ExecutionStarted) => false,
            _ => !self.ended,
        };
        if !first_ok {
            return broken("the order of start and end");
        }
        let mut child = None;
        let mut evidence = None;
        match event.payload() {
            EventPayload::ExecutionProgress(p)
                if p.host.is_some() || p.port.is_some() || p.denials.is_some() =>
            {
                return broken("a field of the daemon");
            }
            EventPayload::EvidenceCreated(p) => {
                if self.paths.contains(&p.logical_path) {
                    return broken("a logical path twice");
                }
                evidence = Some(p.clone());
            }
            EventPayload::AgentDelegated(p) => {
                let id = p.child_execution_id.as_uuid();
                if !parent
                    || p.parent_execution_id.as_uuid() != e.execution
                    || id == e.execution
                    || self.children.contains(&id)
                    || taken(id)
                {
                    return broken("the delegation");
                }
                child = Some(id);
            }
            _ => {}
        }

        let event_type = v.event_type;
        let event = self.redacted(event, redactor)?;
        // What is stored, whatever its type: redaction can make it longer.
        if event.encoded_len() > EVENT_MAX {
            return broken("an event above 64 KiB after redaction");
        }
        let bytes = event.encoded_len() as u64;
        let mut counts = self.counts;
        if matches!(event_type, T::ExecutionStarted | T::EvidenceCreated) || ends(event_type) {
            counts.evidence += u64::from(event_type == T::EvidenceCreated);
            counts.own_bytes += bytes;
        } else {
            counts.events += 1;
            counts.bytes += bytes;
        }
        if counts.events > self.max_events
            || counts.bytes > self.max_bytes
            || counts.evidence > EVIDENCE_MAX
            || counts.own_bytes > OWN_BYTES_MAX
        {
            return Err(Broken::Limit);
        }

        self.counts = counts;
        self.last += 1;
        self.ended |= ends(event_type);
        self.children.extend(child);
        self.ids.insert(event_id);
        if let Some(p) = &evidence {
            self.paths.insert(p.logical_path.clone());
        }
        Ok(Good {
            event,
            event_type,
            evidence,
        })
    }

    /// Every string and key of the payload, then the conversion again.
    fn redacted(
        &self,
        event: PlatformEvent,
        redactor: &Redactor,
    ) -> Result<pb::PlatformEvent, Broken> {
        let mut json = payload_to_json(event.payload());
        let before = json.clone();
        redactor.json(&mut json);
        let changed = json != before;
        let out = event_to_proto(&event);
        if !changed && out.encoded_len() <= EVENT_MAX {
            return Ok(out);
        }
        let again = |payload: EventPayload| {
            PlatformEvent::new(event.envelope().clone(), payload, StreamKind::Worker)
                .map(|e| event_to_proto(&e))
                .map_err(|_| Broken::Protocol("an event that redaction broke"))
        };
        let t = event.envelope().event_type;
        let payload = payload_from_json(t, json)
            .map_err(|_| Broken::Protocol("an event that redaction broke"))?;
        let out = again(payload.clone())?;
        match payload {
            // 03 section 3.2: the whole result is in `result.json`. The key `sha256` is left out
            // (ADR-0033 point 13): the hash stays in `EVIDENCE_CREATED` and the evidence row.
            EventPayload::ExecutionCompleted(mut completed) if out.encoded_len() > EVENT_MAX => {
                let mut reference = serde_json::json!({"truncated": true});
                if self.paths.contains(RESULT) {
                    reference["evidencePath"] = RESULT.into();
                }
                completed.output = reference;
                again(EventPayload::ExecutionCompleted(completed))
            }
            _ => Ok(out),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::supervisor::testing::{Events, child};

    const SECRET: &str = "s3cret-value-0123";

    fn redactor() -> Redactor {
        Redactor::with_secrets(vec![("test".into(), SECRET.into())]).unwrap()
    }

    fn check(events: &Events) -> Check {
        Check::new(events.entry, 100, 1 << 20)
    }

    fn feed(check: &mut Check, event: pb::PlatformEvent) -> Result<Good, Broken> {
        check.event(event, &redactor(), &|id| id == child(9))
    }

    fn rule(result: Result<Good, Broken>) -> &'static str {
        match result {
            Err(Broken::Protocol(rule)) => rule,
            Err(Broken::Limit) => "limit",
            Ok(_) => "passed",
        }
    }

    #[test]
    fn an_event_id_twice_is_refused() {
        let mut events = Events::new();
        let mut check = check(&events);
        let first = events.started();
        let mut again = events.progress();
        again.event_id.clone_from(&first.event_id);
        feed(&mut check, first).unwrap();
        assert_eq!(rule(feed(&mut check, again)), "an event id twice");
    }

    /// A worker can do this on purpose: the event passes, and its redacted form does not fit.
    #[test]
    fn an_event_that_redaction_grows_above_64_kib_is_a_broken_rule() {
        let name = "a-secret-with-a-name-that-is-long-enough-to-grow";
        let redactor = Redactor::with_secrets(vec![(name.into(), SECRET.into())]).unwrap();
        let mut events = Events::new();
        let mut check = check(&events);
        check
            .event(events.started(), &redactor, &|_| false)
            .unwrap();
        let text = format!("{SECRET} ").repeat(2_000);
        let call = events.tool_call(events.entry.execution, &text);
        assert!(call.encoded_len() <= EVENT_MAX);
        let result = check.event(call, &redactor, &|_| false);
        assert_eq!(rule(result), "an event above 64 KiB after redaction");
    }

    #[test]
    fn a_whole_run_passes() {
        let mut events = Events::new();
        let mut check = check(&events);
        let run = [
            events.started(),
            events.delegated(child(1)),
            events.tool_call(child(1), "x"),
            events.progress(),
            events.evidence("result.json", "r"),
            events.completed(json!({"ok": true})),
        ];
        for event in run {
            let good = feed(&mut check, event).unwrap();
            assert_eq!(good.event.stream_id, events.entry.stream.to_string());
        }
        assert_eq!(check.last, 6);
        assert_eq!((check.counts.events, check.counts.evidence), (3, 1));
    }

    #[test]
    fn a_failure_alone_is_a_whole_run() {
        let mut events = Events::new();
        let mut check = check(&events);
        assert!(feed(&mut check, events.failed()).unwrap().ends());
        let next = events.progress();
        assert_eq!(rule(feed(&mut check, next)), "the order of start and end");
    }

    /// Each change of a correct second event is refused, and a refused event takes no number.
    #[test]
    fn every_id_of_the_envelope_and_the_number_are_checked() {
        let other = Uuid::from_u128(0xdead).to_string();
        type Change = fn(&mut pb::PlatformEvent, String);
        let changes: [(Change, &str); 12] = [
            (|e, _| e.sequence += 1, "the number"),
            (|e, _| e.sequence -= 1, "the number"),
            (|e, o| e.stream_id = o, "an id or the fence"),
            (|e, o| e.worker_id = Some(o), "an id or the fence"),
            (|e, o| e.node_id = Some(o), "an id or the fence"),
            (|e, _| e.fence = Some(2), "an id or the fence"),
            (|e, o| e.organization_id = o, "an id or the fence"),
            (|e, o| e.workspace_id = Some(o), "an id or the fence"),
            (|e, o| e.project_id = Some(o), "an id or the fence"),
            (|e, o| e.task_id = Some(o), "an id or the fence"),
            (
                |e, o| {
                    e.workflow_run_id = Some(o.clone());
                    e.correlation_id = o;
                },
                "an id or the fence",
            ),
            (|e, o| e.execution_id = Some(o), "the execution"),
        ];
        let mut events = Events::new();
        let mut check = check(&events);
        feed(&mut check, events.started()).unwrap();
        let good = events.tool_call(events.parent(), "x");
        for (change, expected) in changes {
            let mut event = good.clone();
            change(&mut event, other.clone());
            assert_eq!(rule(feed(&mut check, event)), expected);
        }
        assert_eq!(rule(feed(&mut check, good)), "passed");
    }

    #[test]
    fn each_source_rule() {
        let mut events = Events::new();
        let mut check = check(&events);
        feed(&mut check, events.started()).unwrap();
        feed(&mut check, events.delegated(child(1))).unwrap();
        let source = |mut e: pb::PlatformEvent, kind: &str, id: String| {
            e.source = Some(pb::EventSource {
                r#type: kind.into(),
                id,
            });
            e
        };
        let worker = events.entry.worker.to_string();
        let parent = events.parent();
        // All of these carry the number 3, which no refused event takes.
        let mut third = |make: fn(&mut Events) -> pb::PlatformEvent| {
            events.next = 3;
            make(&mut events)
        };
        let call: fn(&mut Events) -> pb::PlatformEvent = |e| e.tool_call(child(1), "x");
        let evidence: fn(&mut Events) -> pb::PlatformEvent = |e| e.evidence("a", "a");
        // An agent event: source agent, its own execution.
        for bad in [
            source(third(call), "worker", worker.clone()),
            source(third(call), "agent", parent.to_string()),
            source(third(Events::progress), "worker", worker.clone()),
        ] {
            assert_eq!(rule(feed(&mut check, bad)), "the source");
        }
        // A worker event: source worker, this worker, the parent.
        for (kind, id) in [
            ("agent", parent.to_string()),
            ("worker", parent.to_string()),
        ] {
            let bad = source(third(evidence), kind, id);
            assert_eq!(rule(feed(&mut check, bad)), "the source");
        }
        let bad = source(third(evidence), "daemon", worker.clone());
        assert_eq!(
            rule(feed(&mut check, bad)),
            "an event that is not a worker event"
        );
        let mut of_child = third(evidence);
        of_child.execution_id = Some(child(1).to_string());
        assert_eq!(rule(feed(&mut check, of_child)), "the event type");
    }

    #[test]
    fn a_child_is_new_and_not_an_execution_of_this_node() {
        let mut events = Events::new();
        let mut check = check(&events);
        feed(&mut check, events.started()).unwrap();
        // 9 is in `commands.log`; the parent is not a child of itself.
        for bad in [child(9), events.parent()] {
            let event = events.delegated(bad);
            events.next -= 1;
            assert_eq!(rule(feed(&mut check, event)), "the delegation");
        }
        feed(&mut check, events.delegated(child(1))).unwrap();
        let twice = events.delegated(child(1));
        assert_eq!(rule(feed(&mut check, twice)), "the delegation");
    }

    #[test]
    fn daemon_only_fields_a_second_start_and_a_second_path_are_refused() {
        let mut events = Events::new();
        let mut check = check(&events);
        let early = events.progress();
        assert_eq!(rule(feed(&mut check, early)), "the order of start and end");
        events.next = 1;
        feed(&mut check, events.started()).unwrap();
        let again = events.started();
        assert_eq!(rule(feed(&mut check, again)), "the order of start and end");
        events.next = 2;
        for field in 0..3 {
            let mut event = events.progress();
            events.next -= 1;
            let Some(pb::platform_event::Payload::ExecutionProgress(p)) = &mut event.payload else {
                panic!("not progress");
            };
            match field {
                0 => p.host = Some("h".into()),
                1 => p.port = Some(1),
                _ => p.denials = Some(1),
            }
            assert_eq!(rule(feed(&mut check, event)), "a field of the daemon");
        }
        feed(&mut check, events.evidence("a", "a")).unwrap();
        let twice = events.evidence("a", "b");
        assert_eq!(rule(feed(&mut check, twice)), "a logical path twice");
    }

    #[test]
    fn the_exact_limit_passes_and_one_above_does_not() {
        let mut events = Events::new();
        let mut check = Check::new(events.entry, 2, 1 << 20);
        feed(&mut check, events.started()).unwrap();
        feed(&mut check, events.progress()).unwrap();
        feed(&mut check, events.evidence("a", "a")).unwrap();
        feed(&mut check, events.progress()).unwrap();
        let above = events.progress();
        events.next -= 1;
        assert_eq!(rule(feed(&mut check, above)), "limit");
        // Evidence and the end event do not count.
        feed(&mut check, events.evidence("b", "b")).unwrap();
        feed(&mut check, events.completed(json!(1))).unwrap();

        // Bytes: exactly the size of one event, and one byte less.
        let mut events = Events::new();
        let (start, one) = (events.started(), events.progress());
        let mut roomy = Check::new(events.entry, 100, 1 << 20);
        feed(&mut roomy, start.clone()).unwrap();
        let size = feed(&mut roomy, one.clone()).unwrap().event.encoded_len() as u64;
        for (max, expected) in [(size, "passed"), (size - 1, "limit")] {
            let mut check = Check::new(events.entry, 100, max);
            feed(&mut check, start.clone()).unwrap();
            assert_eq!(rule(feed(&mut check, one.clone())), expected);
        }
    }

    #[test]
    fn the_events_outside_the_count_have_their_own_allowance() {
        let mut events = Events::new();
        let mut check = check(&events);
        feed(&mut check, events.started()).unwrap();
        check.counts.evidence = EVIDENCE_MAX - 1;
        feed(&mut check, events.evidence("a", "a")).unwrap();
        let above = events.evidence("b", "b");
        events.next -= 1;
        assert_eq!(rule(feed(&mut check, above)), "limit");
        check.counts.own_bytes = OWN_BYTES_MAX;
        assert_eq!(rule(feed(&mut check, events.failed())), "limit");
    }

    #[test]
    fn a_secret_leaves_every_string_and_the_path_of_the_file_is_kept() {
        let mut events = Events::new();
        let mut check = check(&events);
        feed(&mut check, events.started()).unwrap();
        let good = feed(&mut check, events.tool_call(events.parent(), SECRET)).unwrap();
        assert!(!format!("{:?}", good.event).contains(SECRET));
        let path = format!("logs/{SECRET}.txt");
        let good = feed(&mut check, events.evidence(&path, "a")).unwrap();
        assert!(!format!("{:?}", good.event).contains(SECRET));
        assert_eq!(good.evidence.unwrap().logical_path, path);
    }

    /// Redaction makes the event larger than 64 KiB. `announced`: the worker announced `result.json`.
    /// Returns the `output` of the event that passed, and the `EVIDENCE_CREATED` of `result.json`.
    fn grown_completed(announced: bool) -> (Value, Option<pb::PlatformEvent>) {
        let mut events = Events::new();
        let mut check = Check::new(events.entry, 100, 1 << 20);
        feed(&mut check, events.started()).unwrap();
        // The event that `feed` returned, not the one the test built.
        let evidence = announced.then(|| {
            let sent = events.evidence_of("result.json", &"ab".repeat(32), 1);
            feed(&mut check, sent).unwrap().event
        });
        // A short secret grows into `[REDACTED:a-long-label]`.
        let redactor = Redactor::with_secrets(vec![("l".repeat(200), "abcdefgh".into())]).unwrap();
        let event = events.completed(Value::String("abcdefgh ".repeat(6000)));
        let good = check.event(event, &redactor, &|_| false).unwrap();
        assert!(good.event.encoded_len() <= EVENT_MAX);
        let Some(pb::platform_event::Payload::ExecutionCompleted(p)) = &good.event.payload else {
            panic!("not completed");
        };
        (serde_json::to_value(&p.output).unwrap(), evidence)
    }

    #[test]
    fn a_completed_output_that_grows_too_large_becomes_a_reference() {
        let (output, evidence) = grown_completed(true);
        assert_eq!(
            output,
            json!({"evidencePath": "result.json", "truncated": true})
        );
        // The hash stays in the `EVIDENCE_CREATED` of `result.json`, and only there.
        let Some(pb::platform_event::Payload::EvidenceCreated(e)) = evidence.unwrap().payload
        else {
            panic!("not evidence");
        };
        assert_eq!(e.sha256, "ab".repeat(32));
    }

    #[test]
    fn a_completed_output_that_stays_small_is_kept() {
        let mut events = Events::new();
        let mut check = check(&events);
        feed(&mut check, events.started()).unwrap();
        let good = feed(&mut check, events.completed(json!({"text": "done"}))).unwrap();
        let Some(pb::platform_event::Payload::ExecutionCompleted(p)) = &good.event.payload else {
            panic!("not completed");
        };
        assert_eq!(
            serde_json::to_value(&p.output).unwrap(),
            json!({"text": "done"})
        );
    }

    /// A control: the old code passes it too.
    #[test]
    fn a_grown_output_without_result_json_is_only_truncated() {
        assert_eq!(grown_completed(false).0, json!({"truncated": true}));
    }

    #[test]
    fn an_event_above_64_kib_is_refused() {
        let mut events = Events::new();
        let mut check = check(&events);
        feed(&mut check, events.started()).unwrap();
        let big = events.completed(Value::String("x".repeat(EVENT_MAX)));
        assert_eq!(rule(feed(&mut check, big)), "an event above 64 KiB");
    }
}
