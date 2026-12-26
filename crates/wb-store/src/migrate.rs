//! Forward-only migration runner (WB-001 contract 2.11, `docs/p0/07` section 7).
//!
//! Order under one session advisory lock: create the tracking table, check every recorded row
//! against the binary's list, then apply each missing version in its own transaction together
//! with its tracking row. The lock lives on the connection, so a crash cannot leave it held.

use std::collections::HashMap;
use std::fmt;

use sha2::{Digest, Sha256};
use tokio_postgres::{Client, Config, NoTls};

use crate::db::{GenericClient, StoreError};

/// Session advisory lock key: the ASCII bytes of `wb_migra`.
const LOCK_KEY: i64 = 0x7762_5f6d_6967_7261;

/// Longest wait for the advisory lock when the connection sets no `lock_timeout` of its own (D39).
/// Known ceiling: a runner that waits behind a migration longer than this fails and can be rerun.
const LOCK_WAIT: &str = "10min";

/// SQLSTATE `lock_not_available`: the lock wait ended by `lock_timeout`.
const LOCK_TIMEOUT_SQLSTATE: &str = "55P03";

/// A migration file. `sql` has no `BEGIN` or `COMMIT`: the runner owns the transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Migration {
    pub version: u32,
    pub name: String,
    pub sql: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrateReport {
    /// Versions applied by this call, ascending.
    pub applied: Vec<u32>,
    /// Versions already recorded, ascending.
    pub already_applied: Vec<u32>,
}

/// `version` 0 in `Sql` means the failure is not tied to a migration (lock, tracking table, row read).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrateError {
    Connect(String),
    ChecksumMismatch {
        version: u32,
        recorded: String,
        current: String,
    },
    /// The database has a version this binary does not know.
    UnknownVersion {
        version: u32,
    },
    Sql {
        version: u32,
        sqlstate: Option<String>,
        message: String,
    },
}

impl fmt::Display for MigrateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect(m) => write!(f, "cannot connect to the database: {m}"),
            Self::ChecksumMismatch {
                version,
                recorded,
                current,
            } => write!(
                f,
                "migration {version:04} changed after it was applied (recorded {recorded}, current {current})"
            ),
            Self::UnknownVersion { version } => write!(
                f,
                "database has migration {version:04}, which this binary does not know"
            ),
            Self::Sql {
                version,
                sqlstate,
                message,
            } => write!(
                f,
                "migration step {version:04} failed ({}): {message}",
                sqlstate.as_deref().unwrap_or("no sqlstate")
            ),
        }
    }
}

impl std::error::Error for MigrateError {}

/// The migrations compiled into this binary, ascending by version.
pub fn embedded() -> Vec<Migration> {
    vec![
        Migration {
            version: 1,
            name: "baseline".into(),
            sql: include_str!("../migrations/0001_baseline.sql").into(),
        },
        Migration {
            version: 2,
            name: "break_glass_redaction".into(),
            sql: include_str!("../migrations/0002_break_glass_redaction.sql").into(),
        },
        Migration {
            version: 3,
            name: "node_rootful_acceptance".into(),
            sql: include_str!("../migrations/0003_node_rootful_acceptance.sql").into(),
        },
    ]
}

