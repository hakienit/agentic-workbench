//! Break-glass: the one change of a stored event or audit record (WB-009 2.6, 2.8; ADR-0028).
//! The only caller is `crates/wb-server/src/break_glass.rs`, with the owner role. Migration 0002
//! enforces the rules; this module names the refusals and never reads the content it replaces.

use uuid::Uuid;

use crate::audit::{canonical_json, list_audit};
use crate::db::{GenericClient, StoreError, Tx};
use crate::migrate::{SchemaStatus, checksum, schema_status};

/// The closed list of the reason codes, the same as in migration 0002.
pub const REASONS: [&str; 2] = ["secret_leaked", "secret_suspected"];

/// Why a target is not redacted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Unknown,
    AlreadyRedacted,
    Quarantined,
    BreakGlassRecord,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unknown => "no such target",
            Self::AlreadyRedacted => "the target is redacted already",
            Self::Quarantined => "a quarantine placeholder cannot be redacted",
            Self::BreakGlassRecord => "a data.break_glass record cannot be redacted",
        })
    }
}

/// What the `data.break_glass` record of a redaction needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redacted {
    pub organization_id: Option<Uuid>,
    /// SHA-256 as lowercase hex: of the tombstone for an event, of the whole record after the
    /// redaction for an audit record (2.6).
    pub new_content_sha256: String,
}

/// Why this session must not run break-glass, or `None`: the schema is not the one of this binary,
/// the role does not own the two tables, or a trigger that migration 0002 checked once is no longer
/// there and enabled.
pub async fn get_refusal(c: &impl GenericClient) -> Result<Option<&'static str>, StoreError> {
    if schema_status(c).await? != SchemaStatus::Current {
        return Ok(Some(
            "the database schema is not the one of this binary: see `wb-server migrate`",
        ));
    }
    let row = c
        .query_one(
            "SELECT
               (SELECT bool_and(pg_catalog.pg_has_role(current_user, relowner, 'USAGE'))
                  FROM pg_catalog.pg_class
                 WHERE oid IN ('public.platform_event'::regclass, 'public.audit_record'::regclass)),
               (SELECT count(*) FROM (VALUES
                    ('platform_event', 'platform_event_immutable', 'wb_redaction_only'),
                    ('audit_record', 'audit_record_immutable', 'wb_redaction_only'),
                    ('platform_event', 'platform_event_no_truncate', 'wb_forbid_mutation'),
                    ('audit_record', 'audit_record_no_truncate', 'wb_forbid_mutation'),
                    ('execution_policy_snapshot', 'execution_policy_snapshot_immutable',
                     'wb_forbid_mutation'),
                    ('execution_policy_snapshot', 'execution_policy_snapshot_no_truncate',
                     'wb_forbid_mutation')
                  ) AS t(tbl, name, func)
                  JOIN pg_catalog.pg_trigger g
                    ON g.tgrelid = to_regclass('public.' || t.tbl) AND g.tgname = t.name
                   AND g.tgenabled IN ('O', 'A')
                   AND g.tgfoid = to_regprocedure('public.' || t.func || '()'))",
            &[],
        )
        .await?;
    if row.try_get::<_, Option<bool>>(0)? != Some(true) {
        return Ok(Some(
            "the role of this session does not own platform_event and audit_record",
        ));
    }
    if row.try_get::<_, i64>(1)? != 6 {
        return Ok(Some(
            "a trigger that protects events, audit records or policy snapshots is missing, \
             disabled or changed: find out why and restore it first",
        ));
    }
    Ok(None)
}

/// Opens the exception for this transaction and returns the tombstone as canonical JSON (the rule
/// of ADR-0020), stamped with `now()` of the transaction.
async fn tombstone(tx: &Tx<'_>, reason: &str) -> Result<String, StoreError> {
    if !REASONS.contains(&reason) {
        return Err(StoreError::Other("unknown reason code".into()));
    }
    tx.batch_execute("SET LOCAL wb.break_glass = 'on'; SET LOCAL lock_timeout = '30s'")
        .await?;
    let at: String = tx
        .query_one(
            r#"SELECT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"')"#,
            &[],
        )
        .await?
        .try_get(0)?;
    Ok(format!(
        r#"{{"at":"{at}","reason":"{reason}","redacted_by_break_glass":true}}"#
    ))
}

