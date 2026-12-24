//! WB-008 part D, nothing is lost on a cut (task D-03): 8D-01 to 8D-11 and 8C-26, against the real
//! `wb-server serve` and the real `wb-daemon run`, a client of the test where it must send what the
//! daemon never sends, and the fake control plane where the server cannot show what was sent
//! (8D-08, 8D-09). How to run: see `n_common/mod.rs`.
//!
//! A wait ends on a line or a file of the daemon, on an answer to the client of the test, or on the
//! clock of the database (8D-10); never on a time.

mod a_common;
mod b_common;
mod n_common;
mod support;

use std::sync::Arc;
use std::time::Duration;

use b_common::*;
use n_common::*;
use rcgen::{ExtendedKeyUsagePurpose, SanType};
use support::daemon::{Daemon, Running};
use support::node_client::{self as nc, ClientId, Leaf, Session, TestCa};
use tonic::Code;
use uuid::Uuid;
use wb_proto::Message as _;
use wb_proto::pb;
use wb_proto::pb::control_message::Body as Answer;
use wb_proto::pb::daemon_message::Body;

/// Longest wait for the daemon or the server; a slow hosted runner is inside it.
const SOON: Duration = Duration::from_secs(60);

/// The line of 2.18 when a batch is `Rejected (stream_quota)`.
const HELD: &str = "events are held: the control plane limits new streams";

/// The line of 2.18 when the last event of the spool is acknowledged.
const STORED: &str = "all events of the spool are stored";

fn in_the_spool(n: usize) -> String {
    format!("{n} test events are in the spool")
}

// ---- the daemon ----

/// Waits for a line of the daemon.
async fn line(running: &Running, text: &str) {
    poll(&format!("the line `{text}`"), SOON, || async {
        running.log().contains(text)
    })
    .await;
}

/// Waits until the daemon has deleted every segment.
async fn spool_emptied(d: &Daemon) {
    poll("the segments to be deleted", SOON, || async {
        d.spool_files().is_empty()
    })
    .await;
}

/// The one stream that has segments: the boot id of the process that wrote them.
fn spooled_stream(d: &Daemon) -> String {
    let segments = d.spool_files();
    let mut streams: Vec<&str> = segments
        .iter()
        .filter_map(|(name, _)| name.split_once('/').map(|(stream, _)| stream))
        .collect();
    streams.dedup();
    assert_eq!(streams.len(), 1, "one stream with segments: {segments:?}");
    streams[0].to_string()
}

async fn enrolled(w: &World, org: &str) -> (Daemon, String) {
    let token = mint(w, &w.admin, "personal", org).await;
    enrolled_daemon(w, &token).await
}

// ---- the rows ----

async fn one(w: &World, sql: &str) -> String {
    let mut rows = texts(&w.owner, sql).await;
    assert_eq!(rows.len(), 1, "one row expected: {sql}");
    rows.pop().unwrap()
}

async fn run_sql(w: &World, sql: &str) {
    w.owner
        .batch_execute(sql)
        .await
        .unwrap_or_else(|e| panic!("cannot run {sql}: {e}"));
}

/// Every row of one stream, by number: what "unchanged" compares.
async fn rows_of(w: &World, stream: &str) -> Vec<String> {
    texts(
        &w.owner,
        &format!(
            "SELECT concat_ws(' ', seq, event_id, node_id, recorded_at) FROM platform_event \
             WHERE stream_id = '{stream}' ORDER BY seq"
        ),
    )
    .await
}