/// SHA-256 as lowercase hex: of a migration file, and of the new content of a redaction.
pub(crate) fn checksum(bytes: impl AsRef<[u8]>) -> String {
    use fmt::Write;
    Sha256::digest(bytes.as_ref())
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

pub async fn migrate(owner_url: &str) -> Result<MigrateReport, MigrateError> {
    migrate_with(owner_url, &embedded()).await
}

pub async fn migrate_with(
    owner_url: &str,
    migrations: &[Migration],
) -> Result<MigrateReport, MigrateError> {
    // The URL is never put in an error: it holds the owner password.
    let config: Config = owner_url
        .parse()
        .map_err(|_| MigrateError::Connect("invalid connection string".into()))?;
    let (mut client, connection) = config
        .connect(NoTls)
        .await
        .map_err(|e| MigrateError::Connect(e.to_string()))?;
    let driver = tokio::spawn(async move {
        let _ = connection.await;
    });

    let result = run(&mut client, migrations).await;

    // Closing the connection also releases the lock, so a failed unlock changes nothing.
    drop(client);
    let _ = driver.await;
    result
}

fn sql_error(version: u32, e: &tokio_postgres::Error) -> MigrateError {
    match e.as_db_error() {
        Some(db) => MigrateError::Sql {
            version,
            sqlstate: Some(db.code().code().to_string()),
            message: db.message().to_string(),
        },
        None => MigrateError::Sql {
            version,
            sqlstate: None,
            message: e.to_string(),
        },
    }
}

/// `sql_error`, with `text` in place of the message of a lock timeout.
fn lock_error(version: u32, e: &tokio_postgres::Error, text: &str) -> MigrateError {
    let mut err = sql_error(version, e);
    if let MigrateError::Sql {
        sqlstate: Some(state),
        message,
        ..
    } = &mut err
        && state == LOCK_TIMEOUT_SQLSTATE
    {
        *message = text.into();
    }
    err
}

async fn run(client: &mut Client, migrations: &[Migration]) -> Result<MigrateReport, MigrateError> {
    // No statement timeout, whatever the URL, the role or the database says: a data migration may
    // run long, and the wait for the lock below has its own limit.
    client
        .batch_execute("SET statement_timeout = 0")
        .await
        .map_err(|e| sql_error(0, &e))?;

    // 1. Lock first: every later step runs under it. Any role can take this key, so the wait is bounded
    //    (D39): a setting already present (URL `options=-c lock_timeout=...`) wins over the default.
    let configured: String = client
        .query_one("SELECT current_setting('lock_timeout')", &[])
        .await
        .map_err(|e| sql_error(0, &e))?
        .get(0);
    let bounded = configured == "0";
    if bounded {
        client
            .batch_execute(&format!("SET lock_timeout = '{LOCK_WAIT}'"))
            .await
            .map_err(|e| sql_error(0, &e))?;
    }
    client
        .execute("SELECT pg_advisory_lock($1)", &[&LOCK_KEY])
        .await
        .map_err(|e| lock_error(0, &e, "migration lock held by another session"))?;
    if bounded {
        // Table locks taken by a migration are not bounded by the wait for the advisory lock.
        client
            .batch_execute("RESET lock_timeout")
            .await
            .map_err(|e| sql_error(0, &e))?;
    }

    // 2. Tracking table.
    client
        .batch_execute(
            "CREATE TABLE IF NOT EXISTS schema_migration (
                 version    integer PRIMARY KEY,
                 name       text NOT NULL,
                 checksum   text NOT NULL,
                 applied_at timestamptz NOT NULL DEFAULT now()
             )",
        )
        .await
        .map_err(|e| sql_error(0, &e))?;

    // 3. Check every recorded row before anything is applied.
    let known: HashMap<u32, &Migration> = migrations.iter().map(|m| (m.version, m)).collect();
    let rows = client
        .query(
            "SELECT version, checksum FROM schema_migration ORDER BY version",
            &[],
        )
        .await
        .map_err(|e| sql_error(0, &e))?;
    let mut already_applied = Vec::with_capacity(rows.len());
    for row in &rows {
        let version = u32::try_from(row.get::<_, i32>(0))
            .map_err(|_| MigrateError::UnknownVersion { version: 0 })?;
        let recorded: String = row.get(1);
        let migration = known
            .get(&version)
            .ok_or(MigrateError::UnknownVersion { version })?;
        let current = checksum(&migration.sql);
        if recorded != current {
            return Err(MigrateError::ChecksumMismatch {
                version,
                recorded,
                current,
            });
        }
        already_applied.push(version);
    }

    // 4. Apply each missing version, ascending, one transaction each.
    let mut pending: Vec<&Migration> = migrations
        .iter()
        .filter(|m| !already_applied.contains(&m.version))
        .collect();
    pending.sort_by_key(|m| m.version);
    let mut applied = Vec::with_capacity(pending.len());
    for m in pending {
        let version_db = i32::try_from(m.version).map_err(|_| MigrateError::Sql {
            version: m.version,
            sqlstate: None,
            message: "version out of range".into(),
        })?;
        let tx = client
            .transaction()
            .await
            .map_err(|e| sql_error(m.version, &e))?;
        tx.batch_execute(&m.sql).await.map_err(|e| {
            lock_error(
                m.version,
                &e,
                "a table lock was not free in time and nothing of this migration was applied: \
                 stop `serve`, close other sessions on the database and run `migrate` again",
            )
        })?;
        tx.execute(
            "INSERT INTO schema_migration (version, name, checksum) VALUES ($1, $2, $3)",
            &[&version_db, &m.name, &checksum(&m.sql)],
        )
        .await
        .map_err(|e| sql_error(m.version, &e))?;
        tx.commit().await.map_err(|e| sql_error(m.version, &e))?;
        applied.push(m.version);
    }

    // 5. Unlock (the caller closes the connection, which would release it anyway).
    let _ = client
        .execute("SELECT pg_advisory_unlock($1)", &[&LOCK_KEY])
        .await;

    Ok(MigrateReport {
        applied,
        already_applied,
    })
}

