//! Node, enrollment token and CA reads and writes (docs/specs/WB-008-tasks.md 2.5, 2.10). Writers are
//! called only from `wb-server` `node_gateway` (CI-03). The clock is Postgres' `now()`.
//!
//! Lock order of the node channel: `enrollment_token`, `app_user`, `execution_node`, `event_stream`,
//! audit last. Every "exactly one" below is a conditional write whose row count decides.
//!
//! CI-03 names every `pub fn` of this file: a writer prefix (`insert_`, `update_`, ...) or a reader
//! prefix (`get_`, `list_`, ...). A helper without one stays private.

use time::OffsetDateTime;
use uuid::Uuid;
use wb_domain::entity::{MemberRole, NodeStatus};
use wb_domain::values::NodeKind;

use crate::db::{GenericClient, StoreError, Tx};

// ---- rows ----

/// A node as the API shows it: no certificate, serial or key material (`pubkey_sha256` is a public
/// hash). `disabled_automatically` is `status = 'disabled' AND disabled_by IS NULL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeRow {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub workspace_id: Option<Uuid>,
    pub name: String,
    pub kind: NodeKind,
    pub owner_user_id: Option<Uuid>,
    pub status: NodeStatus,
    pub pubkey_sha256: Option<String>,
    pub daemon_version: Option<String>,
    pub os: Option<String>,
    pub arch: Option<String>,
    pub capacity_total: i32,
    pub capacity_used: i32,
    pub last_heartbeat_at: Option<OffsetDateTime>,
    pub enrolled_at: Option<OffsetDateTime>,
    pub disabled_automatically: bool,
}

const NODE_COLUMNS: &str = "n.id, n.organization_id, n.workspace_id, n.name, n.kind, n.owner_user_id, n.status, n.pubkey_sha256, n.daemon_version, n.os, n.arch, n.capacity_total, n.capacity_used, n.last_heartbeat_at, n.enrolled_at, (n.status = 'disabled' AND n.disabled_by IS NULL)";
/// The same columns of an `UPDATE ... RETURNING` (no alias).
const NODE_COLUMNS_RETURNED: &str = "id, organization_id, workspace_id, name, kind, owner_user_id, status, pubkey_sha256, daemon_version, os, arch, capacity_total, capacity_used, last_heartbeat_at, enrolled_at, (status = 'disabled' AND disabled_by IS NULL)";

fn node_from(row: &tokio_postgres::Row) -> Result<NodeRow, StoreError> {
    let kind: String = row.try_get(4)?;
    let status: String = row.try_get(6)?;
    Ok(NodeRow {
        id: row.try_get(0)?,
        organization_id: row.try_get(1)?,
        workspace_id: row.try_get(2)?,
        name: row.try_get(3)?,
        kind: kind
            .parse()
            .map_err(|_| StoreError::Other("unknown node kind".into()))?,
        owner_user_id: row.try_get(5)?,
        status: status
            .parse()
            .map_err(|_| StoreError::Other("unknown node status".into()))?,
        pubkey_sha256: row.try_get(7)?,
        daemon_version: row.try_get(8)?,
        os: row.try_get(9)?,
        arch: row.try_get(10)?,
        capacity_total: row.try_get(11)?,
        capacity_used: row.try_get(12)?,
        last_heartbeat_at: row.try_get(13)?,
        enrolled_at: row.try_get(14)?,
        disabled_automatically: row.try_get(15)?,
    })
}

/// An enrollment token row. The hash of the secret is never read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrollmentTokenRow {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub node_kind: NodeKind,
    pub owner_user_id: Option<Uuid>,
    pub workspace_id: Option<Uuid>,
    pub reenroll_node_id: Option<Uuid>,
    pub created_by: Uuid,
    pub created_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
}

const TOKEN_COLUMNS: &str = "id, organization_id, node_kind, owner_user_id, workspace_id, reenroll_node_id, created_by, created_at, expires_at";

fn token_from(row: &tokio_postgres::Row) -> Result<EnrollmentTokenRow, StoreError> {
    let kind: String = row.try_get(2)?;
    Ok(EnrollmentTokenRow {
        id: row.try_get(0)?,
        organization_id: row.try_get(1)?,
        node_kind: kind
            .parse()
            .map_err(|_| StoreError::Other("unknown node kind".into()))?,
        owner_user_id: row.try_get(3)?,
        workspace_id: row.try_get(4)?,
        reenroll_node_id: row.try_get(5)?,
        created_by: row.try_get(6)?,
        created_at: row.try_get(7)?,
        expires_at: row.try_get(8)?,
    })
}

// ---- visibility (node.read; docs/p0/08 section 2) ----

/// A node is visible to `$1` when it is a personal node they own, or they hold a membership at its organization or at its
/// workspace (`node.read` is held by every role), and neither is archived. The scope comes from the
/// stored row. `n` is the node, `o` its organization.
pub(crate) const VISIBLE: &str = "o.archived_at IS NULL
     AND (n.workspace_id IS NULL OR NOT EXISTS
            (SELECT 1 FROM workspace w WHERE w.id = n.workspace_id AND w.archived_at IS NOT NULL))
     AND ((n.kind = 'personal' AND n.owner_user_id = $1) OR EXISTS
            (SELECT 1 FROM membership m
              WHERE m.user_id = $1 AND m.organization_id = n.organization_id AND m.project_id IS NULL
                AND (m.workspace_id IS NULL OR m.workspace_id = n.workspace_id)))";

