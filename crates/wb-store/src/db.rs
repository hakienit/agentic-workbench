//! Pool, transaction types and `StoreError` (docs/specs/WB-003-tasks.md 2.5).
//!
//! No `tokio_postgres` or `deadpool_postgres` type is named by a caller of `wb-server`: it uses
//! `Db`, `Conn`, `Tx`, `begin`, `commit` and `StoreError` only.

use std::time::Duration;

use deadpool_postgres::{ManagerConfig, Pool, RecyclingMethod, Runtime};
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

/// The connection pool of the control plane.
pub struct Db {
    pool: Pool,
    target: String,
}

impl Db {
    /// T-11: parse, refuse `sslmode=require`, build the pool, ping once. No error text holds the URL.
    pub async fn connect(url: &str, max_size: usize) -> Result<Db, StoreError> {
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
            ManagerConfig {
                recycling_method: RecyclingMethod::Fast,
            },
        );
        // The timeouts keep an unreachable or saturated database from hanging a request forever.
        let pool = Pool::builder(mgr)
            .max_size(max_size)
            .runtime(Runtime::Tokio1)
            .wait_timeout(Some(Duration::from_secs(10)))
            .create_timeout(Some(Duration::from_secs(10)))
            .build()
            .map_err(|_| StoreError::Other("pool build".into()))?;
        let db = Db { pool, target };
        db.ping().await?;
        Ok(db)
    }

    pub async fn client(&self) -> Result<Conn, StoreError> {
        Ok(self.pool.get().await?)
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

#[cfg(test)]
mod tests {
    use super::*;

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
