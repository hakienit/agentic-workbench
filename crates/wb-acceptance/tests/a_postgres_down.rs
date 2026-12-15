//! WB-003 part A, Postgres stopped: 3A-05 and 3A-06 (FJ-4).
//!
//! 3A-05: Given the server is running and Postgres is stopped (FJ-4), when `GET /healthz` is
//! called, then it answers 200.
//! 3A-06: Given Postgres reachable with the current schema, or stopped (per case), when
//! `GET /readyz` is called, then it answers 200, or 503 with the failed check named `database` and
//! no error detail (`docs/p0/09` section 9).
//!
//! Two tests prove them, both with one name per pair because the two criteria share one scene:
//!
//! - `t3a05_t3a06_postgres_stopped_on_its_own_cluster` is the test of task Q-03: it runs
//!   `scripts/pg-test-cluster.sh start|stop|destroy` for a second cluster on port 54331 (the
//!   variables `WB_PG_PORT` and `WB_PG_DIR` are set on that child process only), so it never stops
//!   the shared cluster of the other tests. It is the real FJ-4: the Postgres process is gone.
//! - `t3a05_t3a06_database_unreachable_through_a_proxy` needs no second cluster: the server's
//!   `WB_DATABASE_URL` points at a small TCP forwarder in this file, and "stopping Postgres" is
//!   closing the forwarder and every connection through it. The server sees what it sees when
//!   Postgres is gone (connections reset, then refused). It runs on the shared cluster.
//!
//! By hand: `cargo test -p wb-acceptance --test a_postgres_down -- --nocapture`, with the
//! environment of `a_common/mod.rs`. A bare `cargo test -p wb-acceptance` runs this file too.

mod a_common;
mod support;

use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use a_common::*;
use support::db::TestDb;
use support::server::admin_create;
use support::{Response, Server, ServerOpts};

fn status(r: &Response) -> u16 {
    r.status.as_u16()
}

/// Asserts the 503 of 3A-06: the failed check is named `database` and nothing else is said.
fn assert_not_ready(r: &Response) {
    assert_eq!(
        status(r),
        503,
        "/readyz with the database down: {}",
        r.text()
    );
    let (code, field) = error_of(r);
    assert_eq!(code, "service.not_ready");
    assert_eq!(field, None);
    let v = r.json();
    assert_eq!(
        v["error"]["message"],
        "database",
        "the failed check is named `database`: {}",
        r.text()
    );
    let text = r.text().to_lowercase();
    for detail in [
        "refused",
        "reset",
        "connection",
        "postgres",
        "sqlstate",
        "127.0.0.1",
        "54329",
        "54331",
    ] {
        assert!(
            !text.contains(detail),
            "the 503 body gives error detail (`{detail}`): {text}"
        );
    }
}

