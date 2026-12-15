//! Helpers of the wb-store integration tests (WB-001 contract 2.11, task Q-04).
//!
//! Connection guard: a test never reaches a developer's own cluster. The two URLs come only from
//! `WB_TEST_OWNER_DATABASE_URL` and `WB_TEST_APP_DATABASE_URL`; a missing variable, a URL without
//! an explicit port, port 5432, or a host that is not local makes the test FAIL (never skip).
//! No message here prints a URL: the URLs hold passwords.
//!
//! Each test gets its own database `wb_t_<pid>_<n>` owned by `wb_owner`. `TestDb` drops it in
//! `Drop`, so a failing assertion does not leak it.

use std::fmt::Debug;
use std::sync::atomic::{AtomicU32, Ordering};

use tokio_postgres::config::Host;
use tokio_postgres::error::DbError;
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, Config, NoTls};
use uuid::Uuid;

pub const OWNER_VAR: &str = "WB_TEST_OWNER_DATABASE_URL";
pub const APP_VAR: &str = "WB_TEST_APP_DATABASE_URL";

/// The migration advisory lock key of contract 2.11 (the ASCII bytes of `wb_migra`).
pub const LOCK_KEY: i64 = 0x7762_5f6d_6967_7261;

// ---------------------------------------------------------------------------------------------
// Connection guard
// ---------------------------------------------------------------------------------------------

/// Pure guard: `Ok` only for a URL-form connection string with explicit local hosts and explicit
/// ports, none of them 5432. The `Err` text names the variable and the rule, never the URL.
pub fn check_local_url(var: &str, url: &str) -> Result<(), String> {
    if !(url.starts_with("postgres://") || url.starts_with("postgresql://")) {
        return Err(format!("{var}: not a postgres:// URL"));
    }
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
    // tokio-postgres reports the default port 5432 for a URL without a port, so the next check
    // also refuses that case; the check above is a second guard.
    if config.get_ports().contains(&5432) {
        return Err(format!("{var}: port 5432 is refused"));
    }
    Ok(())
}

/// Pure: look the variable up through `lookup` and run the guard. A missing variable names the
/// script that creates the cluster.
pub fn guarded_url(var: &str, lookup: impl Fn(&str) -> Option<String>) -> Result<String, String> {
    let url = lookup(var).ok_or_else(|| {
        format!(
            "{var} is not set: run `scripts/pg-test-cluster.sh start`, then `source` the file that `scripts/pg-test-cluster.sh env` prints"
        )
    })?;
    check_local_url(var, &url)?;
    Ok(url)
}

fn env_url(var: &str) -> String {
    guarded_url(var, |v| std::env::var(v).ok()).unwrap_or_else(|why| panic!("{why}"))
}

/// Replace the database name of a `postgres://` URL, keeping credentials, host, port and query.
fn with_dbname(url: &str, db: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (url, None),
    };
    let (head, _) = base.rsplit_once('/').expect("URL has a database part");
    match query {
        Some(q) => format!("{head}/{db}?{q}"),
        None => format!("{head}/{db}"),
    }
}

/// Adds a libpq `options=-c lock_timeout=<ms>ms` parameter to a URL. The result passes the same
/// connection guard as every other URL (WB-001 contract 2.11, D39).
pub fn with_lock_timeout_ms(url: &str, ms: u32) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    let out = format!("{url}{sep}options=-c%20lock_timeout%3D{ms}ms");
    check_local_url(OWNER_VAR, &out).unwrap_or_else(|why| panic!("{why}"));
    out
}

// ---------------------------------------------------------------------------------------------
// Connections and per-test database
// ---------------------------------------------------------------------------------------------