/// `None`: the node does not exist or the caller cannot see it (the same answer: 404).
pub async fn get_node_visible(
    c: &impl GenericClient,
    user_id: Uuid,
    node_id: Uuid,
) -> Result<Option<NodeRow>, StoreError> {
    let sql = format!(
        "SELECT {NODE_COLUMNS} FROM execution_node n JOIN organization o ON o.id = n.organization_id
         WHERE n.id = $2 AND {VISIBLE}"
    );
    c.query_opt(sql.as_str(), &[&user_id, &node_id])
        .await?
        .map(|r| node_from(&r))
        .transpose()
}

/// Id ascending, keyset: `after` is the id of the last item of the previous page. One statement,
/// filtered by membership inside the query. The primary key serves the range, the membership index
/// `membership_org_user_idx` the filter (EXPLAIN on 40 000 nodes and 2 000 members: index scan on
/// the primary key, index probe on `membership_org_user_idx` inside the query for each candidate
/// row; one statement, no query per row from Rust).
// ponytail: a user who sees few nodes makes the scan walk the id range, so the cost is bounded by
// the number of nodes (a few hundred at P0). Add an index (organization_id, id) and drive the
// query from the memberships if nodes pass about 10^4.
pub async fn list_nodes_visible(
    c: &impl GenericClient,
    user_id: Uuid,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<NodeRow>, StoreError> {
    let sql = format!(
        "SELECT {NODE_COLUMNS} FROM execution_node n JOIN organization o ON o.id = n.organization_id
         WHERE n.id > $2 AND {VISIBLE} ORDER BY n.id LIMIT $3"
    );
    // The nil UUID sorts before every UUIDv7.
    let after = after.unwrap_or(Uuid::nil());
    c.query(sql.as_str(), &[&user_id, &after, &limit])
        .await?
        .iter()
        .map(node_from)
        .collect()
}

// ---- enrollment token ----

pub struct NewEnrollmentToken<'a> {
    pub organization_id: Uuid,
    /// Lower-case hex SHA-256 of the secret part (the table refuses any other shape).
    pub token_hash: &'a str,
    pub node_kind: NodeKind,
    /// The creator, for a personal node.
    pub owner_user_id: Option<Uuid>,
    pub workspace_id: Option<Uuid>,
    pub reenroll_node_id: Option<Uuid>,
    pub created_by: Uuid,
    /// `expires_at` is Postgres `now()` plus this.
    pub ttl_seconds: i64,
}

pub async fn insert_enrollment_token(
    tx: &Tx<'_>,
    new: &NewEnrollmentToken<'_>,
) -> Result<EnrollmentTokenRow, StoreError> {
    let sql = format!(
        "INSERT INTO enrollment_token (id, organization_id, token_hash, node_kind, owner_user_id,
                                       workspace_id, reenroll_node_id, created_by, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, now() + $9::bigint * interval '1 second')
         RETURNING {TOKEN_COLUMNS}"
    );
    token_from(
        &tx.query_one(
            sql.as_str(),
            &[
                &Uuid::now_v7(),
                &new.organization_id,
                &new.token_hash,
                &new.node_kind.as_str(),
                &new.owner_user_id,
                &new.workspace_id,
                &new.reenroll_node_id,
                &new.created_by,
                &new.ttl_seconds,
            ],
        )
        .await?,
    )
}

