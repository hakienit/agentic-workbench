//! User and session reads and writes (docs/specs/WB-003-tasks.md 2.5). Writers are called only
//! from `wb-server` `api::auth::*`. The clock is Postgres' `now()`, never the application's.

use time::OffsetDateTime;
use uuid::Uuid;
use wb_domain::entity::UserStatus;

use crate::db::{GenericClient, StoreError, Tx};

const USER_COLUMNS: &str = "id, email::text, display_name, password_hash, status, is_installation_admin, created_at, last_login_at";

#[derive(Clone)]
pub struct UserRow {
    pub id: Uuid,
    pub email: String,
    pub display_name: String,
    pub password_hash: String,
    pub status: UserStatus,
    pub is_installation_admin: bool,
    pub created_at: OffsetDateTime,
    pub last_login_at: Option<OffsetDateTime>,
}

// The password hash never reaches a log.
impl std::fmt::Debug for UserRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserRow")
            .field("id", &self.id)
            .field("email", &self.email)
            .field("display_name", &self.display_name)
            .field("password_hash", &"<redacted>")
            .field("status", &self.status)
            .field("is_installation_admin", &self.is_installation_admin)
            .field("created_at", &self.created_at)
            .field("last_login_at", &self.last_login_at)
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct SessionUser {
    pub session_id: String,
    pub user: UserRow,
    pub last_seen_at: OffsetDateTime,
}

/// Columns in the order of `USER_COLUMNS`, starting at `at`.
fn user_from(row: &tokio_postgres::Row, at: usize) -> Result<UserRow, StoreError> {
    let status: String = row.try_get(at + 4)?;
    Ok(UserRow {
        id: row.try_get(at)?,
        email: row.try_get(at + 1)?,
        display_name: row.try_get(at + 2)?,
        password_hash: row.try_get(at + 3)?,
        status: status
            .parse()
            .map_err(|_| StoreError::Other("unknown user status".into()))?,
        is_installation_admin: row.try_get(at + 5)?,
        created_at: row.try_get(at + 6)?,
        last_login_at: row.try_get(at + 7)?,
    })
}

pub async fn count_users(c: &impl GenericClient) -> Result<i64, StoreError> {
    Ok(c.query_one("SELECT count(*) FROM app_user", &[])
        .await?
        .get(0))
}

pub async fn get_user(c: &impl GenericClient, id: Uuid) -> Result<Option<UserRow>, StoreError> {
    let sql = format!("SELECT {USER_COLUMNS} FROM app_user WHERE id = $1");
    c.query_opt(sql.as_str(), &[&id])
        .await?
        .map(|r| user_from(&r, 0))
        .transpose()
}

/// `email` is `citext`: the compare ignores case.
pub async fn get_user_by_email(
    c: &impl GenericClient,
    email: &str,
) -> Result<Option<UserRow>, StoreError> {
    let sql = format!("SELECT {USER_COLUMNS} FROM app_user WHERE email = $1");
    c.query_opt(sql.as_str(), &[&email])
        .await?
        .map(|r| user_from(&r, 0))
        .transpose()
}

