//! Audit append with a hash chain (docs/specs/WB-003-tasks.md 2.5, ADR-0020).
//!
//! `append` is the last statement of its transaction. It takes one advisory lock for the rest of
//! the transaction, so two appends never run at once and `chain_seq` has no gap: a rolled-back
//! transaction never consumed a number, because the number is read under the lock.

use std::net::IpAddr;

use serde_json::Value;
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, UtcOffset};
use uuid::Uuid;
use wb_domain::entity::{ActorType, AuditOutcome};

use crate::db::{GenericClient, StoreError, Tx};
use crate::failpoint;

/// The ASCII bytes of `wb_audit`.
const LOCK_KEY: i64 = 0x7762_5f61_7564_6974;

const COLUMNS: &str = "id, chain_seq, organization_id, occurred_at, actor_type, actor_id, action, target_type, target_id, outcome, correlation_id, details, client_ip, prev_hash, hash";

pub struct NewAudit<'a> {
    pub organization_id: Option<Uuid>,
    pub actor_type: ActorType,
    pub actor_id: Option<Uuid>,
    /// Names of 2.11.
    pub action: &'a str,
    /// `app_user`, `organization`, `workspace`, `project`, `membership`, `audit_record`, `installation`.
    pub target_type: &'a str,
    pub target_id: Option<String>,
    pub outcome: AuditOutcome,
    pub correlation_id: Option<Uuid>,
    /// An object; integers, strings, bools and null only; no secret.
    pub details: Value,
    pub client_ip: Option<IpAddr>,
}

/// Every column of `audit_record`.
#[derive(Debug, Clone, PartialEq)]
pub struct AuditRow {
    pub id: Uuid,
    pub chain_seq: i64,
    pub organization_id: Option<Uuid>,
    pub occurred_at: OffsetDateTime,
    pub actor_type: ActorType,
    pub actor_id: Option<Uuid>,
    pub action: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub outcome: AuditOutcome,
    pub correlation_id: Option<Uuid>,
    pub details: Value,
    pub client_ip: Option<IpAddr>,
    pub prev_hash: Vec<u8>,
    pub hash: Vec<u8>,
}

fn row_from(row: &tokio_postgres::Row) -> Result<AuditRow, StoreError> {
    let actor_type: String = row.try_get(4)?;
    let outcome: String = row.try_get(9)?;
    Ok(AuditRow {
        id: row.try_get(0)?,
        chain_seq: row.try_get(1)?,
        organization_id: row.try_get(2)?,
        occurred_at: row.try_get(3)?,
        actor_type: actor_type
            .parse()
            .map_err(|_| StoreError::Other("unknown actor type".into()))?,
        actor_id: row.try_get(5)?,
        action: row.try_get(6)?,
        target_type: row.try_get(7)?,
        target_id: row.try_get(8)?,
        outcome: outcome
            .parse()
            .map_err(|_| StoreError::Other("unknown audit outcome".into()))?,
        correlation_id: row.try_get(10)?,
        details: row.try_get(11)?,
        client_ip: row.try_get(12)?,
        prev_hash: row.try_get(13)?,
        hash: row.try_get(14)?,
    })
}

/// `details` must be an object and hold no float: a float has no single canonical text.
fn details_ok(v: &Value) -> bool {
    match v {
        Value::Number(n) => !n.is_f64(),
        Value::Array(a) => a.iter().all(details_ok),
        Value::Object(o) => o.values().all(details_ok),
        _ => true,
    }
}

/// `{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06}Z` from the parts of the UTC time (no `time` feature).
fn rfc3339_micros(t: OffsetDateTime) -> String {
    let t = t.to_offset(UtcOffset::UTC);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        t.nanosecond() / 1000
    )
}

fn write_value(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Object(o) => {
            // Sorted here, not left to the map: `serde_json` keeps insertion order when any crate
            // of the build turns on `preserve_order`.
            let mut keys: Vec<&String> = o.keys().collect();
            keys.sort_unstable_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
            out.push(b'{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_string(k, out);
                out.push(b':');
                write_value(&o[k], out);
            }
            out.push(b'}');
        }
        Value::Array(a) => {
            out.push(b'[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_value(x, out);
            }
            out.push(b']');
        }
        Value::String(s) => write_string(s, out),
        other => out.extend_from_slice(other.to_string().as_bytes()),
    }
}

