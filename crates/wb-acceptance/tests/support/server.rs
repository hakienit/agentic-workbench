//! Process helpers of the acceptance harness (contract 2.17, task Q-02): migrate, start, restart and
//! stop `wb-server`, run `admin create`, and check at the end of a test that nothing leaked.
//!
//! The harness never builds the binary and never reads `CARGO_BIN_EXE_*`. It runs the file named
//! by `WB_SERVER_BIN`, else `<workspace>/target/wb-acceptance/debug/wb-server`. The child gets an
//! empty environment plus the `WB_*` variables set here, so a variable of the developer's shell
//! (for example a `WB_DATABASE_URL`) can never reach it. The database URLs come from `ServerOpts`.
//!
//! WB-008 contract 2.15: `serve` also gets the node channel configuration (2.1): the gateway URL
//! and the gRPC address on a second free port (`Server::node_port`), a master key file, and the
//! timings heartbeat 1000, lease 3, backoff 4000. A binary without the node channel ignores them.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fs::File;
use std::io::Write;
use std::net::SocketAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use super::client::Client;
use super::db::TestDb;
use super::scan::{self, Seeds};

/// The command that builds the binary the harness runs (D-01 runs it inside `scripts/check.sh`).
pub const BUILD_HINT: &str =
    "cargo build -p wb-server --features failpoints --target-dir target/wb-acceptance";

const STARTUP_TIMEOUT: Duration = Duration::from_secs(20);
const STOP_TIMEOUT: Duration = Duration::from_secs(10);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
/// The limits of 2.17: high enough that no test trips them unless it sets them.
const NO_LIMIT: &str = "1000000";
/// Timings of 2.15: the shortest heartbeat the server accepts, three of them to a lease, and a
/// reconnect ceiling of 4 s, so a test of part B sees a lease end in 3 s.
pub const HEARTBEAT_MS: &str = "1000";
pub const LEASE_HEARTBEATS: &str = "3";
pub const BACKOFF_MAX_MS: &str = "4000";

pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/wb-acceptance has a workspace root")
        .to_path_buf()
}

/// Pure: `WB_SERVER_BIN` when set, else the failpoints build of `scripts/check.sh`.
pub fn resolve_bin(lookup: impl Fn(&str) -> Option<String>, workspace: &Path) -> PathBuf {
    lookup("WB_SERVER_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            workspace
                .join("target")
                .join("wb-acceptance")
                .join("debug")
                .join("wb-server")
        })
}

/// Pure: a missing binary fails the test and names the build command; it is never built here.
pub fn check_bin(path: &Path) -> Result<(), String> {
    if path.is_file() {
        Ok(())
    } else {
        Err(format!(
            "wb-server binary not found at {}: build it with `{BUILD_HINT}`, or set WB_SERVER_BIN",
            path.display()
        ))
    }
}

/// What a test hands to `Server::start`.
pub struct ServerOpts {
    /// `WB_MIGRATION_DATABASE_URL` of `migrate`. Never given to `serve` or `admin create`.
    pub owner_url: String,
    /// `WB_DATABASE_URL` of `serve` and `admin create`.
    pub app_url: String,
    /// Name of the seed list of the test: the name of its database.
    pub seed_key: String,
    /// `WB_PUBLIC_URL`; `None` is `http://127.0.0.1:<port>`.
    pub public_url: Option<String>,
    pub metrics_token: Option<String>,
    pub failpoints: Option<String>,
    /// Extra variables for every command; they win over the defaults (for example the limits).
    pub env: Vec<(String, String)>,
    /// Run `wb-server migrate` once per database before the first start (default true).
    pub migrate: bool,
    /// Run this file instead of the resolved binary (the self-test uses a stand-in).
    pub bin: Option<PathBuf>,
    /// Name for the log directory; `None` is the name of the test thread.
    pub test_name: Option<String>,
    /// Variables removed from the environment of `serve` after every default and `env` entry:
    /// the "missing" cases of 8A-01.
    pub unset: Vec<String>,
    /// Starts of `serve` before `Server::start` gives up: 2, so a lost port race is retried. A test
    /// about whether a start works sets 1 (`one_attempt`), or the retry hides the failure.
    pub attempts: u32,
}

