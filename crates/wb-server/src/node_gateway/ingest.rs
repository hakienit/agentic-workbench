//! Ingest of the daemon streams (docs/specs/WB-008-tasks.md 2.18; docs/p0/06 section 5). No command
//! was ever dispatched at M2, so every new event becomes a quarantined placeholder that holds its
//! number.
//!
//! Nothing that the sender wrote reaches a log, an audit record or an answer: ids and numbers are
//! parsed, the type name comes from the enum, and a stream id (a boot id) is never logged.

use std::collections::HashSet;

use serde_json::json;
use tonic::Status;
use uuid::Uuid;
use wb_domain::entity::{ActorType, AuditOutcome};
use wb_domain::event::{EventType, StreamKind};
use wb_proto::Message;
use wb_proto::convert::event_from_proto;
use wb_proto::pb;
use wb_proto::pb::control_message::Body as Control;
use wb_store::StoreError;
use wb_store::audit::NewAudit;
use wb_store::db::Tx;

use crate::node_gateway::pki::NodeIdentity;
use crate::node_gateway::{Gateway, NodeConnInfo};

/// Events of one batch (06 section 10).
const MAX_EVENTS: usize = 500;
/// Placeholders of one node in one hour (06 section 5.1).
pub(super) const PLACEHOLDERS_PER_HOUR: i64 = 1000;
/// New daemon streams of one node in one hour (06 section 5.1).
const STREAMS_PER_HOUR: i64 = 20;

/// The small copy of one event: the decoded message is gone before the first `await` (2.12).
#[derive(Debug, PartialEq)]
struct Event {
    /// `None`: the claimed event id is no UUID.
    claimed_id: Option<Uuid>,
    event_type: &'static str,
    /// Refused by the domain, or of another node; else only `not_dispatched`.
    invalid: bool,
    /// Length and hash of the event encoded again, without unknown fields.
    bytes: usize,
    sha256: String,
}

/// One batch that keeps the form rules: events of one stream, numbered `first_seq` and up.
#[derive(Debug, PartialEq)]
pub(super) struct Batch {
    stream_id: Uuid,
    first_seq: i64,
    events: Vec<Event>,
}

/// The daemon streams that the `Hello` of a session named.
#[derive(Debug)]
pub(super) struct Streams {
    pub own: Uuid,
    pub declared: HashSet<Uuid>,
}

/// What a batch got.
pub(super) struct Answer {
    /// `None` only when the hour was full and nothing of the batch is stored.
    pub reply: Option<pb::ControlMessage>,
    /// New events stored.
    pub stored: usize,
    /// The hour is full: the session ends after the answer.
    pub flood: bool,
}

/// The form rules of 2.18, without the database. `None`: a protocol violation.
pub(super) fn read(batch: pb::EventBatch, node_id: Uuid) -> Option<Batch> {
    if batch.events.is_empty() || batch.events.len() > MAX_EVENTS {
        return None;
    }
    let first = &batch.events[0];
    let stream_id = Uuid::parse_str(&first.stream_id).ok()?;
    let first_seq = i64::try_from(first.sequence).ok().filter(|s| *s >= 1)?;
    let mut events = Vec::with_capacity(batch.events.len());
    for (i, e) in batch.events.into_iter().enumerate() {
        let seq = first_seq.checked_add(i64::try_from(i).ok()?)?;
        if Uuid::parse_str(&e.stream_id).ok()? != stream_id
            || i64::try_from(e.sequence).ok()? != seq
        {
            return None;
        }
        let encoded = e.encode_to_vec();
        let claimed_id = Uuid::parse_str(&e.event_id).ok();
        let event_type = pb::EventType::try_from(e.event_type)
            .ok()
            .and_then(|t| t.as_str_name().strip_prefix("EVENT_TYPE_"))
            .and_then(|name| name.parse::<EventType>().ok())
            .map_or("UNKNOWN", |t| t.as_str());
        let invalid = !event_from_proto(e, StreamKind::Daemon)
            .is_ok_and(|e| e.envelope().node_id.map(|n| n.as_uuid()) == Some(node_id));
        events.push(Event {
            claimed_id,
            event_type,
            invalid,
            bytes: encoded.len(),
            sha256: crate::node_gateway::pki::sha256_hex(&encoded),
        });
    }
    Some(Batch {
        stream_id,
        first_seq,
        events,
    })
}

fn answer(body: Control) -> Option<pb::ControlMessage> {
    Some(pb::ControlMessage { body: Some(body) })
}

fn ack(stream_id: Uuid, acked: i64) -> Option<pb::ControlMessage> {
    answer(Control::EventAck(pb::EventAck {
        stream_id: stream_id.to_string(),
        acked_seq: u64::try_from(acked).unwrap_or_default(),
    }))
}