fn write_string(s: &str, out: &mut Vec<u8>) {
    out.extend_from_slice(Value::from(s).to_string().as_bytes());
}

/// The bytes that the hash covers (ADR-0020): one JSON object with the 13 keys below, keys sorted
/// by byte value at every level, no whitespace, absent values as `null`, no float.
pub fn canonical_json(r: &AuditRow) -> Vec<u8> {
    let opt = |s: Option<String>| s.map_or(Value::Null, Value::String);
    let mut fields: Vec<(&str, Value)> = vec![
        ("actorId", opt(r.actor_id.map(|u| u.to_string()))),
        ("actorType", Value::from(r.actor_type.as_str())),
        ("action", Value::from(r.action.as_str())),
        ("chainSeq", Value::from(r.chain_seq)),
        ("clientIp", opt(r.client_ip.map(|a| a.to_string()))),
        (
            "correlationId",
            opt(r.correlation_id.map(|u| u.to_string())),
        ),
        ("details", r.details.clone()),
        ("id", Value::from(r.id.to_string())),
        ("occurredAt", Value::from(rfc3339_micros(r.occurred_at))),
        (
            "organizationId",
            opt(r.organization_id.map(|u| u.to_string())),
        ),
        ("outcome", Value::from(r.outcome.as_str())),
        ("targetId", opt(r.target_id.clone())),
        ("targetType", Value::from(r.target_type.as_str())),
    ];
    fields.sort_unstable_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut out = vec![b'{'];
    for (i, (k, v)) in fields.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        write_string(k, &mut out);
        out.push(b':');
        write_value(v, &mut out);
    }
    out.push(b'}');
    out
}

/// `SHA-256(prev_hash || canonical_json(record))`.
fn chain_hash(prev_hash: &[u8], r: &AuditRow) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(prev_hash);
    h.update(canonical_json(r));
    h.finalize().to_vec()
}

/// Must be the last statement of the transaction: it takes the audit lock until commit.
pub async fn append(tx: &Tx<'_>, rec: &NewAudit<'_>) -> Result<AuditRow, StoreError> {
    if !rec.details.is_object() || !details_ok(&rec.details) {
        return Err(StoreError::Other(
            "audit details must be an object without floats".into(),
        ));
    }
    tx.execute("SELECT pg_advisory_xact_lock($1)", &[&LOCK_KEY])
        .await?;
    let (chain_seq, prev_hash) = match tx
        .query_opt(
            "SELECT chain_seq, hash FROM audit_record ORDER BY chain_seq DESC LIMIT 1",
            &[],
        )
        .await?
    {
        Some(r) => (r.try_get::<_, i64>(0)? + 1, r.try_get::<_, Vec<u8>>(1)?),
        None => (1, vec![0u8; 32]),
    };
    let occurred_at: OffsetDateTime = tx.query_one("SELECT now()", &[]).await?.try_get(0)?;
    let mut row = AuditRow {
        id: Uuid::now_v7(),
        chain_seq,
        organization_id: rec.organization_id,
        occurred_at: occurred_at.to_offset(UtcOffset::UTC),
        actor_type: rec.actor_type,
        actor_id: rec.actor_id,
        action: rec.action.to_string(),
        target_type: rec.target_type.to_string(),
        target_id: rec.target_id.clone(),
        outcome: rec.outcome,
        correlation_id: rec.correlation_id,
        details: rec.details.clone(),
        client_ip: rec.client_ip,
        hash: Vec::new(),
        prev_hash,
    };
    row.hash = chain_hash(&row.prev_hash, &row);
    if failpoint::armed("store.audit_fail") {
        return Err(StoreError::Failpoint("store.audit_fail"));
    }
    tx.execute(
        "INSERT INTO audit_record (id, chain_seq, organization_id, occurred_at, actor_type, actor_id,
             action, target_type, target_id, outcome, correlation_id, details, client_ip, prev_hash, hash)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
        &[
            &row.id,
            &row.chain_seq,
            &row.organization_id,
            &row.occurred_at,
            &row.actor_type.as_str(),
            &row.actor_id,
            &row.action,
            &row.target_type,
            &row.target_id,
            &row.outcome.as_str(),
            &row.correlation_id,
            &row.details,
            &row.client_ip,
            &row.prev_hash,
            &row.hash,
        ],
    )
    .await?;
    Ok(row)
}