/// The creator and the scope of a token, read inside the transaction that uses it, for the policy
/// function that created the token (docs/specs/WB-008-tasks.md 2.8) to run again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenGrant<'a> {
    pub token: &'a EnrollmentTokenRow,
    /// The creator's `is_installation_admin` flag.
    pub is_installation_admin: bool,
    /// The creator's membership role at the organization, and at the workspace of the token when it
    /// has one (`None`: no row there). Archived scopes never reach the policy function.
    pub org_role: Option<MemberRole>,
    pub workspace_role: Option<MemberRole>,
    /// For a re-enrollment token: the kind and owner of the node it names.
    pub reenroll_node: Option<ReenrollNode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReenrollNode {
    pub kind: NodeKind,
    pub owner_user_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenUse {
    Used(EnrollmentTokenRow),
    /// Unknown, used, expired, creator no longer active, scope gone, or the policy function said no.
    /// One answer for all of them: the caller must not tell them apart to anyone (no oracle). When
    /// the policy function said no, the token stays unused.
    Refused,
}

const SAVEPOINT: &str = "wb_token_recheck";

/// Marks the token used with one conditional UPDATE (exactly one of two racing callers gets a row),
/// then, in the same transaction, reads the creator `FOR SHARE` with their memberships and runs
/// `allowed` on them. `allowed` is the policy function of the route that created the token. When
/// it says no, the use is undone with a savepoint: the token stays unused and the transaction stays
/// usable (for an audit record). A bad request after this commits the token use alone.
///
/// A re-enrollment token also locks its node `FOR NO KEY UPDATE`, not `FOR SHARE`: the same
/// transaction updates that row next, and two share locks held by two re-enrollments would wait for
/// each other (deadlock). Now the second one waits for the first to finish.
pub async fn update_enrollment_token_used<F>(
    tx: &Tx<'_>,
    token_hash: &str,
    allowed: F,
) -> Result<TokenUse, StoreError>
where
    F: FnOnce(&TokenGrant<'_>) -> bool,
{
    tx.batch_execute(&format!("SAVEPOINT {SAVEPOINT}")).await?;
    let columns = TOKEN_COLUMNS
        .split(", ")
        .map(|c| format!("t.{c}"))
        .collect::<Vec<_>>()
        .join(", ");
    // `FROM app_user u` does not lock the creator: the recheck below does.
    let sql = format!(
        "UPDATE enrollment_token t SET used_at = now() FROM app_user u
         WHERE t.token_hash = $1 AND t.used_at IS NULL AND t.expires_at > now()
           AND u.id = t.created_by AND u.status = 'active'
         RETURNING {columns}"
    );
    let Some(row) = tx.query_opt(sql.as_str(), &[&token_hash]).await? else {
        tx.batch_execute(&format!("RELEASE SAVEPOINT {SAVEPOINT}"))
            .await?;
        return Ok(TokenUse::Refused);
    };
    let token = token_from(&row)?;
    let still_allowed = match read_grant(tx, &token).await? {
        Some(grant) => allowed(&grant),
        None => false,
    };
    if still_allowed {
        tx.batch_execute(&format!("RELEASE SAVEPOINT {SAVEPOINT}"))
            .await?;
        Ok(TokenUse::Used(token))
    } else {
        tx.batch_execute(&format!(
            "ROLLBACK TO SAVEPOINT {SAVEPOINT}; RELEASE SAVEPOINT {SAVEPOINT}"
        ))
        .await?;
        Ok(TokenUse::Refused)
    }
}

/// The recheck reads. `None`: the creator is no longer active, or the organization, workspace or
/// re-enrolled node is gone, archived or in another organization.
async fn read_grant<'a>(
    tx: &Tx<'_>,
    token: &'a EnrollmentTokenRow,
) -> Result<Option<TokenGrant<'a>>, StoreError> {
    let Some(creator) = tx
        .query_opt(
            "SELECT is_installation_admin FROM app_user WHERE id = $1 AND status = 'active' FOR SHARE",
            &[&token.created_by],
        )
        .await?
    else {
        return Ok(None);
    };
    let is_installation_admin: bool = creator.try_get(0)?;
    let scope_live = tx
        .query_opt(
            "SELECT 1 FROM organization o
             WHERE o.id = $1 AND o.archived_at IS NULL
               AND ($2::uuid IS NULL OR EXISTS
                    (SELECT 1 FROM workspace w
                      WHERE w.id = $2 AND w.organization_id = o.id AND w.archived_at IS NULL))",
            &[&token.organization_id, &token.workspace_id],
        )
        .await?
        .is_some();
    if !scope_live {
        return Ok(None);
    }
    let (mut org_role, mut workspace_role) = (None, None);
    let rows = tx
        .query(
            "SELECT m.workspace_id, m.role FROM membership m
             WHERE m.user_id = $1 AND m.organization_id = $2 AND m.project_id IS NULL
               AND (m.workspace_id IS NULL OR m.workspace_id = $3)
             FOR SHARE OF m",
            &[
                &token.created_by,
                &token.organization_id,
                &token.workspace_id,
            ],
        )
        .await?;
    for r in &rows {
        let workspace: Option<Uuid> = r.try_get(0)?;
        let role: String = r.try_get(1)?;
        let role: MemberRole = role
            .parse()
            .map_err(|_| StoreError::Other("unknown member role".into()))?;
        if workspace.is_none() {
            org_role = Some(role);
        } else {
            workspace_role = Some(role);
        }
    }
    let reenroll_node = match token.reenroll_node_id {
        None => None,
        Some(id) => {
            let Some(node) = tx
                .query_opt(
                    "SELECT kind, owner_user_id FROM execution_node
                     WHERE id = $1 AND organization_id = $2 FOR NO KEY UPDATE",
                    &[&id, &token.organization_id],
                )
                .await?
            else {
                return Ok(None);
            };
            let kind: String = node.try_get(0)?;
            let kind: NodeKind = kind
                .parse()
                .map_err(|_| StoreError::Other("unknown node kind".into()))?;
            // Only a personal node has an owner; a stray `owner_user_id` of a shared node is not one.
            let owner_user_id: Option<Uuid> = node.try_get(1)?;
            Some(ReenrollNode {
                kind,
                owner_user_id: owner_user_id.filter(|_| kind == NodeKind::Personal),
            })
        }
    };
    Ok(Some(TokenGrant {
        token,
        is_installation_admin,
        org_role,
        workspace_role,
        reenroll_node,
    }))
}

/// Records which node the token made, after `insert_node` or `update_node_reenrolled`.
pub async fn update_enrollment_token_node(
    tx: &Tx<'_>,
    token_id: Uuid,
    node_id: Uuid,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE enrollment_token SET used_by_node_id = $2 WHERE id = $1 AND used_at IS NOT NULL",
        &[&token_id, &node_id],
    )
    .await?;
    Ok(())
}

// ---- enroll ----

pub struct NewNode<'a> {
    /// Made by the caller: it is in the SAN of the certificate that is signed first.
    pub id: Uuid,
    pub organization_id: Uuid,
    pub workspace_id: Option<Uuid>,
    pub name: &'a str,
    pub kind: NodeKind,
    /// Required for a personal node.
    pub owner_user_id: Option<Uuid>,
    /// 32 lower-case hex characters.
    pub cert_serial: &'a str,
    pub cert_expires_at: OffsetDateTime,
    pub pubkey_sha256: &'a str,
    pub daemon_version: &'a str,
    pub os: &'a str,
    pub arch: &'a str,
}