/// How the database compares with the migrations compiled into this binary (CI-06 (e)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaStatus {
    Current,
    /// No `schema_migration` table, or no row in it.
    Missing,
    Behind {
        db: u32,
        binary: u32,
    },
    /// The database has a version this binary does not know.
    Ahead {
        db: u32,
        binary: u32,
    },
    ChecksumMismatch {
        version: u32,
    },
}

/// Pure part of `schema_status`: `recorded` is `(version, checksum)` of every row.
fn status_of(recorded: &[(u32, String)], binary: &[Migration]) -> SchemaStatus {
    let Some(db) = recorded.iter().map(|r| r.0).max() else {
        return SchemaStatus::Missing;
    };
    let bin = binary.iter().map(|m| m.version).max().unwrap_or(0);
    if recorded
        .iter()
        .any(|(v, _)| !binary.iter().any(|m| m.version == *v))
    {
        return SchemaStatus::Ahead { db, binary: bin };
    }
    let mismatch = recorded
        .iter()
        .filter(|(v, sum)| {
            binary
                .iter()
                .any(|m| m.version == *v && checksum(&m.sql) != *sum)
        })
        .map(|r| r.0)
        .min();
    if let Some(version) = mismatch {
        return SchemaStatus::ChecksumMismatch { version };
    }
    if binary
        .iter()
        .any(|m| !recorded.iter().any(|(v, _)| *v == m.version))
    {
        return SchemaStatus::Behind { db, binary: bin };
    }
    SchemaStatus::Current
}

/// Reads `schema_migration` (the app role has SELECT) and compares it with `embedded()`.
pub async fn schema_status(c: &impl GenericClient) -> Result<SchemaStatus, StoreError> {
    let rows = match c
        .query("SELECT version, checksum FROM schema_migration", &[])
        .await
    {
        Ok(rows) => rows,
        // 42P01: the table does not exist, so nothing was ever migrated.
        Err(e) if e.as_db_error().is_some_and(|d| d.code().code() == "42P01") => {
            return Ok(SchemaStatus::Missing);
        }
        Err(e) => return Err(e.into()),
    };
    let mut recorded = Vec::with_capacity(rows.len());
    for r in &rows {
        let v: i32 = r.try_get(0)?;
        let v =
            u32::try_from(v).map_err(|_| StoreError::Other("negative migration version".into()))?;
        recorded.push((v, r.try_get::<_, String>(1)?));
    }
    Ok(status_of(&recorded, &embedded()))
}

#[cfg(test)]
mod status_tests {
    use super::*;

    fn mig(version: u32, sql: &str) -> Migration {
        Migration {
            version,
            name: format!("m{version}"),
            sql: sql.into(),
        }
    }

    fn rec(m: &Migration) -> (u32, String) {
        (m.version, checksum(&m.sql))
    }

    #[test]
    fn status_of_covers_every_variant() {
        let (a, b) = (mig(1, "a"), mig(2, "b"));
        let both = [a.clone(), b.clone()];
        assert_eq!(status_of(&[], &both), SchemaStatus::Missing);
        assert_eq!(status_of(&[rec(&a), rec(&b)], &both), SchemaStatus::Current);
        assert_eq!(
            status_of(&[rec(&a)], &both),
            SchemaStatus::Behind { db: 1, binary: 2 }
        );
        assert_eq!(
            status_of(&[rec(&a), rec(&b), rec(&mig(3, "c"))], &both),
            SchemaStatus::Ahead { db: 3, binary: 2 }
        );
        assert_eq!(
            status_of(&[rec(&a), (2, "00".into())], &both),
            SchemaStatus::ChecksumMismatch { version: 2 }
        );
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicU32, Ordering};