/// Exactly once, no gap from 1: over all rows of the stream, the numbers are 1 to `n`, no event is
/// there twice, and the stream is a daemon stream of the node that stands at `n`.
async fn stored_exactly_once(w: &World, node: &str, stream: &str, n: u32) {
    let sql = format!(
        "SELECT coalesce(array_agg(seq ORDER BY seq) = ARRAY(SELECT generate_series(1, {n})::bigint) \
         AND count(DISTINCT payload->>'claimedEventId') = {n} AND bool_and(node_id = '{node}') \
         AND bool_and(disposition = 'quarantined'), false)::text \
         FROM platform_event WHERE stream_id = '{stream}'"
    );
    let numbers = format!(
        "SELECT concat_ws(' ', count(*), min(seq), max(seq), count(DISTINCT payload->>'claimedEventId')) \
         FROM platform_event WHERE stream_id = '{stream}'"
    );
    assert_eq!(
        one(w, &sql).await,
        "true",
        "count, first, last, distinct of {n}: {}",
        one(w, &numbers).await
    );
    let stream_row = format!(
        "SELECT concat_ws(' ', kind, node_id, last_seq) FROM event_stream WHERE stream_id = '{stream}'"
    );
    assert_eq!(one(w, &stream_row).await, format!("daemon {node} {n}"));
}

/// The placeholders of a node, in all its streams.
async fn placeholders(w: &World, node: &str) -> i64 {
    w.count(&format!(
        "SELECT count(*) FROM platform_event WHERE node_id = '{node}' AND disposition = 'quarantined'"
    ))
    .await
}

async fn records(w: &World, action: &str, node: &str) -> i64 {
    w.count(&format!(
        "SELECT count(*) FROM audit_record WHERE action = '{action}' AND target_id = '{node}' \
         AND outcome = 'denied'"
    ))
    .await
}

/// `count` daemon streams of the node, made now.
async fn insert_streams(w: &World, node: &str, count: u32) {
    run_sql(
        w,
        &format!(
            "INSERT INTO event_stream (stream_id, kind, organization_id, node_id) \
             SELECT gen_random_uuid(), 'daemon', organization_id, id \
             FROM execution_node, generate_series(1, {count}) WHERE id = '{node}'"
        ),
    )
    .await;
}

// ---- a node of the test ----

struct Machine {
    id: String,
    ca: String,
    identity: ClientId,
}

impl Machine {
    async fn enrolled(w: &World, org: &str) -> Machine {
        let token = mint(w, &w.admin, "personal", org).await;
        let (id, identity) = enroll_raw(w, &token, "machine").await;
        Machine {
            id,
            ca: ca_pem(w).await,
            identity,
        }
    }

    /// A new connection and `Connect` with a `Hello` that declares `old` streams. `Err` is the
    /// refusal, of the call or of the stream (2.12).
    async fn connect(
        &self,
        w: &World,
        boot: &str,
        old: &[&str],
    ) -> Result<Session, (Code, String)> {
        let channel = nc::channel(w.server.node_port(), &self.ca, Some(&self.identity))
            .await
            .expect("an issued certificate");
        let hello = Body::Hello(pb::Hello {
            protocol_version: 1,
            binary_version: env!("CARGO_PKG_VERSION").to_string(),
            boot_id: boot.to_string(),
            capacity: Some(pb::Capacity {
                max_workers: 1,
                ..Default::default()
            }),
            spool_streams: old
                .iter()
                .map(|stream| pb::StreamPosition {
                    stream_id: stream.to_string(),
                    kind: pb::StreamKind::Daemon as i32,
                    last_seq: 1,
                })
                .collect(),
            ..Default::default()
        });
        let mut session = Session::open(&channel, vec![hello])
            .await
            .map_err(|s| (s.code(), s.message().to_string()))?;
        match session.next().await {
            Ok(Some(pb::ControlMessage {
                body: Some(Answer::Welcome(_)),
            })) => Ok(session),
            Ok(other) => panic!("a Welcome was expected, got {other:?}"),
            Err(s) => Err((s.code(), s.message().to_string())),
        }
    }

    async fn session(&self, w: &World, boot: &str, old: &[&str]) -> Session {
        self.connect(w, boot, old)
            .await
            .unwrap_or_else(|refusal| panic!("Connect refused: {refusal:?}"))
    }

    /// The numbers `seqs` of `stream`, about this node.
    fn events(&self, stream: &str, seqs: std::ops::RangeInclusive<u64>) -> Vec<pb::PlatformEvent> {
        seqs.map(|seq| nc::event(&self.id, stream, seq, "an invented error"))
            .collect()
    }
}