/// A new node: `online` when personal, `pending` when shared (ADR-0017 point 5); `enrolled_at` is
/// `now()`.
pub async fn insert_node(tx: &Tx<'_>, new: &NewNode<'_>) -> Result<NodeRow, StoreError> {
    let status = match new.kind {
        NodeKind::Personal => NodeStatus::Online,
        NodeKind::Shared => NodeStatus::Pending,
    };
    let sql = format!(
        "INSERT INTO execution_node (id, organization_id, workspace_id, name, kind, owner_user_id,
                                     status, cert_serial, cert_expires_at, pubkey_sha256,
                                     daemon_version, os, arch, enrolled_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, now())
         RETURNING {NODE_COLUMNS_RETURNED}"
    );
    node_from(
        &tx.query_one(
            sql.as_str(),
            &[
                &new.id,
                &new.organization_id,
                &new.workspace_id,
                &new.name,
                &new.kind.as_str(),
                &new.owner_user_id,
                &status.as_str(),
                &new.cert_serial,
                &new.cert_expires_at,
                &new.pubkey_sha256,
                &new.daemon_version,
                &new.os,
                &new.arch,
            ],
        )
        .await?,
    )
}

/// Re-enroll: new serial, no previous serial, new key hash, `enrolled_at = now()`, activation
/// cleared, and so is the acceptance of a rootful runtime (a new identity must be accepted again,
/// 08 section 6.4); `pending` for a shared node, `online` for a personal one, and never out of
/// `disabled`. `None`: no such node.
pub async fn update_node_reenrolled(
    tx: &Tx<'_>,
    node_id: Uuid,
    cert_serial: &str,
    cert_expires_at: OffsetDateTime,
    pubkey_sha256: &str,
) -> Result<Option<NodeRow>, StoreError> {
    let sql = format!(
        "UPDATE execution_node SET cert_serial = $2, prev_cert_serial = NULL, cert_first_used_at = NULL,
           cert_expires_at = $3, pubkey_sha256 = $4, enrolled_at = now(), activated_at = NULL,
           activated_by = NULL, rootful_accepted_at = NULL, rootful_accepted_by = NULL,
           status = CASE WHEN status = 'disabled' THEN 'disabled'
                         WHEN kind = 'shared' THEN 'pending' ELSE 'online' END
         WHERE id = $1 RETURNING {NODE_COLUMNS_RETURNED}"
    );
    tx.query_opt(
        sql.as_str(),
        &[&node_id, &cert_serial, &cert_expires_at, &pubkey_sha256],
    )
    .await?
    .map(|r| node_from(&r))
    .transpose()
}

// ---- rootful acceptance (WB-012 3.4) ----

/// What the acceptance of a rootful runtime asks of the stored row, decided without a database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RootfulStep {
    /// `accepted = true` and the node does not report `isolation/container` with `rootless = false`.
    NoCapability,
    /// The row already says what was asked: nothing is written.
    Unchanged,
    Write,
}