impl ServerOpts {
    pub fn for_db(db: &TestDb) -> ServerOpts {
        ServerOpts::from_urls(&db.owner_url, &db.app_url, &db.name)
    }

    /// For a database that is not a `TestDb` (the second cluster of FJ-4).
    pub fn from_urls(owner_url: &str, app_url: &str, seed_key: &str) -> ServerOpts {
        ServerOpts {
            owner_url: owner_url.to_string(),
            app_url: app_url.to_string(),
            seed_key: seed_key.to_string(),
            public_url: None,
            metrics_token: None,
            failpoints: None,
            env: Vec::new(),
            migrate: true,
            bin: None,
            test_name: None,
            unset: Vec::new(),
            attempts: 2,
        }
    }

    /// The hosted form of 3B-28: `https://wb.test`. The `Client` sends `Host: wb.test` and
    /// `Origin: https://wb.test` over plain HTTP to the loopback port.
    pub fn hosted(mut self) -> ServerOpts {
        self.public_url = Some("https://wb.test".to_string());
        self
    }

    pub fn metrics_token(mut self, token: &str) -> ServerOpts {
        self.metrics_token = Some(token.to_string());
        self
    }

    pub fn failpoints(mut self, names: &str) -> ServerOpts {
        self.failpoints = Some(names.to_string());
        self
    }

    pub fn env(mut self, name: &str, value: &str) -> ServerOpts {
        self.env.push((name.to_string(), value.to_string()));
        self
    }

    pub fn no_migrate(mut self) -> ServerOpts {
        self.migrate = false;
        self
    }

    /// `serve` is started once: a start that fails fails the test (see `attempts`).
    pub fn one_attempt(mut self) -> ServerOpts {
        self.attempts = 1;
        self
    }

    /// `serve` and `admin create` run without this variable, a default of the harness included.
    pub fn unset(mut self, name: &str) -> ServerOpts {
        self.unset.push(name.to_string());
        self
    }
}