/// Sends one batch and returns the answer of the server.
async fn answer(session: &mut Session, events: Vec<pb::PlatformEvent>) -> Answer {
    let batch = Body::EventBatch(pb::EventBatch { events });
    assert!(session.send(batch).await, "the stream has ended");
    match session.next().await {
        Ok(Some(pb::ControlMessage { body: Some(body) })) => body,
        Ok(other) => panic!("an answer was expected, got {other:?}"),
        Err(s) => panic!("an answer was expected: {:?} {}", s.code(), s.message()),
    }
}

fn ack(stream: &str, acked_seq: u64) -> Answer {
    Answer::EventAck(pb::EventAck {
        stream_id: stream.to_string(),
        acked_seq,
    })
}

fn rewind(stream: &str, from_seq: u64) -> Answer {
    Answer::StreamRewind(pb::StreamRewind {
        stream_id: stream.to_string(),
        from_seq,
    })
}

/// `Rejected` for the batch that starts at `seq`, as `(reason, retry_after_ms)`.
fn rejected(answer: Answer, stream: &str, seq: u64) -> (String, Option<u64>) {
    match answer {
        Answer::Rejected(r) => {
            assert_eq!((r.stream_id.as_str(), r.seq), (stream, seq), "{r:?}");
            (r.reason, r.retry_after_ms)
        }
        other => panic!("Rejected was expected, got {other:?}"),
    }
}

fn boot() -> String {
    Uuid::now_v7().to_string()
}

// ---- 8D-01 to 8D-03: the daemon and its spool ----

/// 8D-01: events written while the relay is cut are stored exactly once, with no gap from 1.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8d01_events_of_a_cut_are_stored_exactly_once() {
    let (w, relay) = relayed_world(&[]).await;
    let org = org(&w, "d01").await;
    let (d, id) = enrolled(&w, &org).await;
    relay.cut();
    // About 15 batches of 64 KiB.
    let running = d.run(&[("WB_TEST_EMIT_EVENTS", "400:2000")]);
    line(&running, &in_the_spool(400)).await;
    let stream = spooled_stream(&d);
    relay.restore();
    line(&running, STORED).await;
    stored_exactly_once(&w, &id, &stream, 400).await;
    assert_eq!(placeholders(&w, &id).await, 400, "rows outside the stream");
    spool_emptied(&d).await;
    w.server.finish().await;
}

/// 8D-02: after a kill the next process sends the events of the old boot, and they leave the spool
/// only once they are acknowledged.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8d02_the_next_process_sends_the_old_boots_events_and_deletes_them_after_the_ack() {
    // A long lease: the node stays `online`, so `Hello` writes no event and passes the lock below.
    let (w, relay) = relayed_world(&[
        ("WB_HEARTBEAT_INTERVAL_MS", "5000"),
        ("WB_LEASE_HEARTBEATS", "10"),
    ])
    .await;
    let org = org(&w, "d02").await;
    let (d, id) = enrolled(&w, &org).await;
    relay.cut();
    let mut running = d.run(&[("WB_TEST_EMIT_EVENTS", "40")]);
    line(&running, &in_the_spool(40)).await;
    running.kill().await;
    let stream = spooled_stream(&d);
    let before = d.spool_files();

    // The server takes the batch and cannot commit it, so nothing is acknowledged.
    let lock = w.db.owner().await;
    lock.batch_execute("BEGIN; LOCK TABLE platform_event IN EXCLUSIVE MODE")
        .await
        .expect("lock the events");
    relay.restore();
    let again = d.run(&[]);
    // `Hello` passed the lock: what waits below is the batch.
    line(&again, "connected to the control plane").await;
    poll("the batch to wait at the server", SOON, || async {
        w.count(
            "SELECT count(*) FROM pg_locks l JOIN pg_class c ON c.oid = l.relation \
             WHERE c.relname = 'platform_event' AND NOT l.granted AND l.database = \
             (SELECT oid FROM pg_database WHERE datname = current_database())",
        )
        .await
            > 0
    })
    .await;
    assert_eq!(
        d.spool_files(),
        before,
        "changed before the acknowledgement"
    );
    lock.batch_execute("ROLLBACK").await.expect("unlock");

    line(&again, STORED).await;
    stored_exactly_once(&w, &id, &stream, 40).await;
    let old = d.data_dir.join("spool").join(&stream);
    poll("the directory of the old boot to go", SOON, || async {
        !old.exists()
    })
    .await;
    w.server.finish().await;
}

