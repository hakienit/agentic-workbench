//! Event stream reads and writes (docs/specs/WB-008-tasks.md 2.9, 2.10). Writers are called only from
//! `wb-server` `node_gateway` and, for the run stream (docs/specs/WB-011-tasks.md 2.6, 2.8), from
//! `wb-workflow` `native` (CI-03). Daemon and worker events arrive with part D, except the node events (`NODE_REGISTERED`, `NODE_AVAILABLE`, `NODE_UNAVAILABLE`), whose writer is `insert_platform_event`. A node stream has the id of the node (docs/p0/06 section 3), so it is found by primary
//! key and a node has at most one. A run stream has the id of the run.
//!
//! CI-03 names every `pub fn` of this file: a writer prefix or a reader prefix.

use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::db::{GenericClient, StoreError, Tx};

/// The stream of a node: `stream_id = node_id`, kind `node`, counter 0. `true` when this call made
/// it. The node row must exist (foreign key). A second call does nothing.
pub async fn insert_node_stream(
    tx: &Tx<'_>,
    node_id: Uuid,
    organization_id: Uuid,
) -> Result<bool, StoreError> {
    let n = tx
        .execute(
            "INSERT INTO event_stream (stream_id, kind, organization_id, node_id)
             VALUES ($1, 'node', $2, $1) ON CONFLICT (stream_id) DO NOTHING",
            &[&node_id, &organization_id],
        )
        .await?;
    Ok(n == 1)
}

/// The next sequence number of a stream: `last_seq + 1`, taken with the row lock that the UPDATE
/// holds to commit, so two writers never get the same number. `None`: no such stream. The caller
/// inserts the `platform_event` row with this number in the same transaction.
pub async fn update_stream_last_seq(
    tx: &Tx<'_>,
    stream_id: Uuid,
) -> Result<Option<i64>, StoreError> {
    Ok(tx
        .query_opt(
            "UPDATE event_stream SET last_seq = last_seq + 1 WHERE stream_id = $1 RETURNING last_seq",
            &[&stream_id],
        )
        .await?
        .map(|r| r.get(0)))
}

/// The highest sequence number taken on a stream. `None`: no such stream.
pub async fn get_stream_last_seq(
    c: &impl GenericClient,
    stream_id: Uuid,
) -> Result<Option<i64>, StoreError> {
    Ok(c.query_opt(
        "SELECT last_seq FROM event_stream WHERE stream_id = $1",
        &[&stream_id],
    )
    .await?
    .map(|r| r.get(0)))
}

/// One `platform_event` row of a node event (06 sections 2 and 4). The caller takes `seq` from
/// `update_stream_last_seq` in the same transaction; the primary key `(stream_id, seq)` refuses a
/// repeat and the unique `event_id` a replay. Built here only for events of the control plane
/// (`disposition` is `accepted`); the quarantined placeholder of part D has its own writer.
pub struct NewPlatformEvent<'a> {
    pub stream_id: Uuid,
    pub seq: i64,
    pub event_id: Uuid,
    /// A name of 06 section 4, for example `NODE_REGISTERED`.
    pub event_type: &'a str,
    pub schema_version: i32,
    pub organization_id: Uuid,
    pub workspace_id: Option<Uuid>,
    pub node_id: Option<Uuid>,
    pub source_type: &'a str,
    pub source_id: &'a str,
    pub correlation_id: Uuid,
    pub causation_id: Option<Uuid>,
    pub occurred_at: OffsetDateTime,
    /// The stored D8 form of the payload message. No secret: the caller builds it from the
    /// payload types of `wb-domain`.
    pub payload: &'a Value,
}

pub async fn insert_platform_event(
    tx: &Tx<'_>,
    new: &NewPlatformEvent<'_>,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO platform_event (stream_id, seq, event_id, event_type, schema_version,
                                     organization_id, workspace_id, node_id, source_type, source_id,
                                     correlation_id, causation_id, occurred_at, payload)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
        &[
            &new.stream_id,
            &new.seq,
            &new.event_id,
            &new.event_type,
            &new.schema_version,
            &new.organization_id,
            &new.workspace_id,
            &new.node_id,
            &new.source_type,
            &new.source_id,
            &new.correlation_id,
            &new.causation_id,
            &new.occurred_at,
            &new.payload,
        ],
    )
    .await?;
    Ok(())
}