/// The master key of the tests of one database: 64 lower-case hex characters, derived from the
/// seed key, so every start on the same database unseals the same CA (2.1, ADR-0026) and a test
/// holds no random state. It protects nothing real: the database is a throwaway one.
pub fn master_key_hex(seed_key: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(format!("wb-acceptance-master-key:{seed_key}").as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Where the key files of the tests live: outside the log and artifact directories the seed scan
/// reads, since the key is a seed of every test.
pub fn key_dir() -> PathBuf {
    workspace_root()
        .join("target")
        .join("wb-acceptance")
        .join("keys")
}

/// Writes `content` to `path` with `mode` (the umask does not apply to a later `chmod`, so the
/// mode is set on the open and again after the write) through a temporary file and a rename, so a
/// server never reads half a key.
pub fn write_key_file(path: &Path, content: &str, mode: u32) {
    let dir = path.parent().expect("a key file has a directory");
    std::fs::create_dir_all(dir).unwrap_or_else(|e| panic!("cannot create {}: {e}", dir.display()));
    let tmp = dir.join(format!(".tmp-{}-{}", std::process::id(), next_id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&tmp)
        .unwrap_or_else(|e| panic!("cannot create {}: {e}", tmp.display()));
    file.write_all(content.as_bytes())
        .unwrap_or_else(|e| panic!("cannot write {}: {e}", tmp.display()));
    drop(file);
    std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(mode))
        .unwrap_or_else(|e| panic!("cannot chmod {}: {e}", tmp.display()));
    std::fs::rename(&tmp, path).unwrap_or_else(|e| panic!("cannot write {}: {e}", path.display()));
}

/// The master key file of a database (mode 0600, no final LF needed: 2.1 allows at most one).
pub fn master_key_file(seed_key: &str) -> PathBuf {
    let path = key_dir().join(format!("{}.key", sanitize(seed_key)));
    write_key_file(&path, &master_key_hex(seed_key), 0o600);
    path
}

/// The environment of `serve` for a given HTTP port. The node port is a second free port and the
/// master key file is the one of the database (`master_key_file`), both made here; use
/// `serve_env_for` to choose them.
pub fn serve_env(opts: &ServerOpts, port: u16, public_url: &str) -> BTreeMap<String, String> {
    let node_port = free_port_not(port);
    serve_env_for(
        opts,
        port,
        node_port,
        &master_key_file(&opts.seed_key),
        public_url,
    )
}

/// Pure: the environment of `serve`. No `WB_MIGRATION_DATABASE_URL` (the server refuses to start
/// when it is set, 3A-01) and no process environment. The node variables of 2.1 and 2.15 come
/// first, then the options, then `unset`.
pub fn serve_env_for(
    opts: &ServerOpts,
    port: u16,
    node_port: u16,
    key_file: &Path,
    public_url: &str,
) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    env.insert("WB_DATABASE_URL".to_string(), opts.app_url.clone());
    env.insert("WB_PUBLIC_URL".to_string(), public_url.to_string());
    env.insert("WB_HTTP_ADDR".to_string(), format!("127.0.0.1:{port}"));
    env.insert("WB_LOGIN_FAIL_LIMIT".to_string(), NO_LIMIT.to_string());
    env.insert("WB_LOGIN_ADDR_PER_MINUTE".to_string(), NO_LIMIT.to_string());
    env.insert("WB_LOG_FORMAT".to_string(), "json".to_string());
    env.insert(
        "WB_NODE_GATEWAY_URL".to_string(),
        format!("https://127.0.0.1:{node_port}"),
    );
    env.insert("WB_GRPC_ADDR".to_string(), format!("127.0.0.1:{node_port}"));
    env.insert(
        "WB_MASTER_KEY_FILE".to_string(),
        key_file.display().to_string(),
    );
    env.insert("WB_HEARTBEAT_MS".to_string(), HEARTBEAT_MS.to_string());
    env.insert(
        "WB_LEASE_HEARTBEATS".to_string(),
        LEASE_HEARTBEATS.to_string(),
    );
    env.insert(
        "WB_RECONNECT_BACKOFF_MAX_MS".to_string(),
        BACKOFF_MAX_MS.to_string(),
    );
    if let Some(token) = &opts.metrics_token {
        env.insert("WB_METRICS_TOKEN".to_string(), token.clone());
    }
    if let Some(names) = &opts.failpoints {
        env.insert("WB_FAILPOINTS".to_string(), names.clone());
    }
    env.extend(opts.env.iter().cloned());
    for name in &opts.unset {
        env.remove(name);
    }
    env
}

/// Pure: the environment of `migrate`: the owner URL only.
pub fn migrate_env(opts: &ServerOpts) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    env.insert(
        "WB_MIGRATION_DATABASE_URL".to_string(),
        opts.owner_url.clone(),
    );
    env.insert("WB_LOG_FORMAT".to_string(), "json".to_string());
    env.extend(opts.env.iter().cloned());
    env
}

/// Pure: the environment of `admin create`: the app URL only.
pub fn admin_env(opts: &ServerOpts) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    env.insert("WB_DATABASE_URL".to_string(), opts.app_url.clone());
    env.insert("WB_LOG_FORMAT".to_string(), "json".to_string());
    env.extend(opts.env.iter().cloned());
    for name in &opts.unset {
        env.remove(name);
    }
    env
}

/// A directory name from a test name: `a-z`, `A-Z`, `0-9`, `_` and `-` stay, the rest is `_`.
pub fn sanitize(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() {
        "unnamed".to_string()
    } else {
        clean
    }
}

fn test_name(opts: &ServerOpts) -> String {
    let thread = std::thread::current().name().map(str::to_string);
    let name = opts.test_name.clone().or(thread).filter(|n| n != "main");
    sanitize(&name.unwrap_or_else(|| format!("unnamed-{}", std::process::id())))
}