/// A connected client. Dropping it aborts the task that drives the connection, so the server
/// session ends at once (a dropped tokio-postgres client can leave it open for a while).
pub struct Session {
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

pub async fn connect(url: &str) -> Session {
    let (client, connection) = tokio_postgres::connect(url, NoTls)
        .await
        .unwrap_or_else(|e| panic!("cannot connect to the test cluster: {e}"));
    // The connection runs on its own runtime, not the test's: when `TestDb::drop` blocks the test
    // thread, a dropped session must still close, or `DROP DATABASE` waits for it (the owner role
    // cannot terminate a `wb_app` session).
    let driver = background().spawn(async move {
        let _ = connection.await;
    });
    Session { client, driver }
}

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

/// Advisory key of the cluster gate (the ASCII bytes of `wb_gate_`), taken in database `wb_owner`.
/// Every `TestDb` holds it shared; a test that changes cluster-wide state (a parameter ACL, which
/// the closing check of every migration sees) holds it exclusive, so no other test migrates then.
const GATE_KEY: i64 = 0x7762_5f67_6174_655f;

/// Statements that `TestDb::drop` runs as the cluster superuser before it drops the database.
type SuperCleanup = Vec<String>;

pub struct TestDb {
    pub name: String,
    pub owner_url: String,
    pub app_url: String,
    admin_url: String,
    super_cleanup: SuperCleanup,
    /// Holds the gate lock for the life of the test; the server frees it when the session ends.
    _gate: Session,
}

/// URL of the cluster superuser `wb_super` (database `postgres`). The password is read from the
/// 0600 `pgpass` file that `scripts/pg-test-cluster.sh start` writes into its directory; the
/// directory name is derived from the port of `owner_url` (or `WB_PG_DIR`). Never printed.
fn super_url(owner_url: &str) -> String {
    let config: Config = owner_url.parse().expect("owner URL");
    let port = config.get_ports().first().copied().expect("port");
    let dir = std::env::var("WB_PG_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join(format!("wb-pg-test-{port}")));
    let pgpass = std::fs::read_to_string(dir.join("pgpass")).unwrap_or_else(|_| {
        panic!("no superuser file in the test cluster directory: create the cluster with `scripts/pg-test-cluster.sh start`")
    });
    let password = pgpass
        .lines()
        .find_map(|l| {
            l.rsplit_once(':')
                .filter(|(head, _)| head.ends_with(":wb_super"))
        })
        .map(|(_, pw)| pw.to_string())
        .expect("a wb_super line in the cluster pgpass file");
    let url = format!("postgres://wb_super:{password}@127.0.0.1:{port}/postgres");
    check_local_url("superuser URL", &url).unwrap_or_else(|why| panic!("{why}"));
    url
}

impl TestDb {
    /// Creates `wb_t_<pid>_<n>` owned by `wb_owner`. Both derived URLs pass the guard again.
    pub async fn create() -> Self {
        Self::create_gated(false).await
    }

    /// Like `create`, but waits until no other `TestDb` exists and keeps all others out until it
    /// drops. For tests that touch cluster-wide state through `superuser()`.
    pub async fn create_exclusive() -> Self {
        Self::create_gated(true).await
    }

    /// A session of the cluster superuser `wb_super`: the owner role cannot make cluster-wide
    /// grants (for example `GRANT SET ON PARAMETER`).
    pub async fn superuser(&self) -> Session {
        connect(&super_url(&self.owner_url)).await
    }

    /// Registers SQL that `drop` runs as the superuser before the database goes, also when the
    /// test fails. Use it to undo cluster-wide state.
    pub fn super_cleanup(&mut self, sql: &str) {
        self.super_cleanup.push(sql.to_string());
    }

    async fn create_gated(exclusive: bool) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let owner_base = env_url(OWNER_VAR);
        let app_base = env_url(APP_VAR);
        let name = format!(
            "wb_t_{}_{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        );
        let owner_url = with_dbname(&owner_base, &name);
        let app_url = with_dbname(&app_base, &name);
        check_local_url(OWNER_VAR, &owner_url).unwrap_or_else(|why| panic!("{why}"));
        check_local_url(APP_VAR, &app_url).unwrap_or_else(|why| panic!("{why}"));
        let admin = connect(&owner_base).await;
        let take = if exclusive {
            "SELECT pg_advisory_lock($1)"
        } else {
            "SELECT pg_advisory_lock_shared($1)"
        };
        admin
            .execute(take, &[&GATE_KEY])
            .await
            .unwrap_or_else(|e| panic!("cannot take the cluster gate: {e}"));
        admin
            .batch_execute(&format!("CREATE DATABASE {name} OWNER wb_owner"))
            .await
            .unwrap_or_else(|e| panic!("cannot create database {name}: {e}"));
        Self {
            name,
            owner_url,
            app_url,
            admin_url: owner_base,
            super_cleanup: Vec::new(),
            _gate: admin,
        }
    }

    pub async fn owner(&self) -> Session {
        connect(&self.owner_url).await
    }

    pub async fn app(&self) -> Session {
        connect(&self.app_url).await
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let url = self.admin_url.clone();
        let name = self.name.clone();
        let cleanup = std::mem::take(&mut self.super_cleanup);
        let owner_url = self.owner_url.clone();
        // A fresh thread and runtime: `Drop` cannot await, and it also runs while a failed test unwinds.
        let outcome = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            rt.block_on(async move {
                if !cleanup.is_empty() {
                    // Cluster-wide state first: the gate is still held, so no other test sees it.
                    let sup = connect(&super_url(&owner_url)).await;
                    for sql in &cleanup {
                        sup.batch_execute(sql)
                            .await
                            .unwrap_or_else(|e| panic!("superuser cleanup `{sql}` failed: {e}"));
                    }
                }
                let admin = connect(&url).await;
                // The owner cannot terminate a session of another role: the `wb_app` backend of
                // the test may still be closing (42501), or a server worker holds the database
                // (55006). Retry until the session is gone, for at most 10 seconds.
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

// ---------------------------------------------------------------------------------------------
// Error and row helpers
// ---------------------------------------------------------------------------------------------

/// Asserts that `result` failed with a database error of SQLSTATE `code`; returns that error.
pub fn expect_db_error<T: Debug>(
    result: Result<T, tokio_postgres::Error>,
    code: &str,
    what: &str,
) -> DbError {
    match result {
        Ok(v) => panic!("{what}: expected SQLSTATE {code}, but it succeeded: {v:?}"),
        Err(e) => match e.as_db_error() {
            Some(db) if db.code().code() == code => db.clone(),
            Some(db) => panic!(
                "{what}: expected SQLSTATE {code}, got {} ({})",
                db.code().code(),
                db.message()
            ),
            None => panic!("{what}: expected SQLSTATE {code}, got a non-database error: {e}"),
        },
    }
}

pub async fn uuid_of(c: &Client, sql: &str, params: &[&(dyn ToSql + Sync)]) -> Uuid {
    c.query_one(sql, params)
        .await
        .unwrap_or_else(|e| panic!("fixture query failed: {e}: {sql}"))
        .get(0)
}

pub async fn text_rows(c: &Client, sql: &str) -> Vec<String> {
    c.query(sql, &[])
        .await
        .unwrap_or_else(|e| panic!("query failed: {e}: {sql}"))
        .iter()
        .map(|r| r.get::<_, String>(0))
        .collect()
}

/// Every row of `table` as JSON text, ordered, to compare before and after an attempted change.
pub async fn snapshot(c: &Client, table: &str) -> Vec<String> {
    text_rows(
        c,
        &format!("SELECT to_jsonb(t)::text FROM {table} t ORDER BY 1"),
    )
    .await
}

// ---------------------------------------------------------------------------------------------
// Fixtures (run as the owner; ids come from gen_random_uuid())
// ---------------------------------------------------------------------------------------------

pub struct Tenancy {
    pub user: Uuid,
    pub org: Uuid,
    pub ws: Uuid,
    pub project: Uuid,
}

pub async fn seed_user(c: &Client, email: &str) -> Uuid {
    uuid_of(
        c,
        "INSERT INTO app_user (id, email, display_name, password_hash)
         VALUES (gen_random_uuid(), $1, 'Test User', 'x') RETURNING id",
        &[&email],
    )
    .await
}

pub async fn seed_org(c: &Client, slug: &str) -> Uuid {
    uuid_of(
        c,
        "INSERT INTO organization (id, slug, name) VALUES (gen_random_uuid(), $1, 'Org') RETURNING id",
        &[&slug],
    )
    .await
}

pub async fn seed_workspace(c: &Client, org: Uuid, slug: &str) -> Uuid {
    uuid_of(
        c,
        "INSERT INTO workspace (id, organization_id, slug, name)
         VALUES (gen_random_uuid(), $1, $2, 'Workspace') RETURNING id",
        &[&org, &slug],
    )
    .await
}

pub async fn seed_project(c: &Client, org: Uuid, ws: Uuid, user: Uuid, slug: &str) -> Uuid {
    uuid_of(
        c,
        "INSERT INTO project (id, organization_id, workspace_id, slug, name, created_by)
         VALUES (gen_random_uuid(), $1, $2, $3, 'Project', $4) RETURNING id",
        &[&org, &ws, &slug, &user],
    )
    .await
}

/// One user, organization, workspace and project.
pub async fn seed_tenancy(c: &Client, tag: &str) -> Tenancy {
    let user = seed_user(c, &format!("{tag}@example.test")).await;
    let org = seed_org(c, tag).await;
    let ws = seed_workspace(c, org, "w1").await;
    let project = seed_project(c, org, ws, user, "p1").await;
    Tenancy {
        user,
        org,
        ws,
        project,
    }
}

pub async fn seed_node(c: &Client, org: Uuid) -> Uuid {
    uuid_of(
        c,
        "INSERT INTO execution_node (id, organization_id, name, kind)
         VALUES (gen_random_uuid(), $1, 'node', 'shared') RETURNING id",
        &[&org],
    )
    .await
}

pub async fn seed_stream(c: &Client, org: Uuid) -> Uuid {
    uuid_of(
        c,
        "INSERT INTO event_stream (stream_id, kind, organization_id)
         VALUES (gen_random_uuid(), 'run', $1) RETURNING stream_id",
        &[&org],
    )
    .await
}

/// Inserts one `platform_event` with the given `seq` and a fresh `event_id`.
pub async fn insert_event(
    c: &Client,
    stream: Uuid,
    seq: i64,
    org: Uuid,
) -> Result<u64, tokio_postgres::Error> {
    c.execute(
        "INSERT INTO platform_event (stream_id, seq, event_id, event_type, schema_version,
             organization_id, source_type, source_id, correlation_id, occurred_at, payload)
         VALUES ($1, $2, gen_random_uuid(), 'EXECUTION_STARTED', 1, $3, 'platform', 'control-plane',
             gen_random_uuid(), now(), '{}'::jsonb)",
        &[&stream, &seq, &org],
    )
    .await
}

pub async fn insert_audit(c: &Client, chain_seq: i64) -> Result<u64, tokio_postgres::Error> {
    c.execute(
        "INSERT INTO audit_record (id, chain_seq, actor_type, action, target_type, outcome, prev_hash, hash)
         VALUES (gen_random_uuid(), $1, 'system', 'test.action', 'test', 'success',
             decode(repeat('00', 32), 'hex'), decode(repeat('11', 32), 'hex'))",
        &[&chain_seq],
    )
    .await
}

pub async fn insert_snapshot(
    c: &Client,
    org: Uuid,
    project: Uuid,
) -> Result<u64, tokio_postgres::Error> {
    c.execute(
        "INSERT INTO execution_policy_snapshot (id, organization_id, project_id, schema_version, content,
             content_sha256, isolation, credential_mode)
         VALUES (gen_random_uuid(), $1, $2, 1, '{}'::jsonb, 'sha', 'process', 'cli-login')",
        &[&org, &project],
    )
    .await
}

/// Inserts one `execution_policy_snapshot` with the given credential mode and returns its id.
pub async fn seed_snapshot(c: &Client, org: Uuid, project: Uuid, mode: &str) -> Uuid {
    uuid_of(
        c,
        "INSERT INTO execution_policy_snapshot (id, organization_id, project_id, schema_version, content,
             content_sha256, isolation, credential_mode)
         VALUES (gen_random_uuid(), $1, $2, 1, '{}'::jsonb, 'sha', 'process', $3) RETURNING id",
        &[&org, &project, &mode],
    )
    .await
}

pub async fn seed_agent_definition(c: &Client, t: &Tenancy, name: &str) -> Uuid {
    uuid_of(
        c,
        "INSERT INTO agent_definition (id, organization_id, name, version, framework_id, prompt_template, created_by)
         VALUES (gen_random_uuid(), $1, $2, 1, 'claude-code', 'prompt', $3) RETURNING id",
        &[&t.org, &name, &t.user],
    )
    .await
}

pub async fn seed_workflow_definition(c: &Client, t: &Tenancy, name: &str) -> Uuid {
    uuid_of(
        c,
        "INSERT INTO workflow_definition (id, organization_id, workspace_id, project_id, name, version,
             spec, spec_sha256, created_by)
         VALUES (gen_random_uuid(), $1, $2, $3, $4, 1, '{}'::jsonb, 'sha', $5) RETURNING id",
        &[&t.org, &t.ws, &t.project, &name, &t.user],
    )
    .await
}

pub struct ExecutionChain {
    pub tenancy: Tenancy,
    pub node: Uuid,
    pub execution: Uuid,
    pub run: Uuid,
    pub task: Uuid,
    pub agent: Uuid,
    pub workflow: Uuid,
}

/// The longest fixture chain: organization, user, workspace, project, agent and workflow
/// definition, run, task, execution and node. `worker_instance` hangs off it.
pub async fn seed_execution_chain(c: &Client, tag: &str) -> ExecutionChain {
    let t = seed_tenancy(c, tag).await;
    let agent = seed_agent_definition(c, &t, "agent").await;
    let wf = seed_workflow_definition(c, &t, "wf").await;
    let run = uuid_of(
        c,
        "INSERT INTO workflow_run (id, organization_id, workspace_id, project_id, workflow_definition_id,
             state, submitted_by, idempotency_key)
         VALUES (gen_random_uuid(), $1, $2, $3, $4, 'created', $5, 'key-1') RETURNING id",
        &[&t.org, &t.ws, &t.project, &wf, &t.user],
    )
    .await;
    let task = uuid_of(
        c,
        "INSERT INTO workflow_task (id, run_id, organization_id, workspace_id, project_id, task_key, state,
             agent_definition_id, idempotent, retry_policy)
         VALUES (gen_random_uuid(), $1, $2, $3, $4, 'task-1', 'pending', $5, true, '{}'::jsonb) RETURNING id",
        &[&run, &t.org, &t.ws, &t.project, &agent],
    )
    .await;
    let execution = uuid_of(
        c,
        "INSERT INTO agent_execution (id, task_id, run_id, organization_id, workspace_id, project_id,
             agent_definition_id, framework_id, state, input)
         VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6, 'claude-code', 'created', '{}'::jsonb) RETURNING id",
        &[&task, &run, &t.org, &t.ws, &t.project, &agent],
    )
    .await;
    let node = seed_node(c, t.org).await;
    ExecutionChain {
        tenancy: t,
        node,
        execution,
        run,
        task,
        agent,
        workflow: wf,
    }
}