/// 8D-03: a half written last record is cut off and all earlier ones are sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8d03_a_half_written_last_record_is_cut_off() {
    let (w, relay) = relayed_world(&[]).await;
    let org = org(&w, "d03").await;
    let (d, id) = enrolled(&w, &org).await;
    relay.cut();
    let mut running = d.run(&[("WB_TEST_EMIT_EVENTS", "5:500")]);
    line(&running, &in_the_spool(5)).await;
    running.kill().await;
    let stream = spooled_stream(&d);
    d.tear_last_record();
    relay.restore();
    let again = d.run(&[]);
    line(&again, STORED).await;
    stored_exactly_once(&w, &id, &stream, 4).await;
    spool_emptied(&d).await;
    w.server.finish().await;
}

// ---- 8D-04 to 8D-07: ingest ----

/// 8D-04: a batch that was stored already is acknowledged again and adds no row, on the same
/// session and on the next one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8d04_a_stored_batch_sent_again_is_acknowledged_and_adds_nothing() {
    let w = n_common::world().await;
    let org = org(&w, "d04").await;
    let machine = Machine::enrolled(&w, &org).await;
    let stream = boot();
    let batch = machine.events(&stream, 1..=3);
    let mut session = machine.session(&w, &stream, &[]).await;
    assert_eq!(answer(&mut session, batch.clone()).await, ack(&stream, 3));
    let stored = rows_of(&w, &stream).await;
    assert_eq!(stored.len(), 3);
    assert_eq!(answer(&mut session, batch.clone()).await, ack(&stream, 3));
    assert_eq!(rows_of(&w, &stream).await, stored, "the same session");
    drop(session);
    let mut session = machine.session(&w, &stream, &[]).await;
    assert_eq!(answer(&mut session, batch).await, ack(&stream, 3));
    assert_eq!(rows_of(&w, &stream).await, stored, "the next session");
    w.server.finish().await;
}

/// 8D-05: after a gap the server asks for the next expected number and stores nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8d05_a_sequence_gap_is_answered_with_a_rewind() {
    let w = n_common::world().await;
    let org = org(&w, "d05").await;
    let machine = Machine::enrolled(&w, &org).await;
    let stream = boot();
    let mut session = machine.session(&w, &stream, &[]).await;
    let first = answer(&mut session, machine.events(&stream, 3..=3)).await;
    assert_eq!(first, rewind(&stream, 1), "a new stream that starts at 3");
    assert!(rows_of(&w, &stream).await.is_empty());
    let stored = answer(&mut session, machine.events(&stream, 1..=3)).await;
    assert_eq!(stored, ack(&stream, 3));
    let rows = rows_of(&w, &stream).await;
    let gap = answer(&mut session, machine.events(&stream, 5..=5)).await;
    assert_eq!(gap, rewind(&stream, 4));
    assert_eq!(rows_of(&w, &stream).await, rows, "something was stored");
    // Control: from the number the server asked for.
    let rest = answer(&mut session, machine.events(&stream, 4..=5)).await;
    assert_eq!(rest, ack(&stream, 5));
    stored_exactly_once(&w, &machine.id, &stream, 5).await;
    w.server.finish().await;
}

