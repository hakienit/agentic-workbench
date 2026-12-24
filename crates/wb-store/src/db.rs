//! Pool, transaction types and `StoreError` (docs/specs/WB-003-tasks.md 2.5).
//!
//! No `tokio_postgres` or `deadpool_postgres` type is named by a caller of `wb-server`: it uses
//! `Db`, `Conn`, `Tx`, `begin`, `commit` and `StoreError` only.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use deadpool_postgres::{ClientWrapper, Hook, HookError, ManagerConfig, Pool, RecyclingMethod};
use tokio_postgres::config::{Host, SslMode};

pub use deadpool_postgres::GenericClient;

/// A pooled connection. It implements `GenericClient` itself, so a read outside a transaction
/// passes it as `&conn` (`&*conn` does not compile: deadpool-postgres 0.14.2). Inside a
/// transaction a caller passes `&tx`.
pub type Conn = deadpool_postgres::Object;

/// A transaction. Dropped without `commit` it rolls back.
pub type Tx<'a> = deadpool_postgres::Transaction<'a>;

/// Starts a transaction on a pooled connection.
pub async fn begin(conn: &mut Conn) -> Result<Tx<'_>, StoreError> {
    Ok(conn.transaction().await?)
}

/// Commits, so a caller never sees `tokio_postgres::Error`.
pub async fn commit(tx: Tx<'_>) -> Result<(), StoreError> {
    Ok(tx.commit().await?)
}