/// The log and artifact directories of a test, emptied the first time this process uses them.
fn prepare_dirs(test: &str) -> (PathBuf, PathBuf) {
    static CLEANED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let base = workspace_root().join("target").join("wb-acceptance");
    let logs = base.join("logs").join(test);
    let artifacts = base.join("artifacts").join(test);
    if CLEANED.lock().unwrap().insert(test.to_string()) {
        for dir in [&logs, &artifacts] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
    for dir in [&logs, &artifacts] {
        std::fs::create_dir_all(dir)
            .unwrap_or_else(|e| panic!("cannot create {}: {e}", dir.display()));
    }
    (logs, artifacts)
}

fn next_id() -> u32 {
    static N: AtomicU32 = AtomicU32::new(0);
    N.fetch_add(1, Ordering::SeqCst)
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free loopback port");
    listener.local_addr().expect("local address").port()
}

/// A free loopback port other than `taken` (two calls of `free_port` may answer the same port).
fn free_port_not(taken: u16) -> u16 {
    loop {
        let port = free_port();
        if port != taken {
            return port;
        }
    }
}

fn require_bin(opts: &ServerOpts) -> PathBuf {
    let path = opts
        .bin
        .clone()
        .unwrap_or_else(|| resolve_bin(|k| std::env::var(k).ok(), &workspace_root()));
    check_bin(&path).unwrap_or_else(|why| panic!("{why}"));
    path
}

/// The seed list of the test, with what the options already hold: the database passwords and the
/// metrics token (3C-06).
fn seeds_of(opts: &ServerOpts) -> Seeds {
    let seeds = scan::seeds_for(&opts.seed_key);
    for (label, url) in [
        ("owner database password", &opts.owner_url),
        ("app database password", &opts.app_url),
    ] {
        if let Ok(config) = url.parse::<tokio_postgres::Config>()
            && let Some(password) = config
                .get_password()
                .and_then(|p| std::str::from_utf8(p).ok())
        {
            seeds.add_if_scannable(label, password);
        }
    }
    if let Some(token) = &opts.metrics_token {
        seeds.add("metrics token", token);
    }
    // The key of the database: it must never reach a log, a dump or an artifact.
    seeds.add("master key", &master_key_hex(&opts.seed_key));
    seeds
}

fn create_log(path: &Path) -> File {
    File::create(path).unwrap_or_else(|e| panic!("cannot create {}: {e}", path.display()))
}

/// Waits for `child` to end. At the deadline it kills the child and fails, so a hung command
/// ends the test instead of the run. A bounded poll on `try_wait`, no thread that could outlive it.
pub async fn wait_or_kill(
    what: &str,
    child: &mut Child,
    timeout: Duration,
) -> Result<ExitStatus, String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| format!("{what}: {e}"))? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "{what} did not end within {} s (killed)",
                timeout.as_secs()
            ));
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// `wb-server migrate` once per database and process; a failure fails the test.
async fn migrate_once(bin: &Path, opts: &ServerOpts, log_dir: &Path) {
    static DONE: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    if DONE.lock().unwrap().contains(&opts.owner_url) {
        return;
    }
    let log = log_dir.join(format!("migrate-{}.log", next_id()));
    let mut cmd = Command::new(bin);
    let out = create_log(&log);
    cmd.arg("migrate")
        .env_clear()
        .envs(migrate_env(opts))
        .stdin(Stdio::null())
        .stderr(out.try_clone().expect("clone log handle"))
        .stdout(out);
    let mut child = cmd
        .spawn()
        .unwrap_or_else(|e| panic!("cannot run {}: {e}", bin.display()));
    match wait_or_kill("wb-server migrate", &mut child, COMMAND_TIMEOUT).await {
        Ok(status) if status.success() => {
            DONE.lock().unwrap().insert(opts.owner_url.clone());
        }
        Ok(status) => panic!("wb-server migrate failed ({status}); see {}", log.display()),
        Err(why) => panic!("{why}; see {}", log.display()),
    }
}

pub struct Server {
    bin: PathBuf,
    env: BTreeMap<String, String>,
    port: u16,
    node_port: u16,
    public_url: String,
    owner_url: String,
    child: Option<Child>,
    last_exit: Option<ExitStatus>,
    log_dir: PathBuf,
    artifact_dir: PathBuf,
    seeds: Seeds,
    finished: bool,
}