/// Waits until `/readyz` stops answering 200 (a pooled connection may still be alive for a moment
/// after Postgres goes), then returns that answer.
async fn readyz_when_down(server: &Server) -> Response {
    let c = server.client();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        let r = c.get("/readyz").send().await;
        if status(&r) != 200 {
            return r;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "/readyz still answers 200 20 s after the database went away"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

// ---------------------------------------------------------------------------------------------
// The second cluster (task Q-03): port 54331, a directory of its own
// ---------------------------------------------------------------------------------------------

const PORT: &str = "54331";
const DIR_NAME: &str = "wb-pg-test-54331";

struct Cluster {
    dir: PathBuf,
}

impl Cluster {
    fn new() -> Cluster {
        // The shared cluster of the other tests is `wb-pg-test-54329`. This one is never it.
        let dir = std::env::temp_dir().join(DIR_NAME);
        assert!(
            dir.file_name().is_some_and(|n| n == DIR_NAME) && PORT == "54331",
            "the second cluster must be on port 54331 in {DIR_NAME}"
        );
        Cluster { dir }
    }

    /// `scripts/pg-test-cluster.sh <command>` with both variables set on this child only, so the
    /// script can never fall back to its default (the shared cluster on 54329).
    fn run(&self, command: &str) -> Output {
        assert!(["start", "stop", "destroy", "env"].contains(&command));
        Command::new("bash")
            .arg(repo_file("scripts/pg-test-cluster.sh"))
            .arg(command)
            .env("WB_PG_PORT", PORT)
            .env("WB_PG_DIR", &self.dir)
            .stdin(Stdio::null())
            .output()
            .unwrap_or_else(|e| panic!("cannot run pg-test-cluster.sh {command}: {e}"))
    }

    fn run_ok(&self, command: &str) {
        let out = self.run(command);
        assert!(
            out.status.success(),
            "pg-test-cluster.sh {command} (port {PORT}) failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// `(owner_url, app_url)` from the `env` file the script writes.
    fn urls(&self) -> (String, String) {
        let text = std::fs::read_to_string(self.dir.join("env")).expect("the cluster env file");
        let value = |name: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(&format!("export {name}='")))
                .and_then(|l| l.strip_suffix('\''))
                .unwrap_or_else(|| panic!("{name} is not in the cluster env file"))
                .to_string()
        };
        let urls = (
            value("WB_TEST_OWNER_DATABASE_URL"),
            value("WB_TEST_APP_DATABASE_URL"),
        );
        for url in [&urls.0, &urls.1] {
            support::db::check_local_url("second cluster URL", url)
                .unwrap_or_else(|why| panic!("{why}"));
            assert!(
                url.contains(&format!("127.0.0.1:{PORT}/")),
                "the URL is not for port {PORT}"
            );
        }
        urls
    }
}

impl Drop for Cluster {
    /// Always removes the second cluster, also when the test failed halfway.
    fn drop(&mut self) {
        let _ = self.run("destroy");
    }
}

/// 3A-05 and 3A-06 on a Postgres that is really stopped and started (FJ-4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a05_t3a06_postgres_stopped_on_its_own_cluster() {
    let cluster = Cluster::new();
    cluster.run_ok("start");
    let (owner_url, app_url) = cluster.urls();
    let server = Server::start(ServerOpts::from_urls(&owner_url, &app_url, "wb_pg_54331")).await;
    let c = server.client();
    // 3A-06, case 1: reachable, current schema.
    assert_eq!(
        status(&c.get("/readyz").send().await),
        200,
        "/readyz with Postgres up"
    );

    // Postgres stopped.
    cluster.run_ok("stop");
    let r = readyz_when_down(&server).await;
    assert_not_ready(&r); // 3A-06, case 2
    let r = c.get("/healthz").send().await;
    assert_eq!(
        status(&r),
        200,
        "3A-05: /healthz needs no database: {}",
        r.text()
    );

    // Postgres back: the server becomes ready again without a restart.
    cluster.run_ok("start");
    a_common::poll("/readyz answers 200 again", Duration::from_secs(30), || {
        let c = &c;
        async move { status(&c.get("/readyz").send().await) == 200 }
    })
    .await;
    server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// The proxy stand-in: the shared cluster, an unreachable address
// ---------------------------------------------------------------------------------------------

/// A TCP forwarder. `cut` closes the listener and every connection through it.
struct Proxy {
    port: u16,
    stop: Arc<AtomicBool>,
    conns: Arc<Mutex<Vec<TcpStream>>>,
    accept: Option<std::thread::JoinHandle<()>>,
}

impl Proxy {
    fn start(upstream: SocketAddr) -> Proxy {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free loopback port");
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let conns: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
        let (stop2, conns2) = (Arc::clone(&stop), Arc::clone(&conns));
        let accept = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop2.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(client) = incoming else { continue };
                let Ok(server) = TcpStream::connect(upstream) else {
                    continue;
                };
                {
                    let mut held = conns2.lock().unwrap();
                    held.extend(client.try_clone());
                    held.extend(server.try_clone());
                }
                for (mut from, mut to) in [
                    (client.try_clone().unwrap(), server.try_clone().unwrap()),
                    (server, client),
                ] {
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut from, &mut to);
                        let _ = to.shutdown(Shutdown::Both);
                        let _ = from.shutdown(Shutdown::Both);
                    });
                }
            }
        });
        Proxy {
            port,
            stop,
            conns,
            accept: Some(accept),
        }
    }

    /// Postgres "stops": nothing listens any more and the open connections are closed.
    fn cut(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accept loop so it sees the flag, ends and drops the listener.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.accept.take() {
            let _ = handle.join();
        }
        for conn in self.conns.lock().unwrap().iter() {
            let _ = conn.shutdown(Shutdown::Both);
        }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        if self.accept.is_some() {
            self.cut();
        }
    }
}