// ---- daemon streams (docs/specs/WB-008-tasks.md 2.18) ----
//
// The caller holds the row lock of the node, so the counts and the inserts of one node never run
// beside each other.

/// Locks the row of a daemon stream of `node_id` and returns its `last_seq`. `None`: the node has no
/// such daemon stream; the row of anybody else is not locked.
pub async fn lock_daemon_stream(
    tx: &Tx<'_>,
    stream_id: Uuid,
    node_id: Uuid,
) -> Result<Option<i64>, StoreError> {
    Ok(tx
        .query_opt(
            "SELECT last_seq FROM event_stream
             WHERE stream_id = $1 AND node_id = $2 AND kind = 'daemon' FOR UPDATE",
            &[&stream_id, &node_id],
        )
        .await?
        .map(|r| r.get(0)))
}

/// Whether `node_id` must not use `id` as a new daemon stream or as its boot id (06 section 5,
/// step 0): a worker has it, or a stream that is not a daemon stream of this node, or it is the last
/// boot id of another node.
pub async fn get_stream_id_taken(
    c: &impl GenericClient,
    id: Uuid,
    node_id: Uuid,
) -> Result<bool, StoreError> {
    Ok(c.query_one(
        "SELECT EXISTS (SELECT 1 FROM worker_instance WHERE id = $1)
             OR EXISTS (SELECT 1 FROM event_stream WHERE stream_id = $1
                        AND (kind <> 'daemon' OR node_id IS DISTINCT FROM $2))
             OR EXISTS (SELECT 1 FROM execution_node WHERE last_boot_id = $1 AND id <> $2)",
        &[&id, &node_id],
    )
    .await?
    .get(0))
}

/// A new daemon stream, counter 0. `false`: a stream with this id exists, also one that another
/// transaction made while this one waited.
pub async fn insert_daemon_stream(
    tx: &Tx<'_>,
    stream_id: Uuid,
    node_id: Uuid,
    organization_id: Uuid,
) -> Result<bool, StoreError> {
    let n = tx
        .execute(
            "INSERT INTO event_stream (stream_id, kind, organization_id, node_id)
             VALUES ($1, 'daemon', $2, $3) ON CONFLICT (stream_id) DO NOTHING",
            &[&stream_id, &organization_id, &node_id],
        )
        .await?;
    Ok(n == 1)
}

/// The daemon streams of a node made in the last hour, and the milliseconds until the oldest of
/// them leaves that hour (0 when there is none). Both by database time.
pub async fn count_new_daemon_streams(
    c: &impl GenericClient,
    node_id: Uuid,
) -> Result<(i64, i64), StoreError> {
    let row = c
        .query_one(
            "SELECT count(*), coalesce(ceil(extract(epoch FROM
                        min(created_at) + interval '1 hour' - now()) * 1000), 0)::bigint
             FROM event_stream
             WHERE node_id = $1 AND kind = 'daemon' AND created_at > now() - interval '1 hour'",
            &[&node_id],
        )
        .await?;
    Ok((row.get(0), row.get(1)))
}

/// The placeholders of a node in the last hour. Served by `platform_event_node_only_idx`, so the
/// condition `workflow_run_id IS NULL` stays.
pub async fn count_quarantined(c: &impl GenericClient, node_id: Uuid) -> Result<i64, StoreError> {
    Ok(c.query_one(
        "SELECT count(*) FROM platform_event
         WHERE node_id = $1 AND workflow_run_id IS NULL AND disposition = 'quarantined'
           AND recorded_at > now() - interval '1 hour'",
        &[&node_id],
    )
    .await?
    .get(0))
}