/// 8D-06: node B neither writes to a boot stream of node A nor takes its boot id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8d06_a_node_cannot_use_the_boot_stream_of_another_node() {
    let w = n_common::world().await;
    let org = org(&w, "d06").await;
    let a = Machine::enrolled(&w, &org).await;
    let b = Machine::enrolled(&w, &org).await;
    let of_a = boot();
    let mut session_a = a.session(&w, &of_a, &[]).await;
    let stored = answer(&mut session_a, a.events(&of_a, 1..=3)).await;
    assert_eq!(stored, ack(&of_a, 3));
    let rows = rows_of(&w, &of_a).await;
    let refused = (Code::InvalidArgument, "protocol_violation".to_string());

    let taken = b.connect(&w, &of_a, &[]).await;
    assert_eq!(taken.err(), Some(refused.clone()), "A's boot id as B's own");
    assert_eq!(records(&w, "event.stream_owner", &b.id).await, 1);
    for (case, declared) in [("declared", true), ("not declared", false)] {
        let old: &[&str] = if declared { &[&of_a] } else { &[] };
        let mut session = b.session(&w, &boot(), old).await;
        let got = answer(&mut session, b.events(&of_a, 4..=4)).await;
        assert_eq!(rejected(got, &of_a, 4).0, "stream_owner", "{case}");
        assert_eq!(rows_of(&w, &of_a).await, rows, "{case}: A's stream changed");
    }
    assert_eq!(placeholders(&w, &b.id).await, 0, "a row of B was stored");

    // A node that has connected and has no event yet: its boot id is taken too.
    let c = Machine::enrolled(&w, &org).await;
    let of_c = boot();
    let _open = c.session(&w, &of_c, &[]).await;
    let taken = b.connect(&w, &of_c, &[]).await;
    assert_eq!(
        taken.err(),
        Some(refused),
        "the boot id of a node without events"
    );

    // A goes on as before.
    let next = answer(&mut session_a, a.events(&of_a, 4..=4)).await;
    assert_eq!(next, ack(&of_a, 4));
    stored_exactly_once(&w, &a.id, &of_a, 4).await;
    w.server.finish().await;
}

/// 8D-07: an event about an execution that was never sent to the node leaves a placeholder without
/// its content, which is acknowledged and audited.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8d07_an_event_of_an_unknown_execution_leaves_a_placeholder_without_content() {
    const CONTENT: &str = "wb-8d07-content-5f2c9a";
    let w = n_common::world().await;
    w.server.seed("event content", CONTENT);
    let org = org(&w, "d07").await;
    let machine = Machine::enrolled(&w, &org).await;
    let stream = boot();
    let event = nc::event(&machine.id, &stream, 1, CONTENT);
    let mut session = machine.session(&w, &stream, &[]).await;
    let got = answer(&mut session, vec![event.clone()]).await;
    assert_eq!(got, ack(&stream, 1));

    let row = one(
        &w,
        &format!(
            "SELECT concat_ws(' ', disposition, event_type, source_type, source_id, node_id, \
             num_nonnulls(workspace_id, project_id, workflow_run_id, task_id, execution_id, \
             worker_id, fence, causation_id)) FROM platform_event WHERE stream_id = '{stream}'"
        ),
    )
    .await;
    assert_eq!(
        row,
        format!(
            "quarantined EXECUTION_FAILED daemon {id} {id} 0",
            id = machine.id
        )
    );
    let keys = texts(
        &w.owner,
        &format!(
            "SELECT jsonb_object_keys(payload) FROM platform_event WHERE stream_id = '{stream}' \
             ORDER BY 1"
        ),
    )
    .await;
    assert_eq!(
        keys,
        ["bytes", "claimedEventId", "eventType", "reason", "sha256"]
    );
    let encoded = event.encode_to_vec();
    let payload = one(
        &w,
        &format!(
            "SELECT concat_ws(' ', payload->>'reason', payload->>'claimedEventId', \
             payload->>'eventType', payload->>'bytes', payload->>'sha256') \
             FROM platform_event WHERE stream_id = '{stream}'"
        ),
    )
    .await;
    assert_eq!(
        payload,
        format!(
            "not_dispatched {} EXECUTION_FAILED {} {}",
            event.event_id,
            encoded.len(),
            nc::sha256_hex(&encoded)
        )
    );
    // The row has ids of its own.
    let claimed = format!(
        "SELECT count(*) FROM platform_event WHERE event_id = '{}'",
        event.event_id
    );
    assert_eq!(w.count(&claimed).await, 0, "the claimed id is the row's");
    // Neither the content nor an id it named is stored anywhere; `run` is its correlation id too.
    let named = [
        Some(CONTENT),
        Some(event.organization_id.as_str()),
        event.workspace_id.as_deref(),
        event.project_id.as_deref(),
        event.workflow_run_id.as_deref(),
        event.task_id.as_deref(),
        event.execution_id.as_deref(),
    ];
    for table in ["platform_event", "audit_record", "event_stream"] {
        for text in named.map(|id| id.expect("a named id")) {
            let found = format!("SELECT count(*) FROM {table} r WHERE r::text LIKE '%{text}%'");
            assert_eq!(w.count(&found).await, 0, "{table}");
        }
    }
    assert_eq!(records(&w, "event.quarantined", &machine.id).await, 1);
    // `finish` scans the logs for the content.
    w.server.finish().await;
}