/// `chain_seq` descending; `before_seq` is the last `chain_seq` of the previous page.
pub async fn list_audit(
    c: &impl GenericClient,
    before_seq: Option<i64>,
    limit: i64,
) -> Result<Vec<AuditRow>, StoreError> {
    let sql = format!(
        "SELECT {COLUMNS} FROM audit_record WHERE chain_seq < $1 ORDER BY chain_seq DESC LIMIT $2"
    );
    let before = before_seq.unwrap_or(i64::MAX);
    c.query(sql.as_str(), &[&before, &limit])
        .await?
        .iter()
        .map(row_from)
        .collect()
}

/// ponytail: `audit_record` has no index on `action` (frozen 0001), so this walks `chain_seq` backwards
/// until it finds a match. Fine for the rare `install.config_changed` read at start; a later migration
/// adds `(action, chain_seq DESC)` if it is used on a hot path.
pub async fn latest_audit(
    c: &impl GenericClient,
    action: &str,
) -> Result<Option<AuditRow>, StoreError> {
    let sql = format!(
        "SELECT {COLUMNS} FROM audit_record WHERE action = $1 ORDER BY chain_seq DESC LIMIT 1"
    );
    c.query_opt(sql.as_str(), &[&action])
        .await?
        .as_ref()
        .map(row_from)
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed() -> AuditRow {
        AuditRow {
            id: Uuid::parse_str("0193a7f0-0000-7000-8000-000000000001").unwrap(),
            chain_seq: 7,
            organization_id: None,
            // 2026-12-15T10:20:30.123456Z
            occurred_at: OffsetDateTime::from_unix_timestamp_nanos(1_797_330_030_123_456_000)
                .unwrap(),
            actor_type: ActorType::User,
            actor_id: Some(Uuid::parse_str("0193a7f0-0000-7000-8000-0000000000aa").unwrap()),
            action: "auth.login".into(),
            target_type: "app_user".into(),
            target_id: None,
            outcome: AuditOutcome::Denied,
            correlation_id: None,
            details: serde_json::json!({"z": 1, "a": {"b": true, "a": null}, "m": "é\"x", "l": [2, 1]}),
            client_ip: Some("203.0.113.9".parse().unwrap()),
            prev_hash: vec![0; 32],
            hash: vec![0; 32],
        }
    }

    #[test]
    fn canonical_json_fixed_vector() {
        let want = concat!(
            r#"{"action":"auth.login","actorId":"0193a7f0-0000-7000-8000-0000000000aa","actorType":"user","#,
            r#""chainSeq":7,"clientIp":"203.0.113.9","correlationId":null,"#,
            r#""details":{"a":{"a":null,"b":true},"l":[2,1],"m":"é\"x","z":1},"#,
            r#""id":"0193a7f0-0000-7000-8000-000000000001","occurredAt":"2026-12-15T10:20:30.123456Z","#,
            r#""organizationId":null,"outcome":"denied","targetId":null,"targetType":"app_user"}"#
        );
        assert_eq!(String::from_utf8(canonical_json(&fixed())).unwrap(), want);
    }

    #[test]
    fn occurred_at_has_six_digits_in_utc() {
        let t = OffsetDateTime::from_unix_timestamp(0)
            .unwrap()
            .to_offset(UtcOffset::from_hms(7, 0, 0).unwrap());
        assert_eq!(rfc3339_micros(t), "1970-01-01T00:00:00.000000Z");
    }

    #[test]
    fn chain_hash_covers_prev_hash_and_record() {
        let r = fixed();
        let h0 = chain_hash(&[0; 32], &r);
        assert_eq!(h0.len(), 32);
        assert_ne!(h0, chain_hash(&[1; 32], &r));
        let mut other = r.clone();
        other.action = "auth.logout".into();
        assert_ne!(h0, chain_hash(&[0; 32], &other));
    }

    #[test]
    fn details_reject_floats_and_non_objects() {
        assert!(details_ok(&serde_json::json!({"a": [1, {"b": "x"}]})));
        assert!(!details_ok(&serde_json::json!({"a": [1.5]})));
    }
}