/// The event id the sender claimed for each stored number `from..=to` of a stream, in order. For a
/// placeholder it is in the payload, for any other row it is the event id.
pub async fn list_claimed_event_ids(
    c: &impl GenericClient,
    stream_id: Uuid,
    from: i64,
    to: i64,
) -> Result<Vec<(i64, Option<Uuid>)>, StoreError> {
    let rows = c
        .query(
            "SELECT seq, CASE WHEN disposition = 'quarantined'
                             THEN (payload->>'claimedEventId')::uuid ELSE event_id END
             FROM platform_event WHERE stream_id = $1 AND seq BETWEEN $2 AND $3 ORDER BY seq",
            &[&stream_id, &from, &to],
        )
        .await?;
    Ok(rows.iter().map(|r| (r.get(0), r.get(1))).collect())
}

/// The placeholder of an event that is not accepted (06 section 5). It holds its number, and only
/// values that the server parsed or computed.
pub struct Placeholder<'a> {
    pub seq: i64,
    /// New, made by the server.
    pub event_id: Uuid,
    /// New, made by the server.
    pub correlation_id: Uuid,
    /// A name of 06 section 4, or `UNKNOWN`.
    pub event_type: &'a str,
    /// `{reason, claimedEventId, eventType, bytes, sha256}`.
    pub payload: Value,
}

/// All `rows` in one statement: stream `stream_id` of node `node_id`, source `daemon`, disposition
/// `quarantined`, database time, no other id and no fence.
pub async fn insert_quarantined(
    tx: &Tx<'_>,
    stream_id: Uuid,
    organization_id: Uuid,
    node_id: Uuid,
    rows: &[Placeholder<'_>],
) -> Result<(), StoreError> {
    let seqs: Vec<i64> = rows.iter().map(|r| r.seq).collect();
    let event_ids: Vec<Uuid> = rows.iter().map(|r| r.event_id).collect();
    let types: Vec<&str> = rows.iter().map(|r| r.event_type).collect();
    let correlations: Vec<Uuid> = rows.iter().map(|r| r.correlation_id).collect();
    let payloads: Vec<&Value> = rows.iter().map(|r| &r.payload).collect();
    tx.execute(
        "INSERT INTO platform_event (stream_id, seq, event_id, event_type, schema_version,
                                     organization_id, node_id, source_type, source_id,
                                     correlation_id, occurred_at, payload, disposition)
         SELECT $1, r.seq, r.event_id, r.event_type, 1, $2, $3, 'daemon', $3::uuid::text,
                r.correlation_id, now(), r.payload, 'quarantined'
         FROM unnest($4::bigint[], $5::uuid[], $6::text[], $7::uuid[], $8::jsonb[])
              AS r (seq, event_id, event_type, correlation_id, payload)",
        &[
            &stream_id,
            &organization_id,
            &node_id,
            &seqs,
            &event_ids,
            &types,
            &correlations,
            &payloads,
        ],
    )
    .await?;
    Ok(())
}

/// The counter of a daemon stream whose row the transaction holds.
pub async fn update_daemon_stream_seq(
    tx: &Tx<'_>,
    stream_id: Uuid,
    last_seq: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE event_stream SET last_seq = $2 WHERE stream_id = $1 AND kind = 'daemon'",
        &[&stream_id, &last_seq],
    )
    .await?;
    Ok(())
}

// ---- the run stream (docs/specs/WB-011-tasks.md 2.6, 2.7) ----

/// The stream of a run: `stream_id = run_id`, kind `run`, counter 0 (docs/p0/06 section 3). The run
/// row must exist (foreign key). A second call does nothing.
pub async fn insert_run_stream(
    tx: &Tx<'_>,
    run_id: Uuid,
    organization_id: Uuid,
) -> Result<bool, StoreError> {
    let n = tx
        .execute(
            "INSERT INTO event_stream (stream_id, kind, organization_id, workflow_run_id)
             VALUES ($1, 'run', $2, $1) ON CONFLICT (stream_id) DO NOTHING",
            &[&run_id, &organization_id],
        )
        .await?;
    Ok(n == 1)
}