// ---- 8D-08 and 8D-09: what the daemon sends ----

/// The fake control plane and a daemon enrolled with it.
async fn fake_plane(n: u8) -> (FakePlane, Daemon) {
    let ca = Arc::new(TestCa::new());
    let listener = ca.sign(Leaf {
        sans: vec![SanType::IpAddress([127, 0, 0, 1].into())],
        usages: vec![ExtendedKeyUsagePurpose::ServerAuth],
        expired: false,
    });
    let chain = format!("{}{}", listener.cert_pem, ca.pem);
    let plane = FakePlane::start(
        chain,
        listener.key_pem,
        ca.clone(),
        &Uuid::now_v7().to_string(),
    )
    .await;
    let d = lone_daemon();
    let token = forged_token(&plane.url, &fingerprint(&ca.pem), n);
    let out = d.enroll(&token).await;
    assert_eq!(out.status.code(), Some(0), "enroll: {}", text_of(&out));
    (plane, d)
}

/// The `capacity` of the `Hello`s and of the heartbeats that arrived.
fn capacities(plane: &FakePlane) -> (Vec<pb::Capacity>, Vec<pb::Capacity>) {
    let (mut hellos, mut beats) = (Vec::new(), Vec::new());
    for message in plane.received() {
        match message.body {
            Some(Body::Hello(h)) => hellos.extend(h.capacity),
            Some(Body::Heartbeat(h)) => beats.extend(h.capacity),
            _ => {}
        }
    }
    (hellos, beats)
}

/// 8D-08: with the spool above 80 percent of its limit, `Hello` and the next heartbeat say
/// `degraded` (`spool_high`) and capacity 0; once it is sent, the node takes work again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8d08_a_spool_above_80_percent_reports_no_capacity() {
    let (plane, d) = fake_plane(8).await;
    // 17 events of 10,000 bytes are about 89 percent of 200,000: over 80, and they fit.
    let running = d.run(&[
        ("WB_TEST_EMIT_EVENTS", "17:10000"),
        ("WB_TEST_SPOOL_CAP_BYTES", "200000"),
    ]);
    line(&running, &in_the_spool(17)).await;
    poll("a heartbeat", SOON, || async {
        !capacities(&plane).1.is_empty()
    })
    .await;
    let (hellos, beats) = capacities(&plane);
    for (case, c) in [("Hello", &hellos[0]), ("Heartbeat", &beats[0])] {
        assert_eq!(c.max_workers, 0, "{case}: {c:?}");
        assert_eq!(c.health, "degraded", "{case}");
        assert_eq!(c.health_reasons, ["spool_high"], "{case}");
        assert!((81..=100).contains(&c.spool_used_percent), "{case}: {c:?}");
    }
    // Control: with everything acknowledged the report is the usual one.
    plane.acknowledge();
    line(&running, STORED).await;
    poll("a heartbeat with capacity", SOON, || async {
        capacities(&plane)
            .1
            .last()
            .is_some_and(|c| c.max_workers == 1 && c.health == "ok" && c.health_reasons.is_empty())
    })
    .await;
    d.assert_clean_logs();
}