/// `held`: the node is accepted now. `rootful`: the node reports `rootless = false`. Revoking is
/// always allowed, also when the capability is gone; accepting needs it, also on a repeat.
fn rootful_step(asked: bool, held: bool, rootful: bool) -> RootfulStep {
    if asked && !rootful {
        RootfulStep::NoCapability
    } else if asked == held {
        RootfulStep::Unchanged
    } else {
        RootfulStep::Write
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootfulOutcome {
    /// Stored. The caller writes the audit record.
    Changed(Box<NodeRow>),
    /// The row already said that: no write, no record.
    Unchanged,
    /// Accept without the capability: 409.
    NoCapability,
}

/// Sets (`accepted`) or clears the acceptance of the rootful runtime of a node, for `actor`. In the
/// transaction that holds the lock of the node row (`lock_node`), so that the capability and the
/// flag read here are the ones that the write goes with: the only writer of the capabilities
/// (`update_node_capabilities`, called by `apply` for a `Hello` and for a report) runs in a
/// transaction whose first statement locks the same row (`get_node_accept(.., true)`). The
/// capability is the stored one, never the request.
pub async fn update_node_rootful_accepted(
    tx: &Tx<'_>,
    node_id: Uuid,
    actor: Uuid,
    accepted: bool,
) -> Result<RootfulOutcome, StoreError> {
    let Some(row) = tx
        .query_opt(
            "SELECT n.rootful_accepted_at IS NOT NULL,
                    EXISTS (SELECT 1 FROM node_capability c
                             WHERE c.node_id = n.id AND c.key = 'isolation/container'
                               AND c.value -> 'rootless' = 'false'::jsonb)
               FROM execution_node n WHERE n.id = $1",
            &[&node_id],
        )
        .await?
    else {
        return Ok(RootfulOutcome::NoCapability);
    };
    match rootful_step(accepted, row.try_get(0)?, row.try_get(1)?) {
        RootfulStep::NoCapability => return Ok(RootfulOutcome::NoCapability),
        RootfulStep::Unchanged => return Ok(RootfulOutcome::Unchanged),
        RootfulStep::Write => {}
    }
    let sql = format!(
        "UPDATE execution_node
            SET rootful_accepted_at = CASE WHEN $2 THEN now() END,
                rootful_accepted_by = CASE WHEN $2 THEN $3::uuid END
          WHERE id = $1 RETURNING {NODE_COLUMNS_RETURNED}"
    );
    let row = tx
        .query_one(sql.as_str(), &[&node_id, &accepted, &actor])
        .await?;
    Ok(RootfulOutcome::Changed(Box::new(node_from(&row)?)))
}

// ---- sessions (WB-008 2.10, part B) ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcceptVerdict {
    Accepted,
    Disabled,
    Expired,
    /// The previous serial, after the current one was first used (C-01 treats it as reuse).
    SupersededAfterUse,
    OtherSerial,
    /// Answered as `OtherSerial`.
    UnknownNode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeAccept {
    /// Of the node row; `None` for an unknown node.
    pub organization_id: Option<Uuid>,
    pub verdict: AcceptVerdict,
    /// The end of the current certificate, also when the calling one is the previous one.
    pub cert_expires_at: Option<OffsetDateTime>,
    pub last_boot_id: Option<Uuid>,
    /// The calling serial is `prev_cert_serial`.
    pub previous: bool,
    /// Nobody has used the current certificate yet.
    pub current_unused: bool,
}

/// The decision on one node row. A `None` (a NULL column) never accepts. `live` is `None` without
/// a stored expiry, else whether that date and the one of the certificate are both in the future.
fn accept(
    disabled: bool,
    cert_serial: Option<&str>,
    prev_cert_serial: Option<&str>,
    current_first_used: bool,
    live: Option<bool>,
    serial: &str,
) -> AcceptVerdict {
    if disabled {
        return AcceptVerdict::Disabled;
    }
    let (Some(current), Some(live)) = (cert_serial, live) else {
        return AcceptVerdict::OtherSerial;
    };
    if !live {
        AcceptVerdict::Expired
    } else if current == serial {
        AcceptVerdict::Accepted
    } else if prev_cert_serial != Some(serial) {
        AcceptVerdict::OtherSerial
    } else if current_first_used {
        AcceptVerdict::SupersededAfterUse
    } else {
        AcceptVerdict::Accepted
    }
}

/// May the certificate (`serial`, `not_after`) of this node be used for this call or message?
/// `lock` in a transaction that stores something: then it is the first statement and holds the row
/// against a concurrent disable until the commit.
pub async fn get_node_accept(
    c: &impl GenericClient,
    node_id: Uuid,
    serial: &str,
    not_after: OffsetDateTime,
    lock: bool,
) -> Result<NodeAccept, StoreError> {
    let lock = if lock { " FOR NO KEY UPDATE" } else { "" };
    let sql = format!(
        "SELECT organization_id, status, cert_serial, prev_cert_serial, cert_first_used_at IS NOT NULL,
                CASE WHEN cert_expires_at IS NOT NULL
                     THEN cert_expires_at > now() AND $2 > now() END,
                cert_expires_at, last_boot_id
           FROM execution_node WHERE id = $1{lock}"
    );
    let Some(row) = c.query_opt(sql.as_str(), &[&node_id, &not_after]).await? else {
        return Ok(NodeAccept {
            organization_id: None,
            verdict: AcceptVerdict::UnknownNode,
            cert_expires_at: None,
            last_boot_id: None,
            previous: false,
            current_unused: false,
        });
    };
    let status: String = row.try_get(1)?;
    let current: Option<&str> = row.try_get(2)?;
    let previous: Option<&str> = row.try_get(3)?;
    Ok(NodeAccept {
        organization_id: Some(row.try_get(0)?),
        verdict: accept(
            status == NodeStatus::Disabled.as_str(),
            current,
            previous,
            row.try_get(4)?,
            row.try_get(5)?,
            serial,
        ),
        cert_expires_at: row.try_get(6)?,
        last_boot_id: row.try_get(7)?,
        previous: previous == Some(serial),
        current_unused: !row.try_get::<_, bool>(4)?,
    })
}

/// `now()` of the database, the clock of the node channel.
pub async fn get_database_time(c: &impl GenericClient) -> Result<OffsetDateTime, StoreError> {
    Ok(c.query_one("SELECT now()", &[]).await?.try_get(0)?)
}

pub struct NodeHello<'a> {
    pub boot_id: Uuid,
    pub daemon_version: &'a str,
    pub protocol_version: &'a str,
    pub capacity_total: i32,
    pub capacity_used: i32,
}

/// The `Hello` of an accepted node; also its first heartbeat. Returns database time.
pub async fn update_node_hello(
    tx: &Tx<'_>,
    node_id: Uuid,
    hello: &NodeHello<'_>,
) -> Result<OffsetDateTime, StoreError> {
    let row = tx
        .query_one(
            "UPDATE execution_node SET last_boot_id = $2, daemon_version = $3, protocol_version = $4,
               capacity_total = $5, capacity_used = $6, last_heartbeat_at = now()
             WHERE id = $1 RETURNING now()",
            &[
                &node_id,
                &hello.boot_id,
                &hello.daemon_version,
                &hello.protocol_version,
                &hello.capacity_total,
                &hello.capacity_used,
            ],
        )
        .await?;
    Ok(row.try_get(0)?)
}

/// `capacity` is (total, used); `None` keeps both and only moves the time.
pub async fn update_node_heartbeat(
    tx: &Tx<'_>,
    node_id: Uuid,
    capacity: Option<(i32, i32)>,
) -> Result<(), StoreError> {
    let (total, used) = capacity.unzip();
    tx.execute(
        "UPDATE execution_node SET capacity_total = coalesce($2, capacity_total),
           capacity_used = coalesce($3, capacity_used), last_heartbeat_at = now()
         WHERE id = $1",
        &[&node_id, &total, &used],
    )
    .await?;
    Ok(())
}

/// The first accepted `Hello` of the current certificate ends the grace of the previous one.
/// `true`: this was that first use.
pub async fn update_node_first_use(
    tx: &Tx<'_>,
    node_id: Uuid,
    serial: &str,
) -> Result<bool, StoreError> {
    let rows = tx
        .execute(
            "UPDATE execution_node SET cert_first_used_at = now()
         WHERE id = $1 AND cert_serial = $2 AND cert_first_used_at IS NULL",
            &[&node_id, &serial],
        )
        .await?;
    Ok(rows == 1)
}

/// A status change: the organization of the node and database time, for the event.
type Changed = Option<(Uuid, OffsetDateTime)>;

fn changed_from(row: Option<tokio_postgres::Row>) -> Result<Changed, StoreError> {
    row.map(|r| Ok((r.try_get(0)?, r.try_get(1)?))).transpose()
}

/// `unreachable` to `online`. `Some`: this call made the change and writes `NODE_AVAILABLE`.
pub async fn update_node_online(tx: &Tx<'_>, node_id: Uuid) -> Result<Changed, StoreError> {
    changed_from(
        tx.query_opt(
            "UPDATE execution_node SET status = 'online'
             WHERE id = $1 AND status = 'unreachable' RETURNING organization_id, now()",
            &[&node_id],
        )
        .await?,
    )
}

/// `online` to `unreachable` when the node has been silent for a lease. Until `grace_until`, a node
/// without a heartbeat since `grace_from` is skipped (ADR-0018 point 2). The whole condition is in
/// the statement, so a heartbeat that commits first wins. `Some`: write `NODE_UNAVAILABLE`.
pub async fn update_node_unreachable(
    tx: &Tx<'_>,
    node_id: Uuid,
    lease_ms: i64,
    grace_until: OffsetDateTime,
    grace_from: OffsetDateTime,
) -> Result<Changed, StoreError> {
    changed_from(
        tx.query_opt(
            "UPDATE execution_node SET status = 'unreachable'
             WHERE id = $1 AND status = 'online'
               AND greatest(last_heartbeat_at, enrolled_at) < now() - $2::bigint * interval '1 millisecond'
               AND (now() >= $3 OR last_heartbeat_at >= $4)
             RETURNING organization_id, now()",
            &[&node_id, &lease_ms, &grace_until, &grace_from],
        )
        .await?,
    )
}

/// The candidates of one sweep, without a lock: `update_node_unreachable` decides.
pub async fn list_nodes_silent(
    c: &impl GenericClient,
    lease_ms: i64,
) -> Result<Vec<Uuid>, StoreError> {
    c.query(
        "SELECT id FROM execution_node WHERE status = 'online'
           AND greatest(last_heartbeat_at, enrolled_at) < now() - $1::bigint * interval '1 millisecond'",
        &[&lease_ms],
    )
    .await?
    .iter()
    .map(|r| Ok(r.try_get(0)?))
    .collect()
}

/// One row per status that has nodes.
pub async fn count_nodes_by_status(
    c: &impl GenericClient,
) -> Result<Vec<(NodeStatus, i64)>, StoreError> {
    c.query(
        "SELECT status, count(*) FROM execution_node GROUP BY status",
        &[],
    )
    .await?
    .iter()
    .map(|r| {
        let status: String = r.try_get(0)?;
        let status = status
            .parse()
            .map_err(|_| StoreError::Other("unknown node status".into()))?;
        Ok((status, r.try_get(1)?))
    })
    .collect()
}

pub async fn get_node_status(
    c: &impl GenericClient,
    node_id: Uuid,
) -> Result<Option<NodeStatus>, StoreError> {
    c.query_opt(
        "SELECT status FROM execution_node WHERE id = $1",
        &[&node_id],
    )
    .await?
    .map(|r| {
        r.try_get::<_, String>(0)?
            .parse()
            .map_err(|_| StoreError::Other("unknown node status".into()))
    })
    .transpose()
}

/// Replaces the whole capability set (two statements, one insert for all rows). The keys are
/// distinct: the caller checked them.
pub async fn update_node_capabilities(
    tx: &Tx<'_>,
    node_id: Uuid,
    capabilities: &[(String, serde_json::Value)],
) -> Result<(), StoreError> {
    tx.execute(
        "DELETE FROM node_capability WHERE node_id = $1",
        &[&node_id],
    )
    .await?;
    let keys: Vec<&str> = capabilities.iter().map(|(k, _)| k.as_str()).collect();
    let values: Vec<&serde_json::Value> = capabilities.iter().map(|(_, v)| v).collect();
    tx.execute(
        "INSERT INTO node_capability (node_id, key, value, reported_at)
         SELECT $1, t.key, t.value, now() FROM unnest($2::text[], $3::jsonb[]) AS t(key, value)",
        &[&node_id, &keys, &values],
    )
    .await?;
    Ok(())
}

// ---- activate, disable and renewal (WB-008 2.10, part C) ----

/// "Activate": a shared node that is `pending`, enrolled, not activated, and still has the key the
/// administrator compared. `None`: 409.
pub async fn update_node_activated(
    tx: &Tx<'_>,
    node_id: Uuid,
    actor: Uuid,
    pubkey_sha256: &str,
) -> Result<Option<NodeRow>, StoreError> {
    let sql = format!(
        "UPDATE execution_node SET status = 'online', activated_at = now(), activated_by = $2
         WHERE id = $1 AND kind = 'shared' AND status = 'pending' AND enrolled_at IS NOT NULL
           AND activated_at IS NULL AND pubkey_sha256 = $3
         RETURNING {NODE_COLUMNS_RETURNED}"
    );
    tx.query_opt(sql.as_str(), &[&node_id, &actor, &pubkey_sha256])
        .await?
        .map(|r| node_from(&r))
        .transpose()
}

pub struct RenewedCert<'a> {
    pub serial: &'a str,
    pub expires_at: OffsetDateTime,
    pub pubkey_sha256: &'a str,
}