fn rewind(stream_id: Uuid, last: i64) -> Answer {
    Answer {
        reply: answer(Control::StreamRewind(pb::StreamRewind {
            stream_id: stream_id.to_string(),
            from_seq: u64::try_from(last).unwrap_or_default() + 1,
        })),
        stored: 0,
        flood: false,
    }
}

fn rejected(batch: &Batch, reason: &str, retry_after_ms: Option<i64>) -> Answer {
    Answer {
        reply: answer(Control::Rejected(pb::Rejected {
            stream_id: batch.stream_id.to_string(),
            seq: u64::try_from(batch.first_seq).unwrap_or_default(),
            reason: reason.to_owned(),
            retry_after_ms: retry_after_ms.and_then(|ms| u64::try_from(ms).ok()),
        })),
        stored: 0,
        flood: false,
    }
}

/// A refusal of the node gateway about one node: actor and target are the node, never a stream.
pub(super) fn refusal<'a>(
    node: &NodeIdentity,
    organization_id: Uuid,
    conn: &NodeConnInfo,
    action: &'a str,
    details: serde_json::Value,
) -> NewAudit<'a> {
    NewAudit {
        organization_id: Some(organization_id),
        actor_type: ActorType::Node,
        actor_id: Some(node.node_id),
        action,
        target_type: "execution_node",
        target_id: Some(node.node_id.to_string()),
        outcome: AuditOutcome::Denied,
        correlation_id: None,
        details,
        client_ip: conn.peer.map(|a| a.ip()),
    }
}

/// One batch in one transaction (2.18 "Server, one batch"). The `Err` is the status that ends the
/// session. Lock order: ingest place, connection, `execution_node`, `event_stream`, audit lock.
pub(super) async fn store(
    gw: &Gateway,
    node: &NodeIdentity,
    conn: &NodeConnInfo,
    streams: &Streams,
    batch: Batch,
) -> Result<Answer, Status> {
    let failed = |e: StoreError| gw.refuse_unavailable(node.node_id, "database", &e.to_string());
    // Holding nothing while it waits. The semaphore is never closed.
    let _place = gw
        .live
        .ingest_places
        .acquire()
        .await
        .map_err(|_| gw.refuse_unavailable(node.node_id, "busy", ""))?;
    let mut db = gw.db.client().await.map_err(failed)?;
    let tx = wb_store::db::begin(&mut db).await.map_err(failed)?;
    let accept =
        wb_store::nodes::get_node_accept(&tx, node.node_id, &node.serial, node.not_after, true)
            .await
            .map_err(failed)?;
    let organization = match (accept.verdict, accept.organization_id) {
        (wb_store::nodes::AcceptVerdict::Accepted, Some(organization)) => organization,
        // As for a heartbeat: it never disables.
        _ => {
            drop(tx);
            drop(db);
            return Err(gw.refuse_verdict(node, accept, conn).await);
        }
    };
    write(gw, node, conn, organization, tx, streams, batch)
        .await
        .map_err(failed)
}