/// Takes `n` sequence numbers of a stream at once and returns the first one: the caller uses
/// `first..first + n`. The UPDATE keeps the row lock to commit, so no other writer interleaves.
/// `None`: no such stream.
pub async fn update_stream_last_seq_by(
    tx: &Tx<'_>,
    stream_id: Uuid,
    n: i64,
) -> Result<Option<i64>, StoreError> {
    Ok(tx
        .query_opt(
            "UPDATE event_stream SET last_seq = last_seq + $2 WHERE stream_id = $1
             RETURNING last_seq - $2 + 1",
            &[&stream_id, &n],
        )
        .await?
        .map(|r| r.get(0)))
}

/// What the events of one run stream have in common. The ids come from the stored run.
pub struct RunStreamContext {
    /// The run id: the stream id, the `workflow_run_id` and the correlation id of every event.
    pub run_id: Uuid,
    pub organization_id: Uuid,
    pub workspace_id: Uuid,
    pub project_id: Uuid,
}

/// One event of a run stream, built from a `PlatformEvent` that `wb-domain` checked. Source
/// `platform`, `wb-server`; no node, no worker, no causation; disposition `accepted`.
pub struct NewRunEvent<'a> {
    pub seq: i64,
    pub event_id: Uuid,
    pub event_type: &'a str,
    pub schema_version: i32,
    pub task_id: Option<Uuid>,
    pub execution_id: Option<Uuid>,
    pub fence: Option<i64>,
    pub occurred_at: OffsetDateTime,
    pub payload: &'a Value,
}

/// All `events` of one stream in one statement. The primary key `(stream_id, seq)` refuses a repeat.
pub async fn insert_run_events(
    tx: &Tx<'_>,
    ctx: &RunStreamContext,
    events: &[NewRunEvent<'_>],
) -> Result<(), StoreError> {
    let seqs: Vec<i64> = events.iter().map(|e| e.seq).collect();
    let ids: Vec<Uuid> = events.iter().map(|e| e.event_id).collect();
    let types: Vec<&str> = events.iter().map(|e| e.event_type).collect();
    let versions: Vec<i32> = events.iter().map(|e| e.schema_version).collect();
    let tasks: Vec<Option<Uuid>> = events.iter().map(|e| e.task_id).collect();
    let executions: Vec<Option<Uuid>> = events.iter().map(|e| e.execution_id).collect();
    let fences: Vec<Option<i64>> = events.iter().map(|e| e.fence).collect();
    let times: Vec<OffsetDateTime> = events.iter().map(|e| e.occurred_at).collect();
    let payloads: Vec<&Value> = events.iter().map(|e| e.payload).collect();
    tx.execute(
        "INSERT INTO platform_event (stream_id, seq, event_id, event_type, schema_version,
                                     organization_id, workspace_id, project_id, workflow_run_id,
                                     task_id, execution_id, fence, source_type, source_id,
                                     correlation_id, occurred_at, payload)
         SELECT $1, e.seq, e.event_id, e.event_type, e.schema_version, $2, $3, $4, $1,
                e.task_id, e.execution_id, e.fence, 'platform', 'wb-server', $1, e.occurred_at,
                e.payload
           FROM unnest($5::bigint[], $6::uuid[], $7::text[], $8::int[], $9::uuid[], $10::uuid[],
                       $11::bigint[], $12::timestamptz[], $13::jsonb[])
                AS e (seq, event_id, event_type, schema_version, task_id, execution_id, fence,
                      occurred_at, payload)",
        &[
            &ctx.run_id,
            &ctx.organization_id,
            &ctx.workspace_id,
            &ctx.project_id,
            &seqs,
            &ids,
            &types,
            &versions,
            &tasks,
            &executions,
            &fences,
            &times,
            &payloads,
        ],
    )
    .await?;
    Ok(())
}