/// The app URL of `db` with host and port replaced by the proxy's.
fn through_proxy(db: &TestDb) -> (String, Proxy) {
    let cfg: tokio_postgres::Config = db.app_url.parse().unwrap();
    let host = match cfg.get_hosts().first() {
        Some(tokio_postgres::config::Host::Tcp(h)) => h.clone(),
        _ => panic!("the test database URL needs a TCP host"),
    };
    let port = cfg.get_ports().first().copied().unwrap();
    let upstream = (host.as_str(), port)
        .to_socket_addrs()
        .unwrap()
        .next()
        .expect("the database host resolves");
    let proxy = Proxy::start(upstream);
    let original = format!("@{host}:{port}/");
    assert!(
        db.app_url.contains(&original),
        "unexpected test database URL shape"
    );
    let url = db
        .app_url
        .replacen(&original, &format!("@127.0.0.1:{}/", proxy.port), 1);
    (url, proxy)
}

/// 3A-05 and 3A-06 with the database made unreachable instead of stopped. Same assertions as the
/// test above; the Postgres process itself is not touched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a05_t3a06_database_unreachable_through_a_proxy() {
    let db = TestDb::create().await;
    // An installation admin, made on the direct URL (`admin create` does not go through the proxy).
    migrate_db(&db).await;
    let out = admin_create(&db, ADMIN_EMAIL, ADMIN_PW).await;
    assert!(
        out.status.success(),
        "admin create failed: {}",
        output_text(&out)
    );
    let (app_url, mut proxy) = through_proxy(&db);
    let server = Server::start(ServerOpts::from_urls(&db.owner_url, &app_url, &db.name)).await;
    // Signed in through the proxy while the database is up: the session is a real row.
    let signed = signed_in(&server, ADMIN_EMAIL, ADMIN_PW).await;
    assert_eq!(
        status(&signed.get("/api/v1/me").send().await),
        200,
        "GET /me with a live session and the database up"
    );
    let c = server.client();
    let r = c.get("/readyz").send().await;
    assert_eq!(
        status(&r),
        200,
        "/readyz with the database reachable: {}",
        r.text()
    );

    proxy.cut();
    let r = readyz_when_down(&server).await;
    assert_not_ready(&r);
    let r = c.get("/healthz").send().await;
    assert_eq!(
        status(&r),
        200,
        "3A-05: /healthz needs no database: {}",
        r.text()
    );
    // A route that needs the database fails cleanly: a valid cookie, the session lookup cannot
    // reach the database, so the answer is 500 `internal.error`. It is not 401 (the cookie is
    // valid, so a 401 would log the user out on a database fault) and not 200 (nothing was checked).
    let r = signed.get("/api/v1/me").send().await;
    assert_eq!(
        status(&r),
        500,
        "GET /me with a valid session and the database down: {}",
        r.text()
    );
    assert_eq!(error_of(&r).0, "internal.error");
    let text = r.text().to_lowercase();
    for detail in ["refused", "reset", "postgres", "sqlstate", "127.0.0.1"] {
        assert!(
            !text.contains(detail),
            "the 500 body gives error detail (`{detail}`): {text}"
        );
    }
    server.finish().await;
}