/// 8D-09: no batch holds more than 500 events or 1 MiB, and everything arrives in order.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8d09_no_batch_exceeds_500_events_or_1_mib() {
    for (n, events, hook) in [(9, 600_usize, "600"), (10, 20, "20:60000")] {
        let (plane, d) = fake_plane(n).await;
        plane.acknowledge();
        let running = d.run(&[("WB_TEST_EMIT_EVENTS", hook)]);
        line(&running, STORED).await;
        let (mut seqs, mut ids, mut streams) = (Vec::new(), Vec::new(), Vec::new());
        let mut batches = 0;
        for message in plane.received() {
            let size = message.encoded_len();
            let Some(Body::EventBatch(batch)) = message.body else {
                continue;
            };
            batches += 1;
            assert!(batch.events.len() <= 500, "{} events", batch.events.len());
            assert!(
                batch.encoded_len() <= 1 << 20,
                "{} bytes",
                batch.encoded_len()
            );
            // The cap of the real listener (2.18), far below the 1 MiB of 06 section 10.
            assert!(size <= 65_544, "a message of {size} bytes");
            for event in batch.events {
                seqs.push(event.sequence);
                ids.push(event.event_id);
                streams.push(event.stream_id);
            }
        }
        assert!(
            batches >= 2,
            "{hook}: everything in one batch proves no limit"
        );
        assert_eq!(seqs, (1..=events as u64).collect::<Vec<_>>(), "{hook}");
        ids.sort();
        ids.dedup();
        streams.dedup();
        assert_eq!((ids.len(), streams.len()), (events, 1), "{hook}");
        drop(running);
    }
    lone_daemon().assert_clean_logs();
}

// ---- 8D-10 and 8D-11: the quotas ----

/// 8D-10: after 1,000 placeholders within an hour the next event closes the session and adds no
/// row, `Hello` is refused until the hour has passed, and one record is audited.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8d10_the_1001st_placeholder_of_an_hour_closes_the_session() {
    let w = n_common::world_with(|o| o.metrics_token(METRICS_TOKEN)).await;
    let org = org(&w, "d10").await;
    let machine = Machine::enrolled(&w, &org).await;
    let own = boot();
    // Open before the rows are there: with them, and no session of the node, `Hello` is refused.
    let mut session = machine.session(&w, &own, &[]).await;
    // 20 s of the hour are left (the rows cannot be changed later: the table is append-only).
    let seeded = boot();
    run_sql(
        &w,
        &format!(
            "INSERT INTO event_stream (stream_id, kind, organization_id, node_id, last_seq) \
             SELECT '{seeded}', 'daemon', organization_id, id, 1000 FROM execution_node \
             WHERE id = '{id}'; \
             INSERT INTO platform_event (stream_id, seq, event_id, event_type, schema_version, \
             organization_id, node_id, source_type, source_id, correlation_id, occurred_at, \
             recorded_at, payload, disposition) \
             SELECT '{seeded}', g, gen_random_uuid(), 'UNKNOWN', 1, organization_id, id, 'daemon', \
             id::text, gen_random_uuid(), now(), now() - interval '59 minutes 40 seconds', '{{}}', \
             'quarantined' FROM execution_node, generate_series(1, 1000) g WHERE id = '{id}'",
            id = machine.id
        ),
    )
    .await;
    let flood = (Code::ResourceExhausted, "quarantine_flood".to_string());
    let batch = Body::EventBatch(pb::EventBatch {
        events: machine.events(&own, 1..=1),
    });
    assert!(session.send(batch).await, "the stream has ended");
    match session.next().await {
        Err(s) => assert_eq!((s.code(), s.message().to_string()), flood),
        Ok(other) => panic!("the session was expected to close, got {other:?}"),
    }
    assert_eq!(placeholders(&w, &machine.id).await, 1000, "a row was added");
    drop(session);
    // `Hello` is refused only while no session of the node is open: wait until the server has
    // let this one go.
    poll("the server to drop the session", SOON, || async {
        metrics_text(&w.server)
            .await
            .contains("\nwb_grpc_streams_active 0\n")
    })
    .await;
    let again = machine.connect(&w, &own, &[]).await;
    assert_eq!(again.err(), Some(flood), "Hello inside the hour");
    assert_eq!(records(&w, "node.quarantine_flood", &machine.id).await, 1);

    let past = format!(
        "SELECT count(*) FROM (SELECT max(recorded_at) AS last FROM platform_event \
         WHERE stream_id = '{seeded}') e WHERE clock_timestamp() > e.last + interval '1 hour'"
    );
    poll("the hour to pass", SOON, || async {
        w.count(&past).await == 1
    })
    .await;
    let mut session = machine.session(&w, &own, &[]).await;
    let stored = answer(&mut session, machine.events(&own, 1..=1)).await;
    assert_eq!(stored, ack(&own, 1));
    assert_eq!(records(&w, "node.quarantine_flood", &machine.id).await, 1);
    w.server.finish().await;
}