/// The stored events of a run for the history route: every stream of the run, `quarantined`
/// placeholders left out, ordered by `(stream_id, seq)`. `cursor` is the highest `seq` the client
/// has seen per stream (docs/p0/06 section 12, ĐX-06-10); a stream that is not in it starts at 1.
/// Seq is gapless in a stream, so reading `seq > cursor` per stream never skips an event.
pub async fn list_run_events(
    c: &impl GenericClient,
    run_id: Uuid,
    cursor: &[(Uuid, i64)],
    limit: i64,
) -> Result<Vec<wb_domain::entity::PlatformEventRow>, StoreError> {
    let streams: Vec<Uuid> = cursor.iter().map(|c| c.0).collect();
    let seqs: Vec<i64> = cursor.iter().map(|c| c.1).collect();
    c.query(
        "SELECT e.stream_id, e.seq, e.event_id, e.event_type, e.schema_version, e.organization_id,
                e.workspace_id, e.project_id, e.workflow_run_id, e.task_id, e.execution_id,
                e.node_id, e.worker_id, e.fence, e.source_type, e.source_id, e.correlation_id,
                e.causation_id, e.occurred_at, e.recorded_at, e.payload, e.disposition
           FROM platform_event e
           LEFT JOIN unnest($2::uuid[], $3::bigint[]) AS c (stream_id, seq)
             ON c.stream_id = e.stream_id
          WHERE e.workflow_run_id = $1 AND e.disposition <> 'quarantined'
            AND e.seq > COALESCE(c.seq, 0)
          ORDER BY e.stream_id, e.seq LIMIT $4",
        &[&run_id, &streams, &seqs, &limit],
    )
    .await?
    .iter()
    .map(event_row_from)
    .collect()
}

fn event_row_from(
    r: &tokio_postgres::Row,
) -> Result<wb_domain::entity::PlatformEventRow, StoreError> {
    use wb_domain::ids::{
        AgentExecutionId, EventId, NodeId, OrganizationId, ProjectId, StreamId, WorkerId,
        WorkflowRunId, WorkflowTaskId, WorkspaceId,
    };
    let bad = |what: &str| StoreError::Other(format!("stored event {what} does not read back"));
    let count = |i: usize, what: &str| -> Result<u64, StoreError> {
        u64::try_from(r.try_get::<_, i64>(i)?).map_err(|_| bad(what))
    };
    let disposition: String = r.try_get(21)?;
    Ok(wb_domain::entity::PlatformEventRow {
        stream_id: StreamId::from_uuid(r.try_get(0)?),
        seq: count(1, "sequence")?,
        event_id: EventId::from_uuid(r.try_get(2)?),
        event_type: r.try_get(3)?,
        schema_version: u32::try_from(r.try_get::<_, i32>(4)?).map_err(|_| bad("version"))?,
        organization_id: OrganizationId::from_uuid(r.try_get(5)?),
        workspace_id: r.try_get::<_, Option<Uuid>>(6)?.map(WorkspaceId::from_uuid),
        project_id: r.try_get::<_, Option<Uuid>>(7)?.map(ProjectId::from_uuid),
        workflow_run_id: r
            .try_get::<_, Option<Uuid>>(8)?
            .map(WorkflowRunId::from_uuid),
        task_id: r
            .try_get::<_, Option<Uuid>>(9)?
            .map(WorkflowTaskId::from_uuid),
        execution_id: r
            .try_get::<_, Option<Uuid>>(10)?
            .map(AgentExecutionId::from_uuid),
        node_id: r.try_get::<_, Option<Uuid>>(11)?.map(NodeId::from_uuid),
        worker_id: r.try_get::<_, Option<Uuid>>(12)?.map(WorkerId::from_uuid),
        fence: r
            .try_get::<_, Option<i64>>(13)?
            .map(|f| u64::try_from(f).map_err(|_| bad("fence")))
            .transpose()?,
        source_type: r.try_get(14)?,
        source_id: r.try_get(15)?,
        correlation_id: r.try_get(16)?,
        causation_id: r.try_get(17)?,
        occurred_at: r.try_get(18)?,
        recorded_at: r.try_get(19)?,
        payload: r.try_get(20)?,
        disposition: disposition.parse().map_err(|_| bad("disposition"))?,
    })
}
