//! Event stream reads and writes (docs/specs/WB-008-tasks.md 2.9, 2.10). Writers are called only from
//! `wb-server` `node_gateway` (CI-03). Daemon and worker events arrive with part D, except the node events (`NODE_REGISTERED`, `NODE_AVAILABLE`, `NODE_UNAVAILABLE`), whose writer is `insert_platform_event`. A node stream has the id of the node (docs/p0/06 section 3), so it is found by primary
//! key and a node has at most one.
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
// ponytail: `execution_node` has no index on `last_boot_id`; the next migration adds it.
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
// ponytail: `event_stream` has no index by node; scanned only for a new stream or a new boot id.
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