/// Replaces the payload of one event by a tombstone. The caller appends the audit record in `tx`
/// and commits; dropping `tx` undoes everything.
pub async fn set_event_tombstone(
    tx: &Tx<'_>,
    stream_id: Uuid,
    seq: i64,
    reason: &str,
) -> Result<Result<Redacted, Refusal>, StoreError> {
    let content = tombstone(tx, reason).await?;
    let Some(row) = tx
        .query_opt(
            "SELECT organization_id, public.wb_is_tombstone(payload), disposition
               FROM public.platform_event WHERE stream_id = $1 AND seq = $2 FOR UPDATE",
            &[&stream_id, &seq],
        )
        .await?
    else {
        return Ok(Err(Refusal::Unknown));
    };
    if row.try_get(1)? {
        return Ok(Err(Refusal::AlreadyRedacted));
    }
    if row.try_get::<_, &str>(2)? == "quarantined" {
        return Ok(Err(Refusal::Quarantined));
    }
    tx.execute(
        "UPDATE public.platform_event SET payload = $3::text::jsonb
          WHERE stream_id = $1 AND seq = $2",
        &[&stream_id, &seq, &content],
    )
    .await?;
    Ok(Ok(Redacted {
        organization_id: Some(row.try_get(0)?),
        new_content_sha256: checksum(&content),
    }))
}

/// The same for the `details` of one audit record. `hash` and `prev_hash` stay.
pub async fn set_audit_tombstone(
    tx: &Tx<'_>,
    id: Uuid,
    reason: &str,
) -> Result<Result<Redacted, Refusal>, StoreError> {
    let content = tombstone(tx, reason).await?;
    let Some(row) = tx
        .query_opt(
            "SELECT organization_id, public.wb_is_tombstone(details), action, chain_seq
               FROM public.audit_record WHERE id = $1 FOR UPDATE",
            &[&id],
        )
        .await?
    else {
        return Ok(Err(Refusal::Unknown));
    };
    if row.try_get(1)? {
        return Ok(Err(Refusal::AlreadyRedacted));
    }
    if row.try_get::<_, &str>(2)? == "data.break_glass" {
        return Ok(Err(Refusal::BreakGlassRecord));
    }
    let chain_seq: i64 = row.try_get(3)?;
    tx.execute(
        "UPDATE public.audit_record SET details = $2::text::jsonb WHERE id = $1",
        &[&id, &content],
    )
    .await?;
    // The record as it is stored now, for its hash.
    let stored = list_audit(tx, Some(chain_seq + 1), 1).await?;
    let Some(stored) = stored.first().filter(|r| r.id == id) else {
        return Err(StoreError::Other("the redacted record is gone".into()));
    };
    Ok(Ok(Redacted {
        organization_id: row.try_get(0)?,
        new_content_sha256: checksum(canonical_json(stored)),
    }))
}

/// `chain_seq` and `hash` of the `data.break_glass` record that names a target, if there is one.
/// Index: `audit_record_target_idx`.
pub async fn get_redaction_record(
    c: &impl GenericClient,
    target_type: &str,
    target_id: &str,
) -> Result<Option<(i64, Vec<u8>)>, StoreError> {
    c.query_opt(
        "SELECT chain_seq, hash FROM public.audit_record
          WHERE target_type = $1 AND target_id = $2 AND action = 'data.break_glass'
          ORDER BY chain_seq DESC LIMIT 1",
        &[&target_type, &target_id],
    )
    .await?
    .map(|r| Ok((r.try_get(0)?, r.try_get(1)?)))
    .transpose()
}

/// One page of the search: the events after `after` in key order, with `payload` as text.
pub async fn list_event_page(
    c: &impl GenericClient,
    after: (Uuid, i64),
    limit: i64,
) -> Result<Vec<(Uuid, i64, String)>, StoreError> {
    c.query(
        "SELECT stream_id, seq, payload::text FROM public.platform_event
          WHERE (stream_id, seq) > ($1, $2) ORDER BY stream_id, seq LIMIT $3",
        &[&after.0, &after.1, &limit],
    )
    .await?
    .iter()
    .map(|r| Ok((r.try_get(0)?, r.try_get(1)?, r.try_get(2)?)))
    .collect()
}

/// One page of the search: the audit records after `after` (a `chain_seq`), with `details` as text.
pub async fn list_audit_page(
    c: &impl GenericClient,
    after: i64,
    limit: i64,
) -> Result<Vec<(i64, Uuid, String)>, StoreError> {
    c.query(
        "SELECT chain_seq, id, details::text FROM public.audit_record
          WHERE chain_seq > $1 ORDER BY chain_seq LIMIT $2",
        &[&after, &limit],
    )
    .await?
    .iter()
    .map(|r| Ok((r.try_get(0)?, r.try_get(1)?, r.try_get(2)?)))
    .collect()
}