/// Every text here is built from a SQLSTATE, a constraint name or a fixed string. It never holds
/// the Postgres `DETAIL` or `message` (they carry row values) and never the database URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// Pool or connection failure, SQLSTATE class 08 or 57P.
    Unavailable(String),
    /// SQLSTATE 23505.
    UniqueViolation {
        constraint: String,
    },
    /// SQLSTATE 23503.
    ForeignKey {
        constraint: String,
    },
    /// SQLSTATE 23514 and 23502 (for 23502 the name is the column).
    Check {
        constraint: String,
    },
    Failpoint(&'static str),
    /// The database URL is refused (`Db::connect`); fixed text, never the URL.
    Config(&'static str),
    Other(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(why) => write!(f, "store unavailable: {why}"),
            Self::UniqueViolation { constraint } => {
                write!(
                    f,
                    "unique violation (SQLSTATE 23505), constraint {constraint}"
                )
            }
            Self::ForeignKey { constraint } => {
                write!(
                    f,
                    "foreign key violation (SQLSTATE 23503), constraint {constraint}"
                )
            }
            Self::Check { constraint } => write!(
                f,
                "check or not-null violation (SQLSTATE 23514 or 23502), constraint {constraint}"
            ),
            Self::Failpoint(name) => write!(f, "failpoint {name}"),
            Self::Config(why) => f.write_str(why),
            Self::Other(why) => write!(f, "store error: {why}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<tokio_postgres::Error> for StoreError {
    fn from(e: tokio_postgres::Error) -> Self {
        let Some(db) = e.as_db_error() else {
            // A driver error. A socket error (refused, reset, closed) is a connection failure;
            // the rest is a type or protocol error. No row value is in either text.
            let io = std::error::Error::source(&e).is_some_and(|s| s.is::<std::io::Error>());
            return if e.is_closed() || io {
                Self::Unavailable("connection".into())
            } else {
                Self::Other(e.to_string())
            };
        };
        let code = db.code().code();
        let constraint = || db.constraint().or(db.column()).unwrap_or("").to_string();
        match code {
            "23505" => Self::UniqueViolation {
                constraint: constraint(),
            },
            "23503" => Self::ForeignKey {
                constraint: constraint(),
            },
            "23514" | "23502" => Self::Check {
                constraint: constraint(),
            },
            c if c.starts_with("08") || c.starts_with("57P") => {
                Self::Unavailable(format!("SQLSTATE {c}"))
            }
            c => Self::Other(format!("SQLSTATE {c}")),
        }
    }
}

impl From<deadpool_postgres::PoolError> for StoreError {
    fn from(e: deadpool_postgres::PoolError) -> Self {
        use deadpool_postgres::PoolError as P;
        match e {
            P::Backend(e) => e.into(),
            P::Timeout(_) => Self::Unavailable("pool timeout".into()),
            P::Closed => Self::Unavailable("pool closed".into()),
            P::NoRuntimeSpecified | P::PostCreateHook(_) => Self::Other("pool".into()),
        }
    }
}

/// The time limits that this session has turned off, which only the database URL can do to a
/// connection of `serve` (WB-009 2.4).
pub async fn limits_off(client: &impl GenericClient) -> Result<Vec<&'static str>, StoreError> {
    const NAMES: [&str; 2] = ["statement_timeout", "idle_in_transaction_session_timeout"];
    let row = client
        .query_one(
            "SELECT current_setting($1), current_setting($2)",
            &[&NAMES[0], &NAMES[1]],
        )
        .await?;
    let mut off = Vec::new();
    for (column, name) in NAMES.into_iter().enumerate() {
        if row.try_get::<_, &str>(column)? == "0" {
            off.push(name);
        }
    }
    Ok(off)
}

/// `lock_timeout` for this transaction only, so that a row which another session holds costs a
/// short wait and not `statement_timeout`.
pub async fn limit_lock_wait(tx: &Tx<'_>) -> Result<(), StoreError> {
    Ok(tx.batch_execute("SET LOCAL lock_timeout = '2s'").await?)
}

/// Why `serve` does not take the role of this session (8A-38), or `None`: it, or a role it is a
/// member of (`SET ROLE` reaches that one), could rewrite the audit trail. The first rule that holds
/// is named; a superuser is a member of every role, so it is named first. A failed query, no row or
/// a NULL is an `Err`: refuse.
pub async fn role_refusal(client: &impl GenericClient) -> Result<Option<&'static str>, StoreError> {
    // `public.`: the table of the migrations, whatever the `search_path` of the role says.
    let row = client
        .query_one(
            "SELECT bool_or(r.rolsuper),
                    bool_or(r.rolname IN ('pg_execute_server_program', 'pg_write_server_files')),
                    bool_or(r.rolcreaterole),
                    bool_or(r.oid = d.datdba),
                    bool_or(r.oid = n.nspowner),
                    bool_or(r.oid = c.relowner),
                    bool_or(has_table_privilege(r.oid, c.oid, 'UPDATE, DELETE, TRUNCATE')
                            OR has_any_column_privilege(r.oid, c.oid, 'UPDATE'))
               FROM pg_roles r, pg_database d,
                    pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
              WHERE pg_has_role(session_user, r.oid, 'MEMBER')
                AND d.datname = current_database()
                AND c.oid = 'public.audit_record'::regclass",
            &[],
        )
        .await?;
    // In the order of the columns (WB-008 2.1).
    const RULES: [&str; 7] = [
        "is a superuser",
        "can become a superuser",
        "can create roles",
        "owns the database",
        "owns the schema of audit_record",
        "owns audit_record",
        "can change audit_record",
    ];
    for (column, rule) in RULES.iter().enumerate() {
        match row.try_get::<_, Option<bool>>(column)? {
            Some(false) => {}
            Some(true) => return Ok(Some(rule)),
            None => return Err(StoreError::Other("the role check gave no answer".into())),
        }
    }
    Ok(None)
}

/// Longest wait for a connection: the queue, every check and a new connection together (9B-01).
const CHECKOUT_LIMIT: Duration = Duration::from_secs(10);
/// Longest wait for the check of one idle connection.
const CHECK_LIMIT: Duration = Duration::from_secs(5);
/// Used when the URL sets no `tcp_user_timeout`. It acts on Linux only.
const TCP_USER_TIMEOUT: Duration = Duration::from_secs(15);
/// Put before the options of the URL: Postgres takes the last value of a name, so the URL wins.
const SERVE_LIMITS: &str =
    "-c statement_timeout=15000 -c idle_in_transaction_session_timeout=30000";
/// Put after the options of the URL, so these always hold. The idle limit stays on: a network lost
/// inside a transaction must not keep its locks.
const OWNER_LIMITS: &str = "-c statement_timeout=0 -c idle_in_transaction_session_timeout=30000";

/// T-11: parse the URL and refuse `sslmode=require`. No error text holds the URL.
fn parse_url(url: &str) -> Result<tokio_postgres::Config, StoreError> {
    let mut cfg: tokio_postgres::Config = url.parse().map_err(|_| {
        StoreError::Config(
            "database URL does not parse; sslmode, if set, must be disable or prefer",
        )
    })?;
    match cfg.get_ssl_mode() {
        // No TLS at M1: `prefer` and an absent `sslmode` mean clear text, and no SSLRequest is sent.
        SslMode::Disable | SslMode::Prefer => {
            cfg.ssl_mode(SslMode::Disable);
        }
        _ => {
            return Err(StoreError::Config(
                "sslmode=require is refused: no TLS to Postgres at M1",
            ));
        }
    }
    Ok(cfg)
}

/// The connection settings of `serve` (WB-009 2.4).
fn serve_config(url: &str) -> Result<tokio_postgres::Config, StoreError> {
    let mut cfg = parse_url(url)?;
    let options = format!("{SERVE_LIMITS} {}", cfg.get_options().unwrap_or(""));
    cfg.options(options.trim_end());
    if cfg.get_tcp_user_timeout().is_none() {
        cfg.tcp_user_timeout(TCP_USER_TIMEOUT);
    }
    Ok(cfg)
}

/// Asks an idle connection before it is handed out. A caller may drop a query that has not been
/// answered (a time limit, a cancelled call): the empty query waits behind it. A check that expires
/// also condemns every connection whose last good check is older, so a silent database costs one
/// `CHECK_LIMIT` and not one per idle connection (9B-01, 9B-02).
async fn check(
    client: &ClientWrapper,
    last_good: Instant,
    silent_at: &Mutex<Option<Instant>>,
) -> Result<(), HookError> {
    // A `MutexGuard` of this is never held across an `await`.
    let silent = || silent_at.lock().unwrap_or_else(PoisonError::into_inner);
    if silent().is_some_and(|at| last_good <= at) {
        return Err(HookError::message("idle since before a silent check"));
    }
    match tokio::time::timeout(CHECK_LIMIT, client.simple_query("")).await {
        Ok(answer) => answer.map(drop).map_err(HookError::Backend),
        Err(_) => {
            *silent() = Some(Instant::now());
            // deadpool drops the error of a hook without a line.
            tracing::warn!(
                kind = "db_check_silent",
                "a database connection did not answer its check; older idle connections are replaced"
            );
            Err(HookError::message("no answer to the check"))
        }
    }
}

/// The connection pool of the control plane.
pub struct Db {
    pool: Pool,
    target: String,
}

impl Db {
    /// The pool of `serve` and `admin create`, with the time limits of WB-009 2.4. It pings once.
    pub async fn connect(url: &str, max_size: usize) -> Result<Db, StoreError> {
        Self::open(serve_config(url)?, max_size).await
    }

    /// One connection for work with the owner role (break-glass): no `statement_timeout`, whatever
    /// the URL says (9B-06).
    pub async fn connect_owner(url: &str) -> Result<Db, StoreError> {
        let mut cfg = parse_url(url)?;
        let options = format!("{} {OWNER_LIMITS}", cfg.get_options().unwrap_or(""));
        cfg.options(options.trim_start());
        Self::open(cfg, 1).await
    }

    async fn open(cfg: tokio_postgres::Config, max_size: usize) -> Result<Db, StoreError> {
        let target = format!(
            "{}:{}/{}",
            match cfg.get_hosts().first() {
                Some(Host::Tcp(h)) => h.clone(),
                Some(Host::Unix(p)) => p.display().to_string(),
                None => String::new(),
            },
            cfg.get_ports().first().copied().unwrap_or(5432),
            cfg.get_dbname().unwrap_or("")
        );
        let mgr = deadpool_postgres::Manager::from_config(
            cfg,
            tokio_postgres::NoTls,
            // `check` asks the server, with its own time limit.
            ManagerConfig {
                recycling_method: RecyclingMethod::Fast,
            },
        );
        let silent_at = Arc::new(Mutex::new(None));
        // No pool timeouts: `client` has one limit over the whole checkout.
        let pool = Pool::builder(mgr)
            .max_size(max_size)
            .pre_recycle(Hook::async_fn(
                move |client: &mut ClientWrapper, metrics| {
                    let silent_at = silent_at.clone();
                    let last_good = metrics.recycled.unwrap_or(metrics.created);
                    Box::pin(async move { check(client, last_good, &silent_at).await })
                },
            ))
            .build()
            .map_err(|_| StoreError::Other("pool build".into()))?;
        let db = Db { pool, target };
        db.ping().await?;
        Ok(db)
    }

    /// A connection within `CHECKOUT_LIMIT`. Dropping the `get` gives its permit and connection back.
    pub async fn client(&self) -> Result<Conn, StoreError> {
        match tokio::time::timeout(CHECKOUT_LIMIT, self.pool.get()).await {
            Ok(conn) => Ok(conn?),
            Err(_) => Err(StoreError::Unavailable("pool timeout".into())),
        }
    }

    /// `SELECT 1`.
    pub async fn ping(&self) -> Result<(), StoreError> {
        let conn = self.client().await?;
        conn.query_one("SELECT 1", &[]).await?;
        Ok(())
    }

    /// `<host>:<port>/<dbname>` for the startup log; never the user or the password.
    pub fn target(&self) -> &str {
        &self.target
    }
}

/// Guard of the test harnesses of the workspace: `Ok` only for a `postgres://` URL whose every host
/// is a TCP loopback host and whose every port (authority, `?port=`) is explicit and not 5432, so a
/// test never reaches a developer's own cluster. The `Err` text names `var` and the rule, never the
/// URL (it holds a password). It parses with `tokio_postgres::Config` like the pool does, so
/// `?host=`, `?port=` and multi-host URLs are judged as the driver reads them. It is stricter than
/// the guard of `crates/wb-store/tests/common` in one rule: a unix-socket host is refused.
pub fn check_local_url(var: &str, url: &str) -> Result<(), String> {
    if !(url.starts_with("postgres://") || url.starts_with("postgresql://")) {
        return Err(format!("{var}: not a postgres:// URL"));
    }
    let config: tokio_postgres::Config = url
        .parse()
        .map_err(|_| format!("{var}: cannot parse the connection string"))?;
    if config.get_hosts().is_empty() {
        return Err(format!("{var}: no explicit host"));
    }
    for host in config.get_hosts() {
        let local = match host {
            Host::Unix(_) => false,
            Host::Tcp(h) => matches!(h.as_str(), "127.0.0.1" | "localhost" | "::1"),
        };
        if !local {
            return Err(format!("{var}: host is not a local TCP host"));
        }
    }
    if config.get_hostaddrs().iter().any(|a| !a.is_loopback()) {
        return Err(format!("{var}: hostaddr is not local"));
    }
    if config.get_ports().is_empty() {
        return Err(format!("{var}: no explicit port"));
    }
    // tokio-postgres reports the default port 5432 for a URL without a port, so this also
    // refuses that case.
    if config.get_ports().contains(&5432) {
        return Err(format!("{var}: port 5432 is refused"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_local_url_accepts_only_explicit_local_tcp_ports_other_than_5432() {
        for ok in [
            "postgres://u:p@127.0.0.1:54329/d",
            "postgresql://u:p@localhost:54329/d",
            "postgres://u:p@127.0.0.1:54329,127.0.0.1:54330/d",
        ] {
            assert_eq!(check_local_url("V", ok), Ok(()), "{ok}");
        }
        for bad in [
            "postgres://u:p@127.0.0.1/d",
            "postgres://u:p@127.0.0.1:5432/d",
            "postgres://u:p@127.0.0.1:54329,127.0.0.1:5432/d",
            "postgres://u:p@127.0.0.1:54329/d?port=5432",
            "postgres://u:p@db.example.com:54329/d",
            "postgres://u:p@127.0.0.1:54329,db.example.com:54329/d",
            "postgres://u:p@127.0.0.1:54329/d?host=/var/run/postgresql",
            "postgres:///d?host=/var/run/postgresql&port=54329",
            "mysql://u:p@127.0.0.1:54329/d",
        ] {
            let why = check_local_url("V", bad).expect_err(bad);
            assert!(
                why.starts_with("V: ") && !why.contains("p@"),
                "{bad}: {why}"
            );
        }
    }

    #[test]
    fn display_has_variant_sqlstate_and_constraint_only() {
        let u = StoreError::UniqueViolation {
            constraint: "app_user_email_key".into(),
        };
        assert_eq!(
            u.to_string(),
            "unique violation (SQLSTATE 23505), constraint app_user_email_key"
        );
        assert_eq!(
            StoreError::Failpoint("store.audit_fail").to_string(),
            "failpoint store.audit_fail"
        );
        assert_eq!(StoreError::Config("fixed").to_string(), "fixed");
    }

    /// 9B-07. The setting only: the kernel acts on it on Linux, which no test proves.
    #[test]
    fn serve_settings_have_tcp_user_timeout_unless_the_url_sets_one() {
        let base = "postgres://u:p@127.0.0.1:1/d";
        let limit = |url: &str| {
            let cfg = serve_config(url).expect("settings");
            cfg.get_tcp_user_timeout().copied()
        };
        assert_eq!(limit(base), Some(Duration::from_secs(15)));
        // 0 reads as "not set", so `serve` needs no warning for it (2.4).
        assert_eq!(
            limit(&format!("{base}?tcp_user_timeout=0")),
            Some(Duration::from_secs(15))
        );
        assert_eq!(
            limit(&format!("{base}?tcp_user_timeout=7")),
            Some(Duration::from_millis(7))
        );
    }

    #[tokio::test]
    async fn unreachable_database_is_unavailable_and_text_has_no_password() {
        // Port 1 refuses at once (never 5432: that is a developer's own Postgres).
        let Err(err) = Db::connect("postgres://u:s3cr3t-pw@127.0.0.1:1/d", 1).await else {
            panic!("nothing listens on port 1")
        };
        assert!(matches!(err, StoreError::Unavailable(_)), "{err:?}");
        assert!(!format!("{err} {err:?}").contains("s3cr3t-pw"));
    }

    #[tokio::test]
    async fn connect_refuses_sslmode_without_touching_the_network() {
        // Both refusals happen before any connection: no server is needed.
        let secret = "s3cr3t-pw";
        for (suffix, text) in [
            (
                "?sslmode=require",
                "sslmode=require is refused: no TLS to Postgres at M1",
            ),
            (
                "?sslmode=verify-full",
                "database URL does not parse; sslmode, if set, must be disable or prefer",
            ),
        ] {
            let url = format!("postgres://u:{secret}@127.0.0.1:1/d{suffix}");
            let Err(err) = Db::connect(&url, 1).await else {
                panic!("{suffix} must be refused")
            };
            assert!(
                matches!(&err, StoreError::Config(t) if *t == text),
                "{suffix}: {err:?}"
            );
            assert!(!err.to_string().contains(secret) && !format!("{err:?}").contains(secret));
        }
    }
}