impl Server {
    /// Migrates (once per database), starts `wb-server serve` on a free loopback port and waits
    /// for `GET /healthz` to answer 200. A start that fails (a lost port race, or any other exit
    /// before the server answers) is tried once more on a new port, then fails the test.
    ///
    /// Declare the `TestDb` before the `Server`: the server then drops first, and `finish()` runs
    /// before the database goes (the scan of 3C-06 needs it).
    pub async fn start(opts: ServerOpts) -> Server {
        let bin = require_bin(&opts);
        let test = test_name(&opts);
        let (log_dir, artifact_dir) = prepare_dirs(&test);
        let seeds = seeds_of(&opts);
        if opts.migrate {
            migrate_once(&bin, &opts, &log_dir).await;
        }
        let mut last = String::new();
        for _ in 0..opts.attempts {
            let port = free_port();
            let node_port = free_port_not(port);
            let public_url = opts
                .public_url
                .clone()
                .unwrap_or_else(|| format!("http://127.0.0.1:{port}"));
            let mut server = Server {
                bin: bin.clone(),
                env: serve_env_for(
                    &opts,
                    port,
                    node_port,
                    &master_key_file(&opts.seed_key),
                    &public_url,
                ),
                port,
                node_port,
                public_url,
                owner_url: opts.owner_url.clone(),
                child: None,
                last_exit: None,
                log_dir: log_dir.clone(),
                artifact_dir: artifact_dir.clone(),
                seeds: seeds.clone(),
                finished: false,
            };
            match server.spawn().await {
                Ok(()) => return server,
                Err(why) => {
                    last = why;
                    server.finished = true; // a server that never ran owes no scan
                }
            }
        }
        panic!("wb-server serve did not start: {last}");
    }

    async fn spawn(&mut self) -> Result<(), String> {
        let n = next_id();
        let stdout = self.log_dir.join(format!("server-{n}.stdout.log"));
        let stderr = self.log_dir.join(format!("server-{n}.stderr.log"));
        let child = Command::new(&self.bin)
            .arg("serve")
            .env_clear()
            .envs(&self.env)
            .stdin(Stdio::null())
            .stdout(create_log(&stdout))
            .stderr(create_log(&stderr))
            .spawn()
            .map_err(|e| format!("cannot run {}: {e}", self.bin.display()))?;
        self.child = Some(child);
        match self.wait_healthy().await {
            Ok(()) => Ok(()),
            Err(why) => {
                self.kill_child();
                Err(format!("{why}; logs in {}", self.log_dir.display()))
            }
        }
    }

    /// Bounded readiness poll: ends at once when the child has exited.
    async fn wait_healthy(&mut self) -> Result<(), String> {
        let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
        // The server accepts `127.0.0.1:<port>` as a Host in every form, the hosted one included.
        let probe = Client::new(addr, &format!("http://{addr}"), Seeds::new());
        let deadline = Instant::now() + STARTUP_TIMEOUT;
        let mut last: String;
        loop {
            if let Some(status) = self.exited() {
                return Err(format!(
                    "serve exited with {status} before /healthz answered"
                ));
            }
            match probe.get("/healthz").try_send().await {
                Ok(r) if r.status.as_u16() == 200 => {
                    return match self.exited() {
                        None => Ok(()),
                        Some(status) => Err(format!(
                            "serve exited with {status}; the answer came from another process on the port"
                        )),
                    };
                }
                Ok(r) => last = format!("/healthz answered {}", r.status.as_u16()),
                Err(why) => last = why,
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "/healthz did not answer 200 within {} s (last: {last})",
                    STARTUP_TIMEOUT.as_secs()
                ));
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// `Some(status)` and forgets the child when it has exited.
    fn exited(&mut self) -> Option<ExitStatus> {
        let status = self.child.as_mut()?.try_wait().ok().flatten()?;
        self.child = None;
        self.last_exit = Some(status);
        Some(status)
    }

    fn kill_child(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            self.last_exit = child.wait().ok();
        }
    }

    /// SIGTERM, then wait for the exit (10 s; then SIGKILL and fail). Returns the exit status: the
    /// drain of 2.10 exits 0. Stopping a stopped server returns the status of its last run.
    pub async fn stop(&mut self) -> ExitStatus {
        let Some(mut child) = self.child.take() else {
            return self.last_exit.expect("Server::stop: the server never ran");
        };
        // No `unsafe` and no new crate: the `kill` command sends the signal.
        let _ = Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status();
        match wait_or_kill("wb-server after SIGTERM", &mut child, STOP_TIMEOUT).await {
            Ok(status) => {
                self.last_exit = Some(status);
                status
            }
            Err(why) => panic!("{why}"),
        }
    }