/// 8D-11: after 20 new boot streams within an hour no further stream is created, and the daemon
/// keeps its spool.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8d11_the_21st_boot_stream_of_an_hour_is_not_created() {
    let w = n_common::world().await;
    let org = org(&w, "d11").await;

    // A session that is open: a declared stream and its own are both refused.
    let machine = Machine::enrolled(&w, &org).await;
    let (own, old) = (boot(), boot());
    let mut session = machine.session(&w, &own, &[&old]).await;
    insert_streams(&w, &machine.id, 20).await;
    for stream in [&old, &own] {
        let got = answer(&mut session, machine.events(stream, 1..=1)).await;
        let (reason, retry) = rejected(got, stream, 1);
        assert_eq!(reason, "stream_quota");
        assert!(
            retry.is_some_and(|ms| ms > 0 && ms <= 3_600_000),
            "retryAfterMs {retry:?}"
        );
        assert!(rows_of(&w, stream).await.is_empty());
    }
    // The node has one more stream: that of the platform about it.
    let streams = |node: &str| {
        format!("SELECT count(*) FROM event_stream WHERE node_id = '{node}' AND kind = 'daemon'")
    };
    assert_eq!(w.count(&streams(&machine.id)).await, 20);

    // A new process of the real daemon, on a node of its own: it connects, and its events stay.
    let (d, id) = enrolled(&w, &org).await;
    insert_streams(&w, &id, 20).await;
    let running = d.run(&[("WB_TEST_EMIT_EVENTS", "5")]);
    line(&running, &in_the_spool(5)).await;
    let before = d.spool_files();
    assert!(!before.is_empty());
    line(&running, HELD).await;
    assert_eq!(d.spool_files(), before, "the spool changed");
    assert_eq!(w.count(&streams(&id)).await, 20);
    w.server.finish().await;
}

// ---- 8C-26 ----

/// 8C-26: events that were not acknowledged are sent after the node is enrolled again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c26_the_spool_is_sent_after_a_reenrollment() {
    let (w, relay) = relayed_world(&[]).await;
    let org = org(&w, "c26").await;
    let (d, id) = enrolled(&w, &org).await;
    relay.cut();
    let mut running = d.run(&[("WB_TEST_EMIT_EVENTS", "5")]);
    line(&running, &in_the_spool(5)).await;
    running.kill().await;
    let stream = spooled_stream(&d);
    let before = d.spool_files();
    relay.restore();
    let r = ask_token(&w.admin, "personal", &org, None, Some(&id)).await;
    let out = d.enroll_with(&token_of(&w, &r), &["--force"]).await;
    assert_eq!(out.status.code(), Some(0), "{}", text_of(&out));
    assert_eq!(field(&out, "node_id"), id);
    assert_eq!(d.spool_files(), before, "`enroll` changed the spool");
    let again = d.run(&[]);
    line(&again, STORED).await;
    stored_exactly_once(&w, &id, &stream, 5).await;
    spool_emptied(&d).await;
    w.server.finish().await;
}