/// Id ascending, keyset pagination: `after` is the last id of the previous page.
pub async fn list_users(
    c: &impl GenericClient,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<UserRow>, StoreError> {
    let sql = format!("SELECT {USER_COLUMNS} FROM app_user WHERE id > $1 ORDER BY id LIMIT $2");
    // The nil UUID sorts before every UUIDv7, and the primary key serves the range scan.
    let after = after.unwrap_or(Uuid::nil());
    c.query(sql.as_str(), &[&after, &limit])
        .await?
        .iter()
        .map(|r| user_from(r, 0))
        .collect()
}

pub async fn insert_user(
    tx: &Tx<'_>,
    email: &str,
    display_name: &str,
    password_hash: &str,
    is_installation_admin: bool,
) -> Result<UserRow, StoreError> {
    let sql = format!(
        "INSERT INTO app_user (id, email, display_name, password_hash, is_installation_admin)
         VALUES ($1, $2, $3, $4, $5) RETURNING {USER_COLUMNS}"
    );
    let id = Uuid::now_v7();
    let row = tx
        .query_one(
            sql.as_str(),
            &[
                &id,
                &email,
                &display_name,
                &password_hash,
                &is_installation_admin,
            ],
        )
        .await?;
    user_from(&row, 0)
}

pub async fn set_user_status(
    tx: &Tx<'_>,
    id: Uuid,
    status: UserStatus,
) -> Result<Option<UserRow>, StoreError> {
    let sql = format!("UPDATE app_user SET status = $2 WHERE id = $1 RETURNING {USER_COLUMNS}");
    tx.query_opt(sql.as_str(), &[&id, &status.as_str()])
        .await?
        .map(|r| user_from(&r, 0))
        .transpose()
}

pub async fn set_password_hash(
    tx: &Tx<'_>,
    id: Uuid,
    password_hash: &str,
) -> Result<Option<UserRow>, StoreError> {
    let sql =
        format!("UPDATE app_user SET password_hash = $2 WHERE id = $1 RETURNING {USER_COLUMNS}");
    tx.query_opt(sql.as_str(), &[&id, &password_hash])
        .await?
        .map(|r| user_from(&r, 0))
        .transpose()
}

/// Compare-and-set for a login: stamps `last_login_at` only if the user is still active and its
/// stored hash is still `password_hash`, the hash the caller verified. `false` means the account
/// changed after the check (password reset or change, disabled): the caller treats the login as
/// failed. It must be the first statement of the login transaction: the row lock it takes on
/// `app_user` is held to commit, so a reset that commits after it also revokes the new session,
/// and every writer takes `app_user` before `user_session` (one lock order, no deadlock).
pub async fn update_last_login_if_password(
    tx: &Tx<'_>,
    id: Uuid,
    password_hash: &str,
) -> Result<bool, StoreError> {
    Ok(tx
        .query_opt(
            "UPDATE app_user SET last_login_at = now()
             WHERE id = $1 AND status = 'active' AND password_hash = $2 RETURNING id",
            &[&id, &password_hash],
        )
        .await?
        .is_some())
}

/// Compare-and-set for a password change: replaces the hash only if it is still `current_hash`, the
/// hash the caller verified. `None` means it changed after the check.
pub async fn update_password_hash_if_current(
    tx: &Tx<'_>,
    id: Uuid,
    current_hash: &str,
    new_hash: &str,
) -> Result<Option<UserRow>, StoreError> {
    let sql = format!(
        "UPDATE app_user SET password_hash = $3 WHERE id = $1 AND password_hash = $2
         RETURNING {USER_COLUMNS}"
    );
    tx.query_opt(sql.as_str(), &[&id, &current_hash, &new_hash])
        .await?
        .map(|r| user_from(&r, 0))
        .transpose()
}

/// `expires_at` = Postgres `now()` plus the TTL.
pub async fn insert_session(
    tx: &Tx<'_>,
    session_id: &str,
    user_id: Uuid,
    absolute_ttl_seconds: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO user_session (id, user_id, expires_at)
         VALUES ($1, $2, now() + $3::bigint * interval '1 second')",
        &[&session_id, &user_id, &absolute_ttl_seconds],
    )
    .await?;
    Ok(())
}

/// A session is valid when it is not revoked, not past `expires_at`, seen within the idle TTL,
/// and its user is active. All time compares use the Postgres clock.
pub async fn get_session_user(
    c: &impl GenericClient,
    session_id: &str,
    idle_ttl_seconds: i64,
) -> Result<Option<SessionUser>, StoreError> {
    let cols = USER_COLUMNS
        .split(", ")
        .map(|c| format!("u.{c}"))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT s.id, s.last_seen_at, {cols}
         FROM user_session s JOIN app_user u ON u.id = s.user_id
         WHERE s.id = $1 AND s.revoked_at IS NULL AND s.expires_at > now()
           AND s.last_seen_at > now() - $2::bigint * interval '1 second'
           AND u.status = 'active'"
    );
    let Some(row) = c
        .query_opt(sql.as_str(), &[&session_id, &idle_ttl_seconds])
        .await?
    else {
        return Ok(None);
    };
    Ok(Some(SessionUser {
        session_id: row.try_get(0)?,
        last_seen_at: row.try_get(1)?,
        user: user_from(&row, 2)?,
    }))
}

/// Writes at most once per `min_interval_seconds`. Autocommit is allowed for this one write.
pub async fn touch_session(
    c: &impl GenericClient,
    session_id: &str,
    min_interval_seconds: i64,
) -> Result<(), StoreError> {
    c.execute(
        "UPDATE user_session SET last_seen_at = now()
         WHERE id = $1 AND revoked_at IS NULL
           AND last_seen_at < now() - $2::bigint * interval '1 second'",
        &[&session_id, &min_interval_seconds],
    )
    .await?;
    Ok(())
}

/// `true` when a live session was revoked.
pub async fn revoke_session(tx: &Tx<'_>, session_id: &str) -> Result<bool, StoreError> {
    let n = tx
        .execute(
            "UPDATE user_session SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL",
            &[&session_id],
        )
        .await?;
    Ok(n > 0)
}

/// Number of sessions revoked.
pub async fn revoke_user_sessions(tx: &Tx<'_>, user_id: Uuid) -> Result<u64, StoreError> {
    Ok(tx
        .execute(
            "UPDATE user_session SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL",
            &[&user_id],
        )
        .await?)
}