/// Stores a renewed certificate. `used`, the serial of the calling one, becomes the previous one:
/// it stays usable until the new one is first used. Only after `get_node_accept(.., true)` said
/// `Accepted` in this transaction.
pub async fn update_node_renewed(
    tx: &Tx<'_>,
    node_id: Uuid,
    used: &str,
    new: &RenewedCert<'_>,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE execution_node SET prev_cert_serial = $2, cert_serial = $3, cert_expires_at = $4,
           pubkey_sha256 = $5, cert_first_used_at = NULL WHERE id = $1",
        &[
            &node_id,
            &used,
            &new.serial,
            &new.expires_at,
            &new.pubkey_sha256,
        ],
    )
    .await?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisableOutcome {
    /// The node is `disabled` now, since `at` (database time). The caller writes the event and the
    /// audit record.
    Disabled {
        node: Box<NodeRow>,
        at: OffsetDateTime,
    },
    /// T-15: the disable of the owner is now one of a holder of `node.revoke`. Audit record, no
    /// event.
    TakenOver(Box<NodeRow>),
    /// Already disabled (or no such node, or the actor may not): 409.
    NotChanged,
}

/// `FOR NO KEY UPDATE` on the node row, first in a transaction whose later statements must see one
/// committed state of it: a conditional UPDATE alone does not wait for a row that does not match in
/// its snapshot. Returns its organization and workspace; `None`: no such node.
pub async fn lock_node(
    tx: &Tx<'_>,
    node_id: Uuid,
) -> Result<Option<(Uuid, Option<Uuid>)>, StoreError> {
    tx.query_opt(
        "SELECT organization_id, workspace_id FROM execution_node
         WHERE id = $1 FOR NO KEY UPDATE",
        &[&node_id],
    )
    .await?
    .map(|r| Ok((r.try_get(0)?, r.try_get(1)?)))
    .transpose()
}

