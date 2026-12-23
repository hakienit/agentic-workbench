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