/// Steps 4 to 6, under the row lock of the node. Only the path that reaches the commit at the end
/// keeps the row of a new stream: a rewind drops the transaction, and a full hour makes none.
async fn write(
    gw: &Gateway,
    node: &NodeIdentity,
    conn: &NodeConnInfo,
    organization: Uuid,
    tx: Tx<'_>,
    streams: &Streams,
    batch: Batch,
) -> Result<Answer, StoreError> {
    let node_id = node.node_id;
    let stream = batch.stream_id;
    let had = wb_store::events::count_quarantined(&tx, node_id).await?;
    let locked = wb_store::events::lock_daemon_stream(&tx, stream, node_id).await?;
    let last = match locked {
        Some(last) => last,
        None => {
            let named = stream == streams.own || streams.declared.contains(&stream);
            if !named || wb_store::events::get_stream_id_taken(&tx, stream, node_id).await? {
                return not_owner(gw, node, conn, organization, tx, &batch).await;
            }
            let (new, retry_ms) = wb_store::events::count_new_daemon_streams(&tx, node_id).await?;
            if new >= STREAMS_PER_HOUR {
                return Ok(rejected(&batch, "stream_quota", Some(retry_ms)));
            }
            // Another node can have taken the id since the check.
            if had < PLACEHOLDERS_PER_HOUR
                && !wb_store::events::insert_daemon_stream(&tx, stream, node_id, organization)
                    .await?
            {
                return not_owner(gw, node, conn, organization, tx, &batch).await;
            }
            0
        }
    };
    if batch.first_seq - 1 > last {
        return Ok(rewind(stream, last));
    }

    // Numbers up to `last` are stored: compare, do not store again.
    let len = batch.events.len();
    let known = usize::try_from(last - batch.first_seq + 1).map_or(0, |n| n.min(len));
    let mut mismatched = 0usize;
    if known > 0 {
        let to = batch.first_seq + i64::try_from(known).unwrap_or_default() - 1;
        let stored =
            wb_store::events::list_claimed_event_ids(&tx, stream, batch.first_seq, to).await?;
        mismatched = stored
            .iter()
            .filter(|(seq, id)| {
                usize::try_from(seq - batch.first_seq)
                    .ok()
                    .and_then(|i| batch.events.get(i))
                    .is_some_and(|e| e.claimed_id != *id)
            })
            .count();
    }

    let room = usize::try_from(PLACEHOLDERS_PER_HOUR - had).unwrap_or_default();
    let new = &batch.events[known..];
    let new = &new[..new.len().min(room)];
    if !new.is_empty() {
        let mut seq = last;
        let rows: Vec<_> = new
            .iter()
            .map(|e| {
                seq += 1;
                let reason = if e.invalid {
                    "invalid"
                } else {
                    "not_dispatched"
                };
                wb_store::events::Placeholder {
                    seq,
                    event_id: Uuid::now_v7(),
                    correlation_id: Uuid::now_v7(),
                    event_type: e.event_type,
                    payload: json!({
                        "reason": reason,
                        "claimedEventId": e.claimed_id,
                        "eventType": e.event_type,
                        "bytes": e.bytes,
                        "sha256": e.sha256,
                    }),
                }
            })
            .collect();
        wb_store::events::insert_quarantined(&tx, stream, organization, node_id, &rows).await?;
        wb_store::events::update_daemon_stream_seq(&tx, stream, seq).await?;
    }
    let stored = new.len();
    let in_hour = had + i64::try_from(stored).unwrap_or_default();
    let flood = in_hour >= PLACEHOLDERS_PER_HOUR;

    // Audit records last (lock order). Each action has its own slot, kept only after the commit.
    let serial = &node.serial;
    let quarantine_reason = if new.iter().any(|e| e.invalid) {
        "invalid"
    } else {
        "not_dispatched"
    };
    let records = [
        (
            "event.quarantined",
            stored > 0,
            json!({ "count": stored, "reason": quarantine_reason, "certSerial": serial }),
        ),
        (
            "event.integrity",
            mismatched > 0,
            json!({ "count": mismatched, "reason": "event_id_mismatch", "certSerial": serial }),
        ),
        (
            "node.quarantine_flood",
            flood,
            json!({ "count": in_hour, "certSerial": serial }),
        ),
    ];
    let mut slots = Vec::new();
    for (action, due, details) in records {
        if due && let Some(slot) = gw.slot(node_id, action) {
            let rec = refusal(node, organization, conn, action, details);
            wb_store::audit::append(&tx, &rec).await?;
            slots.push(slot);
        }
    }
    wb_store::db::commit(tx).await?;
    for slot in slots {
        slot.keep();
    }

    let acked = last + i64::try_from(stored).unwrap_or_default();
    Ok(Answer {
        reply: (stored > 0 || known > 0)
            .then(|| ack(stream, acked))
            .flatten(),
        stored,
        flood,
    })
}

/// `Rejected (stream_owner)` and its windowed record; the stream is not touched.
async fn not_owner(
    gw: &Gateway,
    node: &NodeIdentity,
    conn: &NodeConnInfo,
    organization: Uuid,
    tx: Tx<'_>,
    batch: &Batch,
) -> Result<Answer, StoreError> {
    let details = json!({ "count": batch.events.len(), "reason": "stream_owner" });
    let rec = refusal(node, organization, conn, "event.stream_owner", details);
    gw.commit_refusal(tx, node.node_id, "event.stream_owner", &rec)
        .await?;
    Ok(rejected(batch, "stream_owner", None))
}

#[cfg(test)]
pub(super) mod tests {
    use time::OffsetDateTime;
    use wb_domain::event::{
        EventEnvelope, EventPayload, EventSource, ExecutionProgressPayload, PlatformEvent,
        ProgressKind, SourceType,
    };
    use wb_domain::ids::{
        AgentExecutionId, EventId, NodeId, OrganizationId, ProjectId, StreamId, WorkflowRunId,
        WorkflowTaskId, WorkspaceId,
    };
    use wb_proto::convert::event_to_proto;

    use super::*;

    /// The least the form rules need; the domain refuses it, so it is stored as `invalid`.
    pub fn event(stream: Uuid, seq: u64) -> pb::PlatformEvent {
        pb::PlatformEvent {
            event_id: Uuid::now_v7().to_string(),
            stream_id: stream.to_string(),
            sequence: seq,
            ..Default::default()
        }
    }

    /// `n` events of `stream`, numbered from `from`.
    pub fn events(stream: Uuid, from: u64, n: u64) -> Vec<pb::PlatformEvent> {
        (from..from + n).map(|seq| event(stream, seq)).collect()
    }