    /// Stop, then start again on the same port and database (FJ-3).
    pub async fn restart(&mut self) {
        self.stop().await;
        self.start_again().await;
    }

    /// Changes one variable of `serve` for its next start.
    pub fn set_env(&mut self, name: &str, value: &str) {
        self.env.insert(name.to_string(), value.to_string());
    }

    /// Starts a stopped server again on the same ports and database.
    pub async fn start_again(&mut self) {
        self.spawn()
            .await
            .unwrap_or_else(|why| panic!("restart failed: {why}"));
    }

    /// A client for this server; it fills the seed list of the test with every cookie it receives.
    pub fn client(&self) -> Client {
        Client::new(
            SocketAddr::from(([127, 0, 0, 1], self.port)),
            &self.public_url,
            self.seeds.clone(),
        )
    }

    /// Registers a secret the test chose (a password, a token) for the scan of 3C-06.
    pub fn seed(&self, label: &str, value: &str) {
        self.seeds.add(label, value);
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The port of `WB_GRPC_ADDR` and of `WB_NODE_GATEWAY_URL` (2.15): the node channel listens
    /// here from part A on. It stays the same over `restart`.
    pub fn node_port(&self) -> u16 {
        self.node_port
    }

    pub fn public_url(&self) -> &str {
        &self.public_url
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    pub fn log_dir(&self) -> &Path {
        &self.log_dir
    }

    /// The end of every test. Stops the server, then runs `check_run` over the log directory, the
    /// test database and the artifact directory (3A-32, 3C-06). All problems are listed in one
    /// panic; a seed is named by its label, a place by file and line or by table.
    pub async fn finish(mut self) {
        if self.child.is_some() {
            self.stop().await;
        }
        let problems = check_run(
            &self.log_dir,
            &self.artifact_dir,
            &self.owner_url,
            &self.seeds,
        )
        .await;
        self.finished = true;
        assert!(
            problems.is_empty(),
            "finish found problems:\n{}",
            problems.join("\n")
        );
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.kill_child();
        if !self.finished && !std::thread::panicking() {
            panic!(
                "Server dropped without `finish().await`: call it at the end of every test (3A-32, 3C-06)"
            );
        }
    }
}

/// The checks at the end of a run. Every stdout line of `server-*` and `once-*` files must be the
/// JSON object of 2.16 (3A-32). No seed may be in any file of the log directory, in a
/// `pg_dump --data-only` of the database, or in the artifact directory (3C-06). Returns the
/// problems, none when the run is clean.
async fn check_run(
    log_dir: &Path,
    artifact_dir: &Path,
    owner_url: &str,
    seeds: &Seeds,
) -> Vec<String> {
    let mut problems: Vec<String> = Vec::new();

    let mut files: Vec<PathBuf> = std::fs::read_dir(log_dir)
        .map(|dir| dir.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    files.sort();
    for path in files {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let is_stdout = name.ends_with(".stdout.log");
        if is_stdout && (name.starts_with("server-") || name.starts_with("once-")) {
            let data = std::fs::read(&path).unwrap_or_default();
            if let Err(why) = scan::check_json_lines(&data) {
                problems.push(format!("3A-32: {name}: {why}"));
            }
        }
    }

    match scan::scan_dir(log_dir, seeds) {
        Ok(found) => problems.extend(found.iter().map(|f| format!("3C-06: log {f}"))),
        Err(why) => problems.push(format!("3C-06: {why}")),
    }
    match scan::pg_dump_data(owner_url).await {
        Ok(dump) => problems.extend(
            scan::scan_dump(&dump, seeds)
                .iter()
                .map(|f| format!("3C-06: database {f}")),
        ),
        Err(why) => problems.push(format!("3C-06: {why}")),
    }
    match scan::scan_dir(artifact_dir, seeds) {
        Ok(found) => problems.extend(found.iter().map(|f| format!("3C-06: artifact {f}"))),
        Err(why) => problems.push(format!("3C-06: {why}")),
    }
    problems
}

/// The end of a test that runs commands but starts no `Server` (`serve_once`, `admin_create`):
/// the same checks as `Server::finish`, over the directories of this test.
pub async fn finish_commands(opts: &ServerOpts) {
    let (log_dir, artifact_dir) = prepare_dirs(&test_name(opts));
    let problems = check_run(&log_dir, &artifact_dir, &opts.owner_url, &seeds_of(opts)).await;
    assert!(
        problems.is_empty(),
        "finish_commands found problems:\n{}",
        problems.join("\n")
    );
}

/// Runs `wb-server serve` to its end, for a start that must refuse (3A-01 to 3A-03). Output goes
/// to the log directory too, so the checks of `finish_commands` cover it. A server still running
/// after 20 s is killed and fails the test.
pub async fn serve_once(opts: &ServerOpts) -> Output {
    let bin = require_bin(opts);
    let (log_dir, _) = prepare_dirs(&test_name(opts));
    seeds_of(opts);
    if opts.migrate {
        migrate_once(&bin, opts, &log_dir).await;
    }
    let n = next_id();
    let stdout = log_dir.join(format!("once-{n}.stdout.log"));
    let stderr = log_dir.join(format!("once-{n}.stderr.log"));
    let public_url = opts
        .public_url
        .clone()
        .unwrap_or_else(|| "http://127.0.0.1:8080".to_string());
    let mut child = Command::new(&bin)
        .arg("serve")
        .env_clear()
        .envs(serve_env(opts, free_port(), &public_url))
        .stdin(Stdio::null())
        .stdout(create_log(&stdout))
        .stderr(create_log(&stderr))
        .spawn()
        .unwrap_or_else(|e| panic!("cannot run {}: {e}", bin.display()));
    let status = wait_or_kill("wb-server serve", &mut child, STARTUP_TIMEOUT)
        .await
        .unwrap_or_else(|why| panic!("{why}; see {}", stdout.display()));
    Output {
        status,
        stdout: std::fs::read(&stdout).unwrap_or_default(),
        stderr: std::fs::read(&stderr).unwrap_or_default(),
    }
}

/// `wb-server admin create --email <email> --display-name "Test Admin"` with `password_line` on
/// stdin (never an argument). Needs no running server. The password is a seed of the test, and
/// the output is written to the log directory, so `finish` and `finish_commands` scan both.
pub async fn admin_create(db: &TestDb, email: &str, password_line: &str) -> Output {
    admin_create_with(&ServerOpts::for_db(db), email, password_line).await
}

pub async fn admin_create_with(opts: &ServerOpts, email: &str, password_line: &str) -> Output {
    let bin = require_bin(opts);
    let (log_dir, _) = prepare_dirs(&test_name(opts));
    let seeds = seeds_of(opts);
    let password = password_line.trim_end_matches('\n');
    seeds.add_if_scannable("admin password", password);

    let n = next_id();
    let stdout = log_dir.join(format!("admin-{n}.stdout.log"));
    let stderr = log_dir.join(format!("admin-{n}.stderr.log"));
    let mut child = Command::new(&bin)
        .args([
            "admin",
            "create",
            "--email",
            email,
            "--display-name",
            "Test Admin",
        ])
        .env_clear()
        .envs(admin_env(opts))
        .stdin(Stdio::piped())
        .stdout(create_log(&stdout))
        .stderr(create_log(&stderr))
        .spawn()
        .unwrap_or_else(|e| panic!("cannot run {}: {e}", bin.display()));
    // A line is far below the pipe buffer, so this write never blocks. The child may exit before
    // it reads (a refusal): its output tells the story, not EPIPE. Dropping the handle ends stdin.
    let _ = child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(format!("{password}\n").as_bytes());
    let status = wait_or_kill("wb-server admin create", &mut child, COMMAND_TIMEOUT)
        .await
        .unwrap_or_else(|why| panic!("{why}; see {}", stdout.display()));
    Output {
        status,
        stdout: std::fs::read(&stdout).unwrap_or_default(),
        stderr: std::fs::read(&stderr).unwrap_or_default(),
    }
}