/// "Disable". `actor` `None` is the system: `disabled_by` stays NULL, which no person can lift or
/// take over; `can_revoke` is then false. A person needs `can_revoke` or to own the personal node,
/// checked on the locked row.
pub async fn update_node_disabled(
    tx: &Tx<'_>,
    node_id: Uuid,
    actor: Option<Uuid>,
    can_revoke: bool,
) -> Result<DisableOutcome, StoreError> {
    // Else an "Enable" that commits between the two statements answers 409 and the node stays on.
    lock_node(tx, node_id).await?;
    let sql = format!(
        "UPDATE execution_node SET status = 'disabled', disabled_by = $2, disabled_at = now()
         WHERE id = $1 AND status <> 'disabled'
           AND ($2::uuid IS NULL OR $3 OR (kind = 'personal' AND owner_user_id = $2))
         RETURNING {NODE_COLUMNS_RETURNED}, disabled_at"
    );
    if let Some(row) = tx
        .query_opt(sql.as_str(), &[&node_id, &actor, &can_revoke])
        .await?
    {
        return Ok(DisableOutcome::Disabled {
            node: Box::new(node_from(&row)?),
            at: row.try_get("disabled_at")?,
        });
    }
    let Some(actor) = actor.filter(|_| can_revoke) else {
        return Ok(DisableOutcome::NotChanged);
    };
    let sql = format!(
        "UPDATE execution_node SET disabled_by = $2
         WHERE id = $1 AND status = 'disabled' AND disabled_by = owner_user_id
           AND owner_user_id <> $2
         RETURNING {NODE_COLUMNS_RETURNED}"
    );
    Ok(
        match tx.query_opt(sql.as_str(), &[&node_id, &actor]).await? {
            Some(row) => DisableOutcome::TakenOver(Box::new(node_from(&row)?)),
            None => DisableOutcome::NotChanged,
        },
    )
}

// ---- enable ----

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnableOutcome {
    Enabled(Box<NodeRow>),
    /// The node is not `disabled` (or does not exist): 409 `conflict.concurrent_change`.
    NotDisabled,
    /// The system disabled the node and it has not been enrolled again since: 409
    /// `conflict.reenroll_required`.
    ReenrollRequired,
    /// The node is `disabled` and the permission condition does not hold any more (for example an
    /// administrator replaced `disabled_by` after the caller read it): 403.
    NotPermitted,
}

/// "Enable": back to `pending` (shared) or `online` (personal), activation and disable fields
/// cleared (T-23). One conditional UPDATE; 0 rows is read again to choose the answer.
///
/// - Permission, rechecked on the stored row: `can_revoke` (the caller holds `node.revoke`), or the
///   caller owns the node and `disabled_by` is the owner. The owner cannot undo an administrator's
///   disable, nor an automatic one (`disabled_by` empty).
/// - Condition: a manual disable can always be lifted; an automatic one (`disabled_by` empty) only
///   once the node was enrolled again (`enrolled_at > disabled_at`), because its key may have been
///   copied (08 section 10).
pub async fn update_node_enabled(
    tx: &Tx<'_>,
    node_id: Uuid,
    actor: Uuid,
    can_revoke: bool,
) -> Result<EnableOutcome, StoreError> {
    let sql = format!(
        "UPDATE execution_node SET
           status = CASE kind WHEN 'shared' THEN 'pending' ELSE 'online' END,
           activated_at = NULL, activated_by = NULL, disabled_by = NULL, disabled_at = NULL
         WHERE id = $1 AND status = 'disabled'
           AND ($3 OR (kind = 'personal' AND owner_user_id = $2 AND disabled_by = $2))
           AND (disabled_by IS NOT NULL OR enrolled_at > disabled_at)
         RETURNING {NODE_COLUMNS_RETURNED}"
    );
    if let Some(row) = tx
        .query_opt(sql.as_str(), &[&node_id, &actor, &can_revoke])
        .await?
    {
        return Ok(EnableOutcome::Enabled(Box::new(node_from(&row)?)));
    }
    let Some(row) = tx
        .query_opt(
            "SELECT status, disabled_by, owner_user_id, enrolled_at > disabled_at, kind
             FROM execution_node WHERE id = $1",
            &[&node_id],
        )
        .await?
    else {
        return Ok(EnableOutcome::NotDisabled);
    };
    let status: String = row.try_get(0)?;
    let disabled_by: Option<Uuid> = row.try_get(1)?;
    let owner: Option<Uuid> = row.try_get(2)?;
    let enrolled_after: Option<bool> = row.try_get(3)?;
    let personal = row.try_get::<_, String>(4)? == "personal";
    if status != "disabled" {
        return Ok(EnableOutcome::NotDisabled);
    }
    let permitted = can_revoke || (personal && owner == Some(actor) && disabled_by == Some(actor));
    Ok(if !permitted {
        EnableOutcome::NotPermitted
    } else if disabled_by.is_none() && enrolled_after != Some(true) {
        EnableOutcome::ReenrollRequired
    } else {
        // The row changed between the two statements: the caller reads it again.
        EnableOutcome::NotDisabled
    })
}