    /// A valid event of a daemon stream that names an execution nobody was sent; `host` is content.
    pub fn valid(node: Uuid, stream: Uuid, seq: u64, host: &str) -> pb::PlatformEvent {
        let run = Uuid::now_v7();
        let envelope = EventEnvelope {
            event_id: EventId::from_uuid(Uuid::now_v7()),
            event_type: EventType::ExecutionProgress,
            schema_version: 1,
            organization_id: OrganizationId::from_uuid(Uuid::now_v7()),
            workspace_id: Some(WorkspaceId::from_uuid(Uuid::now_v7())),
            project_id: Some(ProjectId::from_uuid(Uuid::now_v7())),
            workflow_run_id: Some(WorkflowRunId::from_uuid(run)),
            task_id: Some(WorkflowTaskId::from_uuid(Uuid::now_v7())),
            execution_id: Some(AgentExecutionId::from_uuid(Uuid::now_v7())),
            node_id: Some(NodeId::from_uuid(node)),
            worker_id: None,
            stream_id: StreamId::from_uuid(stream),
            sequence: seq,
            fence: Some(1),
            occurred_at: OffsetDateTime::now_utc(),
            recorded_at: None,
            source: EventSource {
                kind: SourceType::Daemon,
                id: node.to_string(),
            },
            correlation_id: run,
            causation_id: None,
        };
        let payload = EventPayload::ExecutionProgress(ExecutionProgressPayload {
            kind: ProgressKind::PolicyDenied,
            turns: None,
            input_tokens: None,
            output_tokens: None,
            tool_calls: None,
            host: Some(host.to_owned()),
            port: Some(443),
            denials: Some(1),
        });
        event_to_proto(
            &PlatformEvent::new(envelope, payload, StreamKind::Daemon).expect("a valid event"),
        )
    }

    fn of(events: Vec<pb::PlatformEvent>) -> pb::EventBatch {
        pb::EventBatch { events }
    }

    #[test]
    fn a_batch_is_one_stream_numbered_without_a_gap() {
        let (node, a, b) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let ok = |list| read(of(list), node).is_some();
        assert!(ok(events(a, 1, 1)));
        assert!(ok(events(a, 1, 500)));
        assert!(ok(vec![event(a, i64::MAX as u64)]));
        assert!(!ok(Vec::new()), "no event");
        assert!(!ok(events(a, 1, 501)), "501 events");
        assert!(!ok(vec![event(a, 0)]), "number 0");
        assert!(!ok(vec![event(a, i64::MAX as u64 + 1)]), "above i64");
        assert!(!ok(vec![event(a, i64::MAX as u64), event(a, 1 << 63)]));
        assert!(!ok(vec![event(a, 1), event(a, 3)]), "a gap inside");
        assert!(!ok(vec![event(a, 1), event(a, 1)]), "a repeat inside");
        assert!(!ok(vec![event(a, 1), event(b, 2)]), "two streams");
        let mut nameless = event(a, 1);
        nameless.stream_id = "not-a-uuid".to_owned();
        assert!(!ok(vec![nameless]), "no UUID");

        // Upper case is the same stream, and the parsed id is what is kept.
        let mut upper = event(a, 2);
        upper.stream_id = a.to_string().to_uppercase();
        let batch = read(of(vec![event(a, 1), upper]), node).expect("one stream");
        assert_eq!((batch.stream_id, batch.first_seq), (a, 1));
    }

    #[test]
    fn an_event_is_kept_as_what_was_parsed_or_computed() {
        let (node, stream) = (Uuid::now_v7(), Uuid::now_v7());
        let good = valid(node, stream, 1, "host.example");
        let mut other_node = valid(Uuid::now_v7(), stream, 2, "host.example");
        other_node.sequence = 2;
        let mut garbage = event(stream, 3);
        garbage.event_id = "<script>".to_owned();
        garbage.event_type = 9999;
        let sent = good.clone();
        let batch = read(of(vec![good, other_node, garbage]), node).expect("form");

        let first = &batch.events[0];
        assert!(!first.invalid, "valid for this node: only not dispatched");
        assert_eq!(first.event_type, "EXECUTION_PROGRESS");
        assert_eq!(
            first.claimed_id.map(|i| i.to_string()),
            Some(sent.event_id.clone())
        );
        assert_eq!(first.bytes, sent.encoded_len());
        assert_eq!(
            first.sha256,
            crate::node_gateway::pki::sha256_hex(&sent.encode_to_vec())
        );
        assert!(batch.events[1].invalid, "another node id");
        let last = &batch.events[2];
        assert_eq!(
            (last.claimed_id, last.event_type, last.invalid),
            (None, "UNKNOWN", true)
        );
    }
}
