//! Time limits on database work (WB-009 2.4: 9B-01, 9B-02, 9B-06). The relay of `wb-acceptance`
//! stands in for a database that stops answering.

#[allow(dead_code)]
mod common;
#[allow(dead_code)]
#[path = "../../wb-acceptance/tests/support/relay.rs"]
mod relay;

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::TestDb;
use relay::Relay;
use wb_store::db::{Conn, limits_off};
use wb_store::{Db, StoreError};

/// Counts the `db_check_silent` lines of this thread.
#[derive(Clone, Default)]
struct Silent(Arc<AtomicUsize>);

struct Kind<'a>(&'a AtomicUsize);

impl tracing::field::Visit for Kind<'_> {
    fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "kind" && value == "db_check_silent" {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl tracing::Subscriber for Silent {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut Kind(&self.0));
    }
}

/// `url` with `options=<settings>`, each setting a `name=value`.
fn with_options(url: &str, settings: &[&str]) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    let options: Vec<String> = settings
        .iter()
        .map(|s| format!("-c%20{}", s.replace('=', "%3D")))
        .collect();
    format!("{url}{sep}options={}", options.join("%20"))
}

/// `statement_timeout` and `idle_in_transaction_session_timeout` of the session.
async fn limits(db: &Db) -> (String, String) {
    let row = db
        .client()
        .await
        .expect("connection")
        .query_one(
            "SELECT current_setting('statement_timeout'),
                    current_setting('idle_in_transaction_session_timeout')",
            &[],
        )
        .await
        .expect("settings");
    (row.get(0), row.get(1))
}

async fn take(db: &Db, n: usize) -> (Vec<Conn>, HashSet<i32>) {
    let (mut held, mut pids) = (Vec::new(), HashSet::new());
    for _ in 0..n {
        let conn = db.client().await.expect("connection");
        let row = conn.query_one("SELECT pg_backend_pid()", &[]).await;
        pids.insert(row.expect("pid").get(0));
        held.push(conn);
    }
    (held, pids)
}

/// 9B-01 and 9B-02 in one run, so the 10 s limit is waited for once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_silent_database_costs_one_checkout_limit_and_no_old_connection_comes_back() {
    let t = TestDb::create().await;
    let config: tokio_postgres::Config = t.app_url.parse().expect("app URL");
    let port = config.get_ports()[0];
    let relay = Relay::start(port).await;
    let url = t
        .app_url
        .replacen(&format!(":{port}/"), &format!(":{}/", relay.port()), 1);
    let db = Db::connect(&url, 16).await.expect("connect");
    let (mut held, old) = take(&db, 16).await;
    assert_eq!(old.len(), 16);
    // One stays in use over the silence; 15 are idle.
    let in_use = held.pop();
    drop(held);

    let lines = Silent::default();
    // The second one keeps `tracing` from caching "not wanted" from a thread of another test.
    let _second = tracing::Dispatch::new(Silent::default());
    let _guard = tracing::subscriber::set_default(lines.clone());
    relay.silence();
    let asked = Instant::now();
    let answer = tokio::time::timeout(Duration::from_secs(15), db.client())
        .await
        .expect("one limit, not one per idle connection");
    let waited = asked.elapsed();
    match answer {
        Err(e) => assert_eq!(e, StoreError::Unavailable("pool timeout".into())),
        Ok(_) => panic!("a silent database handed out a connection"),
    }
    assert!(
        (Duration::from_secs(9)..Duration::from_secs(12)).contains(&waited),
        "{waited:?}"
    );

    assert_eq!(
        lines.0.load(Ordering::Relaxed),
        1,
        "one line, not one per connection"
    );

    relay.restore();
    drop(in_use);
    let (held, new) = take(&db, 16).await;
    assert!(new.is_disjoint(&old), "handed out again: {:?}", &new & &old);
    drop(held);
    // Before `TestDb`: the owner cannot end the `wb_app` sessions that still run.
    drop((db, relay));
}

/// A caller may give up on a query that waits for a lock. The next caller must not get the
/// connection behind it. The bound is below `statement_timeout`, which would free it anyway.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_query_does_not_hold_up_the_next_caller() {
    let t = TestDb::create().await;
    let db = Db::connect(&t.app_url, 1).await.expect("connect");
    let owner = t.owner().await;
    owner
        .batch_execute("SELECT pg_advisory_lock(1)")
        .await
        .expect("lock");

    let conn = db.client().await.expect("connection");
    let stuck = conn.query("SELECT pg_advisory_lock(1)", &[]);
    let waited = tokio::time::timeout(Duration::from_millis(500), stuck).await;
    assert!(waited.is_err(), "the query waits for the lock");
    drop(conn);

    tokio::time::timeout(Duration::from_secs(10), db.ping())
        .await
        .expect("not behind the dropped query")
        .expect("ping");
    owner
        .batch_execute("SELECT pg_advisory_unlock(1)")
        .await
        .expect("unlock");
    drop(db);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn serve_connections_have_limits_and_the_url_wins() {
    let t = TestDb::create().await;
    let read = async |url: String| {
        let db = Db::connect(&url, 1).await.expect("connect");
        let off = limits_off(&db.client().await.expect("connection")).await;
        (limits(&db).await, off.expect("limits"))
    };
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());

    assert_eq!(read(t.app_url.clone()).await, (pair("15s", "30s"), vec![]));
    let one = with_options(&t.app_url, &["statement_timeout=200"]);
    assert_eq!(read(one).await, (pair("200ms", "30s"), vec![]));
    let none = with_options(
        &t.app_url,
        &[
            "statement_timeout=0",
            "idle_in_transaction_session_timeout=0",
        ],
    );
    assert_eq!(
        read(none).await,
        (
            pair("0", "0"),
            vec!["statement_timeout", "idle_in_transaction_session_timeout"]
        )
    );
}

/// 9B-06, the break-glass half: the URL cannot set either value of the owner connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_connection_has_no_statement_timeout_whatever_the_url_says() {
    let t = TestDb::create().await;
    let url = with_options(
        &t.owner_url,
        &[
            "statement_timeout=200",
            "idle_in_transaction_session_timeout=0",
        ],
    );
    let db = Db::connect_owner(&url).await.expect("connect");
    assert_eq!(limits(&db).await, ("0".to_owned(), "30s".to_owned()));
    // One connection only: a second caller waits.
    let held = db.client().await.expect("connection");
    let second = tokio::time::timeout(Duration::from_millis(300), db.client()).await;
    assert!(second.is_err(), "a second owner connection");
    drop(held);
    drop(db);
}