// ---- CA ----

/// The CA row. The sealed key and the sealed data key are never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct PkiCaRow {
    pub id: Uuid,
    pub cert_pem: String,
    pub fingerprint_sha256: String,
    pub key_ciphertext: Vec<u8>,
    pub wrapped_dek: Vec<u8>,
    pub key_id: String,
    pub not_after: OffsetDateTime,
}

impl std::fmt::Debug for PkiCaRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PkiCaRow")
            .field("id", &self.id)
            .field("fingerprint_sha256", &self.fingerprint_sha256)
            .field("key_ciphertext", &"<sealed>")
            .field("wrapped_dek", &"<sealed>")
            .field("key_id", &self.key_id)
            .field("not_after", &self.not_after)
            .finish()
    }
}

pub struct NewPkiCa<'a> {
    pub id: Uuid,
    pub cert_pem: &'a str,
    pub fingerprint_sha256: &'a str,
    pub key_ciphertext: &'a [u8],
    pub wrapped_dek: &'a [u8],
    pub key_id: &'a str,
    pub not_after: OffsetDateTime,
}

const CA_COLUMNS: &str =
    "id, cert_pem, fingerprint_sha256, key_ciphertext, wrapped_dek, key_id, not_after";

fn ca_from(row: &tokio_postgres::Row) -> Result<PkiCaRow, StoreError> {
    Ok(PkiCaRow {
        id: row.try_get(0)?,
        cert_pem: row.try_get(1)?,
        fingerprint_sha256: row.try_get(2)?,
        key_ciphertext: row.try_get(3)?,
        wrapped_dek: row.try_get(4)?,
        key_id: row.try_get(5)?,
        not_after: row.try_get(6)?,
    })
}

pub async fn get_active_ca(c: &impl GenericClient) -> Result<Option<PkiCaRow>, StoreError> {
    let sql = format!("SELECT {CA_COLUMNS} FROM pki_ca WHERE retired_at IS NULL");
    c.query_opt(sql.as_str(), &[])
        .await?
        .map(|r| ca_from(&r))
        .transpose()
}

/// Load or create, in the caller's transaction (ADR-0026 point 1): read the active CA; if there is
/// none, `INSERT ... ON CONFLICT DO NOTHING` (the unique index `pki_ca_one_active_key` settles a
/// race: the loser's insert waits for the winner and does nothing); then read again, in a new
/// statement, so the loser sees the winner's row. Returns the active row and whether this call made
/// it. It never makes a second CA and never replaces one.
pub async fn insert_ca_if_absent(
    tx: &Tx<'_>,
    new: &NewPkiCa<'_>,
) -> Result<(PkiCaRow, bool), StoreError> {
    if let Some(row) = get_active_ca(tx).await? {
        return Ok((row, false));
    }
    let inserted = tx
        .execute(
            "INSERT INTO pki_ca (id, cert_pem, fingerprint_sha256, key_ciphertext, wrapped_dek, key_id, not_after)
             VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING",
            &[
                &new.id,
                &new.cert_pem,
                &new.fingerprint_sha256,
                &new.key_ciphertext,
                &new.wrapped_dek,
                &new.key_id,
                &new.not_after,
            ],
        )
        .await?;
    // A new statement: under READ COMMITTED it sees the row that a concurrent winner committed.
    match get_active_ca(tx).await? {
        Some(row) => Ok((row, inserted == 1)),
        None => Err(StoreError::Other("no active CA after insert".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WB-012 3.4: every case of (asked, held, capability), no database.
    #[test]
    fn the_rootful_step_follows_the_capability_for_accepting_and_never_for_revoking() {
        use RootfulStep::{NoCapability, Unchanged, Write};
        // (asked, held, rootful) -> step
        let table = [
            // Accept: the capability decides first, also on a repeat.
            ((true, false, false), NoCapability),
            ((true, true, false), NoCapability),
            ((true, false, true), Write),
            ((true, true, true), Unchanged),
            // Revoke: always allowed; a repeat writes nothing.
            ((false, true, false), Write),
            ((false, true, true), Write),
            ((false, false, false), Unchanged),
            ((false, false, true), Unchanged),
        ];
        for ((asked, held, rootful), want) in table {
            assert_eq!(
                rootful_step(asked, held, rootful),
                want,
                "asked {asked}, held {held}, rootful {rootful}"
            );
        }
    }
}