    use tokio_postgres::config::Host;

    use super::*;

    // ---- pure tests ----

    #[test]
    fn checksum_is_lowercase_hex_sha256() {
        assert_eq!(
            checksum("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn embedded_list_matches_the_migration_files() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let mut on_disk = BTreeSet::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let file = entry.unwrap().file_name().into_string().unwrap();
            let stem = file.strip_suffix(".sql").expect("only .sql files");
            let (number, slug) = stem.split_once('_').expect("NNNN_slug.sql");
            assert_eq!(number.len(), 4, "{file}");
            on_disk.insert((number.parse::<u32>().unwrap(), slug.to_string()));
        }
        let list = embedded();
        let embedded_set: BTreeSet<_> = list.iter().map(|m| (m.version, m.name.clone())).collect();
        assert_eq!(on_disk, embedded_set, "register every file in embedded()");
        assert!(list.windows(2).all(|w| w[0].version < w[1].version));
        for m in &list {
            for line in m.sql.lines() {
                let l = line.trim().to_ascii_uppercase();
                assert!(
                    l != "BEGIN;" && l != "COMMIT;",
                    "migration {} owns no transaction",
                    m.version
                );
            }
        }
    }

    #[test]
    fn error_text_never_holds_a_url() {
        let e = MigrateError::Connect("invalid connection string".into());
        assert!(!e.to_string().contains("postgres://"));
    }

    #[test]
    fn guard_accepts_local_clusters_and_refuses_everything_else() {
        let ok = [
            "postgres://u:p@127.0.0.1:54329/db",
            "postgres://u:p@localhost:54329/db",
            "postgres://u:p@[::1]:54329/db",
            "postgres://u:p@%2Ftmp%2Fsock:54329/db",
        ];
        for url in ok {
            assert_eq!(check_local_url("X", url), Ok(()), "{url}");
        }
        let refused = [
            ("postgres://u:p@127.0.0.1:5432/db", "5432"),
            ("postgres://u:p@127.0.0.1/db", "port"),
            ("postgres://u:p@db.example.com:54329/db", "host"),
            ("postgres://u:p@10.0.0.5:54329/db", "host"),
            ("postgres://u:p@127.0.0.1:54329,10.0.0.5:54329/db", "host"),
            (
                "postgres://u:p@127.0.0.1:54329/db?hostaddr=10.0.0.5",
                "hostaddr",
            ),
            ("postgres:///db?port=54329", "host"),
            ("not a url", "parse"),
        ];
        for (url, why) in refused {
            let err = check_local_url("X", url).unwrap_err();
            assert!(err.contains(why), "{url}: {err}");
            assert!(
                !err.contains(":p@"),
                "the refusal must not echo the password: {err}"
            );
        }
    }

    // ---- database tests: they need the throwaway cluster and fail, never skip, without it ----

    /// Refuses anything but an explicit, non-5432 port on a local host (contract 2.11), so a test can
    /// never reach a developer's own cluster.
    fn check_local_url(var: &str, url: &str) -> Result<(), String> {
        let config: Config = url
            .parse()
            .map_err(|_| format!("{var}: cannot parse the connection string"))?;
        if config.get_hosts().is_empty() {
            return Err(format!("{var}: no explicit host"));
        }
        for host in config.get_hosts() {
            let local = match host {
                Host::Unix(_) => true,
                Host::Tcp(h) => matches!(h.as_str(), "127.0.0.1" | "localhost" | "::1"),
            };
            if !local {
                return Err(format!("{var}: host is not local"));
            }
        }
        if config.get_hostaddrs().iter().any(|a| !a.is_loopback()) {
            return Err(format!("{var}: hostaddr is not local"));
        }
        if config.get_ports().is_empty() {
            return Err(format!("{var}: no explicit port"));
        }
        if config.get_ports().contains(&5432) {
            return Err(format!("{var}: port 5432 is refused"));
        }
        Ok(())
    }

    fn env_url(var: &str) -> String {
        let url = std::env::var(var).unwrap_or_else(|_| {
            panic!(
                "{var} is not set: run `scripts/pg-test-cluster.sh start`, then `source \"$(scripts/pg-test-cluster.sh env | sed 's/^source //')\"`"
            )
        });
        if let Err(why) = check_local_url(var, &url) {
            panic!("{why}");
        }
        url
    }

    /// A connected client. Dropping it aborts the task that drives the connection, so the server
    /// session ends at once (a dropped tokio-postgres client can leave it open for a while).
    struct Session {
        client: Client,
        driver: tokio::task::JoinHandle<()>,
    }

    impl std::ops::Deref for Session {
        type Target = Client;

        fn deref(&self) -> &Client {
            &self.client
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            self.driver.abort();
        }
    }

    /// The connection runs on its own runtime, not the test's: when `TestDb::drop` blocks the test
    /// thread, a dropped session must still close, or `DROP DATABASE` waits for it.
    fn background() -> &'static tokio::runtime::Runtime {
        static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
        RT.get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .expect("background runtime")
        })
    }

    async fn connect_plain(url: &str) -> Session {
        let (client, connection) = tokio_postgres::connect(url, NoTls).await.unwrap();
        let driver = background().spawn(async move {
            let _ = connection.await;
        });
        Session { client, driver }
    }

    /// Per-test database `wb_t_<pid>_<n>`. `Drop` removes it, so a failing assertion does not leak it.
    struct TestDb {
        name: String,
        owner_base: String,
        owner_url: String,
    }

    impl TestDb {
        async fn create() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let owner_base = env_url("WB_TEST_OWNER_DATABASE_URL");
            env_url("WB_TEST_APP_DATABASE_URL");
            let name = format!(
                "wb_t_{}_{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            );
            let admin = connect_plain(&owner_base).await;
            admin
                .batch_execute(&format!("CREATE DATABASE {name} OWNER wb_owner"))
                .await
                .unwrap();
            let (head, _) = owner_base.rsplit_once('/').unwrap();
            let owner_url = format!("{head}/{name}");
            Self {
                name,
                owner_base,
                owner_url,
            }
        }
    }

    impl Drop for TestDb {
        fn drop(&mut self) {
            let url = self.owner_base.clone();
            let name = self.name.clone();
            // A fresh thread and runtime: `Drop` cannot await, and it also runs while a failed test unwinds.
            let outcome = std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("runtime");
                rt.block_on(async move {
                    let admin = connect_plain(&url).await;
                    // The owner cannot terminate a session of another role (42501) while a backend is
                    // still closing. Retry until the session is gone, for at most 10 seconds.
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                    loop {
                        let dropped = admin
                            .batch_execute(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
                            .await;
                        if dropped.is_ok() || std::time::Instant::now() >= deadline {
                            break dropped;
                        }
                        // Bounded poll in teardown only (10 s at most); no assertion waits on a sleep.
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                })
            })
            .join();
            // A leaked database must not hide behind a green run: fail the test (never while unwinding).
            let failure = match outcome {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(e.as_db_error().map_or(e.to_string(), |d| d.to_string())),
                Err(_) => Some("the cleanup thread panicked".to_string()),
            };
            if let Some(why) = failure {
                let message = format!(
                    "could not drop test database {}: {why}: drop it by hand",
                    self.name
                );
                if std::thread::panicking() {
                    eprintln!("{message}");
                } else {
                    panic!("{message}");
                }
            }
        }
    }

    async fn migration_versions(url: &str) -> Vec<i32> {
        let c = connect_plain(url).await;
        let rows = c
            .query("SELECT version FROM schema_migration ORDER BY version", &[])
            .await
            .unwrap();
        rows.iter().map(|r| r.get(0)).collect()
    }

    async fn table_count(url: &str) -> i64 {
        let c = connect_plain(url).await;
        c.query_one(
            "SELECT count(*) FROM information_schema.tables
             WHERE table_schema = 'public' AND table_type = 'BASE TABLE' AND table_name <> 'schema_migration'",
            &[],
        )
        .await
        .unwrap()
        .get(0)
    }

    #[tokio::test]
    async fn applies_once_and_reapplying_is_a_no_op() {
        let db = TestDb::create().await;
        let first = migrate(&db.owner_url).await.unwrap();
        assert_eq!(first.applied, [1, 2, 3]);
        assert!(first.already_applied.is_empty());
        assert_eq!(table_count(&db.owner_url).await, 28);
        let second = migrate(&db.owner_url).await.unwrap();
        assert!(second.applied.is_empty());
        assert_eq!(second.already_applied, [1, 2, 3]);
        assert_eq!(migration_versions(&db.owner_url).await, [1, 2, 3]);
    }

    #[tokio::test]
    async fn changed_file_is_refused_and_nothing_changes() {
        let db = TestDb::create().await;
        migrate(&db.owner_url).await.unwrap();
        let mut changed = embedded();
        changed[0].sql.push(' ');
        let err = migrate_with(&db.owner_url, &changed).await.unwrap_err();
        assert!(
            matches!(err, MigrateError::ChecksumMismatch { version: 1, .. }),
            "{err:?}"
        );
        assert_eq!(migration_versions(&db.owner_url).await, [1, 2, 3]);
        assert_eq!(table_count(&db.owner_url).await, 28);
    }

    #[tokio::test]
    async fn version_unknown_to_the_binary_is_refused() {
        let db = TestDb::create().await;
        migrate(&db.owner_url).await.unwrap();
        let err = migrate_with(&db.owner_url, &[]).await.unwrap_err();
        assert_eq!(err, MigrateError::UnknownVersion { version: 1 });
    }

    #[tokio::test]
    async fn failing_step_rolls_back_its_tracking_row_and_its_tables() {
        let db = TestDb::create().await;
        let bad = [Migration {
            version: 1,
            name: "bad".into(),
            sql: "CREATE TABLE half_done (a int); SELECT 1 / 0;".into(),
        }];
        let err = migrate_with(&db.owner_url, &bad).await.unwrap_err();
        assert!(
            matches!(&err, MigrateError::Sql { version: 1, sqlstate: Some(s), .. } if s == "22012"),
            "{err:?}"
        );
        assert!(migration_versions(&db.owner_url).await.is_empty());
        let c = connect_plain(&db.owner_url).await;
        let leftover: Option<String> = c
            .query_one("SELECT to_regclass('half_done')::text", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(leftover, None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_concurrent_runs_apply_exactly_once() {
        let db = TestDb::create().await;
        let (a, b) = tokio::join!(migrate(&db.owner_url), migrate(&db.owner_url));
        let (a, b) = (a.unwrap(), b.unwrap());
        let mut applied: Vec<_> = [a.applied, b.applied].concat();
        applied.sort();
        assert_eq!(applied, [1, 2, 3], "exactly one run applied them");
        assert_eq!(migration_versions(&db.owner_url).await, [1, 2, 3]);
    }

    /// SQLSTATE of the database error that `sql` raises, as the owner of `url`.
    async fn failing_state(c: &Client, sql: &str) -> String {
        let err = c.batch_execute(sql).await.unwrap_err();
        err.as_db_error()
            .expect("a database error")
            .code()
            .code()
            .to_string()
    }

    /// D19: a grant that the closing check must catch. 0001 fails whole: no table, no tracking row.
    async fn assert_closing_check_refuses(grant: &str) {
        let db = TestDb::create().await;
        let owner = connect_plain(&db.owner_url).await;
        owner
            .batch_execute(&grant.replace("<db>", &db.name))
            .await
            .unwrap();
        let err = migrate(&db.owner_url).await.unwrap_err();
        assert!(
            matches!(&err, MigrateError::Sql { version: 1, sqlstate: Some(s), message }
                if s == "P0001" && message.contains("wb_app")),
            "{grant}: {err:?}"
        );
        assert_eq!(table_count(&db.owner_url).await, 0, "{grant}");
        assert!(
            migration_versions(&db.owner_url).await.is_empty(),
            "{grant}"
        );
    }

    #[tokio::test]
    async fn closing_check_refuses_create_on_schema_public() {
        assert_closing_check_refuses("GRANT CREATE ON SCHEMA public TO wb_app").await;
    }

    #[tokio::test]
    async fn closing_check_refuses_create_on_the_database() {
        assert_closing_check_refuses("GRANT CREATE ON DATABASE <db> TO wb_app").await;
    }

    #[tokio::test]
    async fn closing_check_refuses_temporary_on_the_database() {
        assert_closing_check_refuses("GRANT TEMPORARY ON DATABASE <db> TO wb_app").await;
    }

    #[tokio::test]
    async fn closing_check_refuses_update_on_the_tracking_table() {
        // The runner creates schema_migration with IF NOT EXISTS, so a pre-grant on it survives to 0001.
        let db = TestDb::create().await;
        let owner = connect_plain(&db.owner_url).await;
        owner
            .batch_execute(
                "CREATE TABLE schema_migration (version integer PRIMARY KEY, name text NOT NULL,
                     checksum text NOT NULL, applied_at timestamptz NOT NULL DEFAULT now());
                 GRANT UPDATE ON schema_migration TO wb_app",
            )
            .await
            .unwrap();
        let err = migrate(&db.owner_url).await.unwrap_err();
        assert!(
            matches!(&err, MigrateError::Sql { version: 1, sqlstate: Some(s), .. } if s == "P0001"),
            "{err:?}"
        );
        assert_eq!(table_count(&db.owner_url).await, 0);
    }

    /// D39: a session of `wb_app` holds the lock key; the runner gives up at `lock_timeout`
    /// (from the URL here) instead of waiting for ever.
    #[tokio::test]
    async fn lock_held_by_another_session_ends_in_55p03() {
        let db = TestDb::create().await;
        let (head, _) = env_url("WB_TEST_APP_DATABASE_URL")
            .rsplit_once('/')
            .map(|(h, _)| (h.to_string(), ()))
            .unwrap();
        let app = connect_plain(&format!("{head}/{}", db.name)).await;
        app.execute("SELECT pg_advisory_lock($1)", &[&LOCK_KEY])
            .await
            .unwrap();
        let url = format!("{}?options=-c%20lock_timeout%3D1s", db.owner_url);
        let err = migrate(&url).await.unwrap_err();
        assert_eq!(
            err,
            MigrateError::Sql {
                version: 0,
                sqlstate: Some("55P03".into()),
                message: "migration lock held by another session".into(),
            }
        );
        drop(app);
        // The lock is free again: the same runner now applies 0001.
        assert_eq!(migrate(&db.owner_url).await.unwrap().applied, [1, 2, 3]);
    }

    /// D23 and D24: copied tenancy keys, snapshot binding and the set-once trigger (psql proof in the F-01 report).
    #[tokio::test]
    async fn tenancy_keys_and_snapshot_binding_are_enforced() {
        const U: &str = "00000000-0000-0000-0000-0000000000";
        let id = |n: u32| format!("{U}{n:02}");
        let (org1, org2, user, ws, p1, p2) = (id(1), id(2), id(3), id(4), id(5), id(6));
        let (node1, node2, def, wfd, snap1, snap2, run, task) =
            (id(7), id(8), id(9), id(10), id(11), id(12), id(13), id(14));
        let db = TestDb::create().await;
        migrate(&db.owner_url).await.unwrap();
        let c = connect_plain(&db.owner_url).await;
        c.batch_execute(&format!(
            "INSERT INTO organization (id, slug, name) VALUES ('{org1}', 'o1', 'o1'), ('{org2}', 'o2', 'o2');
             INSERT INTO app_user (id, email, display_name, password_hash) VALUES ('{user}', 'u@x', 'u', 'h');
             INSERT INTO workspace (id, organization_id, slug, name) VALUES ('{ws}', '{org1}', 'w', 'w');
             INSERT INTO project (id, organization_id, workspace_id, slug, name, created_by) VALUES
                 ('{p1}', '{org1}', '{ws}', 'p1', 'p1', '{user}'), ('{p2}', '{org1}', '{ws}', 'p2', 'p2', '{user}');
             INSERT INTO execution_node (id, organization_id, name, kind) VALUES
                 ('{node1}', '{org1}', 'n', 'shared'), ('{node2}', '{org2}', 'n', 'shared');
             INSERT INTO agent_definition (id, organization_id, name, version, framework_id, prompt_template, created_by)
                 VALUES ('{def}', '{org1}', 'd', 1, 'claude-code', 't', '{user}');
             INSERT INTO workflow_definition (id, organization_id, workspace_id, project_id, name, version, spec, spec_sha256, created_by)
                 VALUES ('{wfd}', '{org1}', '{ws}', '{p1}', 'wf', 1, '{{}}', 'x', '{user}');
             INSERT INTO execution_policy_snapshot (id, organization_id, project_id, schema_version, content, content_sha256, isolation, credential_mode)
                 VALUES ('{snap1}', '{org1}', '{p1}', 1, '{{}}', 'x', 'process', 'cli-login'),
                        ('{snap2}', '{org1}', '{p2}', 1, '{{}}', 'x', 'process', 'cli-login');
             INSERT INTO workflow_run (id, organization_id, workspace_id, project_id, workflow_definition_id, state, submitted_by, idempotency_key)
                 VALUES ('{run}', '{org1}', '{ws}', '{p1}', '{wfd}', 'created', '{user}', 'k');
             INSERT INTO workflow_task (id, run_id, organization_id, workspace_id, project_id, task_key, state, agent_definition_id, idempotent, retry_policy)
                 VALUES ('{task}', '{run}', '{org1}', '{ws}', '{p1}', 't', 'pending', '{def}', true, '{{}}')"
        ))
        .await
        .unwrap();

        // D23: the snapshot's organization must be the project's organization.
        assert_eq!(
            failing_state(
                &c,
                &format!(
                    "INSERT INTO execution_policy_snapshot (id, organization_id, project_id, schema_version, content, content_sha256, isolation, credential_mode)
                     VALUES ('{}', '{org2}', '{p1}', 1, '{{}}', 'x', 'process', 'cli-login')",
                    id(90)
                )
            )
            .await,
            "23503"
        );
        // D23: a command cannot name a node of another organization.
        assert_eq!(
            failing_state(
                &c,
                &format!(
                    "INSERT INTO command (command_id, idempotency_key, command_type, organization_id, node_id, payload, \"authorization\", correlation_id, deadline)
                     VALUES ('{0}', 'k', 'STOP_WORKER', '{org1}', '{node2}', '{{}}', '{{}}', '{0}', now())",
                    id(91)
                )
            )
            .await,
            "23503"
        );

        let exec = |n: u32, tail_cols: &str, tail_vals: &str| {
            format!(
                "INSERT INTO agent_execution (id, task_id, run_id, organization_id, workspace_id, project_id, agent_definition_id, framework_id, state, input{tail_cols})
                 VALUES ('{}', '{task}', '{run}', '{org1}', '{ws}', '{p1}', '{def}', 'claude-code', 'created', '{{}}'{tail_vals})",
                id(n)
            )
        };
        // D23: node of another organization.
        assert_eq!(
            failing_state(&c, &exec(30, ", node_id", &format!(", '{node2}'"))).await,
            "23503"
        );
        // D24: snapshot of another project; copied mode that differs; link without mode.
        assert_eq!(
            failing_state(
                &c,
                &exec(
                    31,
                    ", policy_snapshot_id, credential_mode",
                    &format!(", '{snap2}', 'cli-login'")
                )
            )
            .await,
            "23503"
        );
        assert_eq!(
            failing_state(
                &c,
                &exec(
                    32,
                    ", policy_snapshot_id, credential_mode",
                    &format!(", '{snap1}', 'api-key'")
                )
            )
            .await,
            "23503"
        );
        assert_eq!(
            failing_state(
                &c,
                &exec(33, ", policy_snapshot_id", &format!(", '{snap1}'"))
            )
            .await,
            "23514"
        );
        // A consistent execution is accepted.
        c.batch_execute(&exec(
            34,
            ", node_id, policy_snapshot_id, credential_mode",
            &format!(", '{node1}', '{snap1}', 'cli-login'"),
        ))
        .await
        .unwrap();
        // D24: once set, the link and the mode cannot change (23001); other columns can.
        let upd = |set: &str| format!("UPDATE agent_execution SET {set} WHERE id = '{}'", id(34));
        assert_eq!(
            failing_state(&c, &upd(&format!("policy_snapshot_id = '{snap2}'"))).await,
            "23001"
        );
        assert_eq!(
            failing_state(&c, &upd("credential_mode = 'api-key'")).await,
            "23001"
        );
        assert_eq!(
            failing_state(
                &c,
                &upd("policy_snapshot_id = NULL, credential_mode = NULL")
            )
            .await,
            "23001"
        );
        c.batch_execute(&upd("state = 'queued', credential_mode = 'cli-login'"))
            .await
            .unwrap();
    }

    /// Not a check: migrates a database and keeps it so that `psql` can list it.
    /// Run: `cargo test -p wb-store keep_migrated_database -- --ignored --nocapture`, drop it by hand.
    #[tokio::test]
    #[ignore]
    async fn keep_migrated_database() {
        let db = TestDb::create().await;
        migrate(&db.owner_url).await.unwrap();
        println!("KEPT_DATABASE={}", db.name);
    }
}
