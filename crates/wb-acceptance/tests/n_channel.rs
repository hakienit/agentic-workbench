//! WB-008 part B, stay connected (task B-03): 8B-01 to 8B-18 and the two conditions of the design
//! review (`node_...`), against the real `wb-server serve` and the real `wb-daemon run`. A test
//! that must send what the daemon never sends speaks `Connect` itself (`nc::Session`). How to run:
//! see `n_common/mod.rs`.
//!
//! The servers run with the timings of the harness (heartbeat 1 s, lease 3 s, backoff ceiling 4 s)
//! unless a test sets others.

mod a_common;
mod b_common;
mod n_common;
mod support;

use std::io::Write as _;
use std::net::{Ipv4Addr, TcpListener};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::time::{Duration, Instant};

use b_common::*;
use n_common::*;
use serde_json::json;
use support::daemon::{Daemon, Running};
use support::node_client::{self as nc, ClientId, Leaf, Session, TestCa, TlsClient};
use support::relay::{Direction, Relay};
use support::{Server, ServerOpts};
use tonic::{Code, Status};
use wb_proto::pb;
use wb_proto::pb::daemon_message::Body;
use wb_proto::pb::node_gateway_client::NodeGatewayClient;

/// Longest wait for a change that needs a few heartbeats; a slow runner is inside it.
const SOON: Duration = Duration::from_secs(60);

/// A path no method has: it passes the certificate layer and reaches no database.
const GONE: &str = "/workbench.node.v1.NodeGateway/Gone";

/// The version of the workspace, which the daemon and the server report.
const VERSION: &str = env!("CARGO_PKG_VERSION");

// ---- the node in the database ----

async fn one(w: &World, sql: &str) -> String {
    let mut rows = texts(&w.owner, sql).await;
    assert_eq!(rows.len(), 1, "one row expected: {sql}");
    rows.pop().unwrap()
}

async fn holds(w: &World, sql: &str) -> bool {
    one(w, &format!("SELECT ({sql})::text")).await == "true"
}

async fn status_of(w: &World, node: &str) -> String {
    one(
        w,
        &format!("SELECT status FROM execution_node WHERE id = '{node}'"),
    )
    .await
}

async fn wait_status(w: &World, node: &str, wanted: &str) {
    poll(&format!("the node to be {wanted}"), SOON, || async {
        status_of(w, node).await == wanted
    })
    .await;
}

/// The last heartbeat, as text; empty before the first one.
async fn beat(w: &World, node: &str) -> String {
    one(
        w,
        &format!(
            "SELECT coalesce(last_heartbeat_at::text, '') FROM execution_node WHERE id = '{node}'"
        ),
    )
    .await
}

/// Waits until the last heartbeat moves past `since`, and returns the new one.
async fn next_beat(w: &World, node: &str, since: &str) -> String {
    let sql = format!(
        "SELECT count(*) FROM execution_node WHERE id = '{node}' \
         AND last_heartbeat_at > coalesce(nullif('{since}', '')::timestamptz, '-infinity')"
    );
    poll("a heartbeat", SOON, || async { w.count(&sql).await == 1 }).await;
    beat(w, node).await
}

/// `NODE_AVAILABLE` and `NODE_UNAVAILABLE` of the node, oldest first, each with its reason.
async fn node_events(w: &World, node: &str) -> Vec<String> {
    texts(
        &w.owner,
        &format!(
            "SELECT trim(event_type || ' ' || coalesce(payload->>'reason', '')) FROM platform_event \
             WHERE node_id = '{node}' AND event_type IN ('NODE_AVAILABLE', 'NODE_UNAVAILABLE') \
             ORDER BY seq"
        ),
    )
    .await
}

/// The stored capability set, `key=value` in the order of the keys; the value as JSON text.
async fn capabilities(w: &World, node: &str) -> Vec<String> {
    texts(
        &w.owner,
        &format!(
            "SELECT key || '=' || (value::text) FROM node_capability WHERE node_id = '{node}' \
             ORDER BY key COLLATE \"C\""
        ),
    )
    .await
}

/// Waits until the clock of the database is `seconds` past now: the time the sweeper needs to
/// find what it would find.
async fn database_seconds(w: &World, seconds: u32) {
    let end = one(
        w,
        &format!("SELECT (clock_timestamp() + interval '{seconds} seconds')::text"),
    )
    .await;
    let sql = format!("clock_timestamp() > '{end}'");
    poll("the database clock", SOON, || async {
        holds(w, &sql).await
    })
    .await;
}

// ---- a real daemon ----

struct Connected {
    d: Daemon,
    running: Running,
    id: String,
}

/// The `Welcome`s the daemon has logged.
fn welcomes(running: &Running) -> usize {
    running
        .log()
        .matches("connected to the control plane")
        .count()
}

/// Waits for the `times`th `Welcome`. A heartbeat time in the database is not enough: `Hello`
/// sets it before the daemon has its `Welcome`, and with it the timings of the server.
async fn connected(running: &Running, times: usize) {
    poll("the daemon to be connected", SOON, || async {
        welcomes(running) >= times
    })
    .await;
}

/// An enrolled daemon that runs, is connected and has a heartbeat time.
async fn running_daemon(w: &World, org: &str, kind: &str, vars: &[(&str, &str)]) -> Connected {
    let token = mint(w, &w.admin, kind, org).await;
    let (d, id) = enrolled_daemon(w, &token).await;
    let running = d.run(vars);
    connected(&running, 1).await;
    next_beat(w, &id, "").await;
    Connected { d, running, id }
}

// ---- a daemon of the test ----

struct Machine {
    id: String,
    ca: String,
    identity: ClientId,
}

impl Machine {
    async fn enrolled(w: &World, org: &str, kind: &str) -> Machine {
        let token = mint(w, &w.admin, kind, org).await;
        let (id, identity) = enroll_raw(w, &token, "machine").await;
        Machine {
            id,
            ca: ca_pem(w).await,
            identity,
        }
    }

    async fn channel(&self, w: &World) -> tonic::transport::Channel {
        nc::channel(w.server.node_port(), &self.ca, Some(&self.identity))
            .await
            .expect("an issued certificate")
    }

    /// A new connection, `Connect` with `hello`, and the `Welcome`.
    async fn session(&self, w: &World, hello: Body) -> (Session, pb::Welcome) {
        let mut session = Session::open(&self.channel(w).await, vec![hello])
            .await
            .unwrap_or_else(|s| panic!("Connect refused: {:?} {}", s.code(), s.message()));
        let welcome = welcome(&mut session).await;
        (session, welcome)
    }
}

async fn welcome(session: &mut Session) -> pb::Welcome {
    match session.next().await {
        Ok(Some(pb::ControlMessage {
            body: Some(pb::control_message::Body::Welcome(w)),
        })) => w,
        Ok(other) => panic!("a Welcome was expected, got {other:?}"),
        Err(s) => panic!("a Welcome was expected: {:?} {}", s.code(), s.message()),
    }
}

/// The refusal that ends a stream.
async fn final_status(session: &mut Session) -> (Code, String) {
    match session.next().await {
        Err(s) => (s.code(), s.message().to_string()),
        Ok(other) => panic!("a refusal was expected, got {other:?}"),
    }
}

fn protocol_violation() -> (Code, String) {
    (Code::InvalidArgument, "protocol_violation".to_string())
}

/// A capability with a JSON string value.
fn capability(key: &str, value: &str) -> pb::Capability {
    pb::Capability {
        key: key.to_string(),
        value: Some(serde_json::from_value(json!(value)).expect("a JSON value")),
    }
}

fn hello(capabilities: Vec<pb::Capability>) -> Body {
    Body::Hello(pb::Hello {
        protocol_version: 1,
        binary_version: VERSION.to_string(),
        boot_id: uuid::Uuid::now_v7().to_string(),
        capabilities,
        capacity: Some(pb::Capacity {
            max_workers: 1,
            ..Default::default()
        }),
        ..Default::default()
    })
}

fn heartbeat() -> Body {
    Body::Heartbeat(pb::Heartbeat {
        capacity: Some(pb::Capacity {
            max_workers: 1,
            ..Default::default()
        }),
        ..Default::default()
    })
}

fn report(capabilities: Vec<pb::Capability>) -> Body {
    Body::CapabilityReport(pb::CapabilityReport { capabilities })
}

// ---- a relay between ----

/// A world whose gateway URL names a relay, so every daemon of it goes through the relay.
async fn relayed_world(extra: &[(&str, &str)]) -> (World, Relay) {
    // A port that was free a moment ago; the relay needs it before the server starts.
    let grpc = TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("a free port")
        .port();
    let relay = Relay::start(grpc).await;
    let url = format!("https://127.0.0.1:{}", relay.port());
    let w = b_common::world_with(|o| {
        extra.iter().fold(
            o.env("WB_GRPC_ADDR", &format!("127.0.0.1:{grpc}"))
                .env("WB_NODE_GATEWAY_URL", &url),
            |o: ServerOpts, (name, value)| o.env(name, value),
        )
    })
    .await;
    (w, relay)
}

async fn attempts_past(relay: &Relay, count: usize) {
    poll("a new connection attempt", SOON, || async {
        relay.connections().len() > count
    })
    .await;
}

// ---- 8B-01 to 8B-05: what the control plane learns ----

/// 8B-01: `run` of an enrolled personal node shows it `online` with its version, system and
/// capacity; `status` says whether a process runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b01_a_running_daemon_shows_the_node_online() {
    let w = b_common::world().await;
    let org = org(&w, "b01").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (d, id) = enrolled_daemon(&w, &token).await;
    // What `enroll` stored is cleared, so what shows later comes from `run`. OS and architecture
    // of the row are those of `Enroll` (2.12); `run` reports them as capabilities.
    let clear = format!(
        "UPDATE execution_node SET daemon_version = NULL, capacity_total = 0, capacity_used = 7 \
         WHERE id = '{id}'"
    );
    assert_eq!(w.owner.execute(clear.as_str(), &[]).await.ok(), Some(1));
    let mut running = d.run(&[]);
    connected(&running, 1).await;
    wait_status(&w, &id, "online").await;
    let r = get(&w.admin, &format!("{API}/nodes/{id}")).await;
    assert_eq!(status(&r), 200, "{}", r.text());
    let dto = r.json();
    assert_eq!(dto["status"], "online");
    assert_eq!(dto["daemonVersion"], VERSION);
    assert_eq!(dto["os"], std::env::consts::OS);
    assert_eq!(dto["arch"], std::env::consts::ARCH);
    assert_eq!(dto["capacityTotal"], 1);
    assert_eq!(dto["capacityUsed"], 0);
    assert!(dto["lastHeartbeatAt"].is_string(), "{dto}");
    let reported = capabilities(&w, &id).await;
    for entry in [
        format!("host/os=\"{}\"", std::env::consts::OS),
        format!("host/arch=\"{}\"", std::env::consts::ARCH),
    ] {
        assert!(reported.contains(&entry), "{reported:?}");
    }
    assert_eq!(field(&d.status().await, "process"), "running");
    running.kill().await;
    assert_eq!(field(&d.status().await, "process"), "not running");
    w.server.finish().await;
}

/// 8B-02: a `pending` shared node whose daemon connects and heartbeats stays `pending`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b02_a_pending_shared_node_stays_pending_when_its_daemon_connects() {
    let w = b_common::world().await;
    let org = org(&w, "b02").await;
    let mut node = running_daemon(&w, &org, "shared", &[]).await;
    let first = beat(&w, &node.id).await;
    let second = next_beat(&w, &node.id, &first).await;
    next_beat(&w, &node.id, &second).await;
    assert_eq!(status_of(&w, &node.id).await, "pending");
    assert_eq!(node_events(&w, &node.id).await, Vec::<String>::new());
    node.running.kill().await;
    w.server.finish().await;
}

/// 8B-03: the daemon has no sandbox and no adapter yet: it reports its version, system and
/// architecture, and no isolation profile and no agent framework.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b03_the_daemon_claims_no_isolation_and_no_framework() {
    let w = b_common::world().await;
    let org = org(&w, "b03").await;
    let mut node = running_daemon(&w, &org, "personal", &[]).await;
    assert_eq!(
        capabilities(&w, &node.id).await,
        [
            format!("daemon/version=\"{VERSION}\""),
            format!("host/arch=\"{}\"", std::env::consts::ARCH),
            format!("host/os=\"{}\"", std::env::consts::OS),
        ]
    );
    node.running.kill().await;
    w.server.finish().await;
}

/// 8B-04: a new report replaces the stored set completely.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b04_a_capability_report_replaces_the_whole_set() {
    let w = b_common::world().await;
    let org = org(&w, "b04").await;
    let machine = Machine::enrolled(&w, &org, "personal").await;
    let old = vec![capability("test/a", "1"), capability("test/b", "2")];
    let (session, _) = machine.session(&w, hello(old)).await;
    assert_eq!(
        capabilities(&w, &machine.id).await,
        ["test/a=\"1\"", "test/b=\"2\""]
    );
    assert!(session.send(report(vec![capability("test/c", "3")])).await);
    poll("the new set", SOON, || async {
        capabilities(&w, &machine.id).await == ["test/c=\"3\""]
    })
    .await;
    drop(session);
    w.server.finish().await;
}

/// 8B-05: a heartbeat advances the last-heartbeat time and stores no event.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b05_a_heartbeat_moves_the_time_and_stores_no_event() {
    let w = b_common::world().await;
    let org = org(&w, "b05").await;
    let mut node = running_daemon(&w, &org, "personal", &[]).await;
    let events = format!(
        "SELECT count(*) FROM platform_event WHERE node_id = '{}'",
        node.id
    );
    let before = w.count(&events).await;
    let mut last = beat(&w, &node.id).await;
    for _ in 0..3 {
        last = next_beat(&w, &node.id, &last).await;
    }
    assert_eq!(
        w.count(&events).await,
        before,
        "a heartbeat stored an event"
    );
    node.running.kill().await;
    w.server.finish().await;
}

// ---- 8B-06 to 8B-10, 8B-14: losing and finding the node ----

/// Heartbeats of 2 s and a lease of three of them: a runner that stalls for a few seconds adds
/// no event to the exact lists of 8B-06, 8B-07 and 8B-10.
async fn slow_beat_world() -> World {
    b_common::world_with(|o| o.env("WB_HEARTBEAT_MS", "2000")).await
}

/// A daemon that is killed once its node is `online`, and the node after its lease.
async fn killed_until_unreachable(w: &World, org: &str) -> Connected {
    let mut node = running_daemon(w, org, "personal", &[]).await;
    wait_status(w, &node.id, "online").await;
    node.running.kill().await;
    wait_status(w, &node.id, "unreachable").await;
    node
}

/// 8B-06: after three missed heartbeats the node is `unreachable`, and one `NODE_UNAVAILABLE` is
/// stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b06_three_missed_heartbeats_make_the_node_unreachable_once() {
    let w = slow_beat_world().await;
    let org = org(&w, "b06").await;
    let node = killed_until_unreachable(&w, &org).await;
    let after_the_lease = format!(
        "SELECT e.occurred_at - n.last_heartbeat_at >= interval '6 seconds' \
         FROM platform_event e JOIN execution_node n ON n.id = e.node_id \
         WHERE n.id = '{}' AND e.event_type = 'NODE_UNAVAILABLE'",
        node.id
    );
    assert!(holds(&w, &after_the_lease).await, "before three heartbeats");
    // Two more sweeps at least: still the one event.
    database_seconds(&w, 5).await;
    assert_eq!(
        node_events(&w, &node.id).await,
        ["NODE_UNAVAILABLE missed_heartbeats"]
    );
    assert_eq!(status_of(&w, &node.id).await, "unreachable");
    w.server.finish().await;
}

/// 8B-07: an `unreachable` node whose daemon comes back is `online`, and one `NODE_AVAILABLE` is
/// stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b07_a_node_that_reconnects_is_online_with_one_event() {
    let w = slow_beat_world().await;
    let org = org(&w, "b07").await;
    let node = killed_until_unreachable(&w, &org).await;
    let mut again = node.d.run(&[]);
    connected(&again, 1).await;
    wait_status(&w, &node.id, "online").await;
    let first = beat(&w, &node.id).await;
    let second = next_beat(&w, &node.id, &first).await;
    next_beat(&w, &node.id, &second).await;
    assert_eq!(
        node_events(&w, &node.id).await,
        ["NODE_UNAVAILABLE missed_heartbeats", "NODE_AVAILABLE"]
    );
    again.kill().await;
    w.server.finish().await;
}

/// 8B-08: a cut shorter than three heartbeats: the daemon reconnects and no node event is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b08_a_short_cut_stores_no_event() {
    // Lease 10 s: the cut and the reconnect fit inside it on a slow runner too.
    let (w, relay) = relayed_world(&[("WB_LEASE_HEARTBEATS", "10")]).await;
    let org = org(&w, "b08").await;
    let mut node = running_daemon(&w, &org, "personal", &[]).await;
    let seen = relay.connections().len();
    relay.cut();
    // The daemon has noticed and tries again.
    attempts_past(&relay, seen).await;
    let at_restore = beat(&w, &node.id).await;
    relay.restore();
    let first = next_beat(&w, &node.id, &at_restore).await;
    // Past the lease since the cut: the sweeper has had its chance.
    database_seconds(&w, 10).await;
    next_beat(&w, &node.id, &first).await;
    assert_eq!(node_events(&w, &node.id).await, Vec::<String>::new());
    assert_eq!(status_of(&w, &node.id).await, "online");
    node.running.kill().await;
    w.server.finish().await;
}

/// 8B-09: after a cut, a silent relay or one closed direction the daemon reconnects, and every
/// wait between two attempts is within the ceiling of the last `Welcome`: 2 s here, then 30 s
/// after a restart of the server with another one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b09_every_wait_between_attempts_is_within_the_ceiling() {
    // The ceiling, and a margin for the attempt itself on a slow runner.
    const WITHIN: Duration = Duration::from_millis(2_000 + 4_000);
    let (mut w, relay) = relayed_world(&[("WB_RECONNECT_BACKOFF_MAX_MS", "2000")]).await;
    let org = org(&w, "b09").await;
    let mut node = running_daemon(&w, &org, "personal", &[("WB_TEST_KEEPALIVE_MS", "1000")]).await;
    type Fault = (&'static str, fn(&Relay));
    let faults: [Fault; 4] = [
        ("cut", Relay::cut),
        ("silence", Relay::silence),
        ("half close to the server", |r| {
            r.half_close(Direction::ToServer)
        }),
        ("half close to the daemon", |r| {
            r.half_close(Direction::ToClient)
        }),
    ];
    for (case, fault) in faults {
        let seen = relay.connections().len();
        fault(&relay);
        // The daemon notices the fault and reconnects.
        attempts_past(&relay, seen).await;
        // From here every attempt fails at once, so the gaps are the waits.
        relay.cut();
        let from = relay.connections().len();
        attempts_past(&relay, from + 5).await;
        let times = relay.connections();
        for (n, pair) in times[from..].windows(2).enumerate() {
            let wait = pair[1] - pair[0];
            assert!(wait <= WITHIN, "{case}: wait {n} was {wait:?}");
        }
        let seen = welcomes(&node.running);
        relay.restore();
        connected(&node.running, seen + 1).await;
        let last = beat(&w, &node.id).await;
        next_beat(&w, &node.id, &last).await;
    }
    // The ceiling is the one the server sent last: restarted with 30 s, it brings waits longer
    // than the first ceiling allows.
    let seen = welcomes(&node.running);
    w.server.stop().await;
    w.server.set_env("WB_RECONNECT_BACKOFF_MAX_MS", "30000");
    w.server.start_again().await;
    connected(&node.running, seen + 1).await;
    relay.cut();
    let from = relay.connections().len();
    poll(
        "a wait above the first ceiling",
        Duration::from_secs(150),
        || async {
            relay.connections()[from..]
                .windows(2)
                .any(|pair| pair[1] - pair[0] > WITHIN)
        },
    )
    .await;
    node.running.kill().await;
    w.server.finish().await;
}

/// 8B-10: a restart of the control plane marks no node `unreachable` during the grace (backoff
/// ceiling 4 s and lease 6 s), and the sweeper works again after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b10_a_restart_marks_no_node_during_the_grace() {
    let mut w = slow_beat_world().await;
    let org = org(&w, "b10").await;
    let mut stays = running_daemon(&w, &org, "personal", &[]).await;
    let mut gone = running_daemon(&w, &org, "personal", &[]).await;
    wait_status(&w, &stays.id, "online").await;
    wait_status(&w, &gone.id, "online").await;
    gone.running.kill().await;
    w.server.stop().await;
    w.server.start_again().await;
    // Counted from the new server being ready, however long its start took. Its grace of 10 s
    // began a moment before; without it, or with the lease alone, the mark comes within 6 s.
    let ready = one(&w, "SELECT clock_timestamp()::text").await;
    wait_status(&w, &gone.id, "unreachable").await;
    let after_the_grace = format!(
        "SELECT occurred_at - '{ready}'::timestamptz >= interval '8 seconds' \
         FROM platform_event WHERE node_id = '{}' AND event_type = 'NODE_UNAVAILABLE'",
        gone.id
    );
    assert!(holds(&w, &after_the_grace).await, "marked during the grace");
    let last = beat(&w, &stays.id).await;
    next_beat(&w, &stays.id, &last).await;
    assert_eq!(status_of(&w, &stays.id).await, "online");
    assert_eq!(node_events(&w, &stays.id).await, Vec::<String>::new());
    stays.running.kill().await;
    w.server.finish().await;
}

/// 8B-14: a `pending` shared node that is cut off and reconnects is still `pending`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b14_a_pending_node_is_still_pending_after_a_reconnect() {
    let (w, relay) = relayed_world(&[]).await;
    let org = org(&w, "b14").await;
    let mut node = running_daemon(&w, &org, "shared", &[]).await;
    let seen = relay.connections().len();
    relay.cut();
    attempts_past(&relay, seen).await;
    // Longer than the lease, so a node that could become `unreachable` would.
    database_seconds(&w, 5).await;
    assert_eq!(status_of(&w, &node.id).await, "pending", "while cut off");
    let last = beat(&w, &node.id).await;
    relay.restore();
    next_beat(&w, &node.id, &last).await;
    assert_eq!(status_of(&w, &node.id).await, "pending");
    assert_eq!(node_events(&w, &node.id).await, Vec::<String>::new());
    node.running.kill().await;
    w.server.finish().await;
}

// ---- 8B-11 to 8B-13: who may connect ----

/// 8B-11: a daemon one minor version behind the server is accepted and heartbeats.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b11_a_daemon_one_minor_behind_is_accepted() {
    let w = b_common::world().await;
    let org = org(&w, "b11").await;
    let mut node =
        running_daemon(&w, &org, "personal", &[("WB_TEST_DAEMON_VERSION", "0.0.9")]).await;
    wait_status(&w, &node.id, "online").await;
    let first = beat(&w, &node.id).await;
    next_beat(&w, &node.id, &first).await;
    let sql = format!(
        "SELECT daemon_version FROM execution_node WHERE id = '{}'",
        node.id
    );
    assert_eq!(one(&w, &sql).await, "0.0.9");
    node.running.kill().await;
    w.server.finish().await;
}

/// 8B-12: a daemon outside the accepted versions is refused and `status` shows `upgrade_required`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b12_a_daemon_outside_the_accepted_versions_shows_upgrade_required() {
    // A refused daemon sends no heartbeat: with a long lease the sweeper leaves the node alone.
    let w = n_common::world().await;
    let org = org(&w, "b12").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (d, id) = enrolled_daemon(&w, &token).await;
    let before = status_of(&w, &id).await;
    let mut running = d.run(&[("WB_TEST_DAEMON_VERSION", "0.2.0")]);
    poll("`status` to show upgrade_required", SOON, || async {
        text_of(&d.status().await).contains("state: upgrade_required")
    })
    .await;
    assert_eq!(status_of(&w, &id).await, before, "the node changed");
    assert_eq!(beat(&w, &id).await, "", "a refused daemon heartbeats");
    running.kill().await;
    w.server.finish().await;
}

/// Writes an identity whose control plane is `url`, as `enroll` would (2.11).
fn write_identity(d: &Daemon, url: &str) {
    let ca = TestCa::new();
    let id = uuid::Uuid::now_v7().to_string();
    let leaf = ca.sign(Leaf::node(&id));
    let dir = d.data_dir.join("identity");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .expect("mkdir");
    let node = format!("node_id = \"{id}\"\ncontrol_plane_url = \"{url}\"\n");
    for (name, text) in [
        ("key.pem", &leaf.key_pem),
        ("cert.pem", &leaf.cert_pem),
        ("ca.pem", &ca.pem),
        ("node.toml", &node),
    ] {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.join(name))
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .expect("write the identity");
    }
}

/// 8B-13: `run` as root exits without connecting. The root case needs a run as root; as another
/// user the same identity makes a connection (the control) and the root case is NOT RUN.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b13_run_as_root_connects_to_nothing() {
    let sink = Sink::start().await;
    let d = lone_daemon();
    write_identity(&d, &format!("https://127.0.0.1:{}", sink.port));
    let is_root = std::fs::metadata(&d.root)
        .expect("root of the daemon")
        .uid()
        == 0;
    let mut running = d.run(&[]);
    if is_root {
        assert_eq!(running.wait().await, Some(1), "{}", running.log());
        assert!(
            running.log().contains("refusing to run as root"),
            "{}",
            running.log()
        );
        assert_eq!(sink.connections().await, 0, "a connection was made");
        d.assert_clean_logs();
        // The line `scripts/root-refusal-check.sh` looks for (2.15).
        let _ = writeln!(std::io::stderr(), "RAN AS ROOT: 8B-13");
        return;
    }
    poll("a connection to the sink", SOON, || async {
        sink.connections().await > 0
    })
    .await;
    running.kill().await;
    d.assert_clean_logs();
    let _ = writeln!(
        std::io::stderr(),
        "NOT RUN: 8B-13 root user: needs Linux as root (scripts/root-refusal-check.sh)"
    );
}

// ---- 8B-15 to 8B-18: limits of a session ----

/// 8B-15: a report over a limit is refused and the stored set stays, in `Hello` too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b15_a_capability_report_over_a_limit_changes_nothing() {
    let w = b_common::world().await;
    let org = org(&w, "b15").await;
    let machine = Machine::enrolled(&w, &org, "personal").await;
    let base = || vec![capability("test/base", "kept")];
    let kept = ["test/base=\"kept\""];
    // A JSON string is its text and two quotes.
    let value = |bytes: usize| "v".repeat(bytes - 2);
    let entries = |n: usize| -> Vec<pb::Capability> {
        (0..n)
            .map(|i| capability(&format!("test/{i}"), "x"))
            .collect()
    };
    let over = [
        ("65 entries", entries(65)),
        (
            "a key of 129 bytes",
            vec![capability(&"k".repeat(129), "x")],
        ),
        (
            "a value of 4097 bytes",
            vec![capability("test/big", &value(4097))],
        ),
    ];
    for (case, set) in over {
        let (mut session, _) = machine.session(&w, hello(base())).await;
        assert!(session.send(report(set.clone())).await, "{case}");
        assert_eq!(
            final_status(&mut session).await,
            protocol_violation(),
            "{case}"
        );
        assert_eq!(capabilities(&w, &machine.id).await, kept, "{case}");
        // The same set in `Hello`.
        let mut session = Session::open(&machine.channel(&w).await, vec![hello(set)])
            .await
            .unwrap_or_else(|s| panic!("{case}: {}", s.message()));
        assert_eq!(
            final_status(&mut session).await,
            protocol_violation(),
            "{case} in Hello"
        );
        assert_eq!(capabilities(&w, &machine.id).await, kept, "{case} in Hello");
    }
    // Control: each limit itself is accepted.
    let mut at = entries(62);
    at.push(capability(&"k".repeat(128), "x"));
    at.push(capability("test/big", &value(4096)));
    let (session, _) = machine.session(&w, hello(base())).await;
    assert!(session.send(report(at)).await);
    poll("the set at the limits", SOON, || async {
        capabilities(&w, &machine.id).await.len() == 64
    })
    .await;
    drop(session);
    w.server.finish().await;
}

/// A connection from `source` on which the server accepted a `FetchSecret`, or `None`.
async fn certified(
    w: &World,
    machine: &Machine,
    source: Ipv4Addr,
) -> Option<tonic::transport::Channel> {
    let channel = TlsClient::new(&machine.ca, Some(&machine.identity))
        .with_source(source)
        .channel(w.server.node_port())
        .await
        .ok()?;
    let accepted = (Code::PermissionDenied, "not_dispatched".to_string());
    (fetch_secret(&channel).await == accepted).then_some(channel)
}

/// 8B-16: at the cap of one address (3 here) one more connection from it is closed, and another
/// address still connects. macOS has one loopback address; the count per address is then proven by
/// the unit test of the server only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b16_one_address_over_its_cap_is_closed_and_another_still_connects() {
    let w = b_common::world_with(|o| o.env("WB_NODE_CONNECTIONS_PER_ADDRESS", "3")).await;
    let org = org(&w, "b16").await;
    let machine = Machine::enrolled(&w, &org, "personal").await;
    let here = Ipv4Addr::LOCALHOST;
    let mut held = Vec::new();
    // The connection of `Enroll` may give its place back a moment late: then try again.
    let deadline = Instant::now() + SOON;
    while held.len() < 3 {
        held.extend(certified(&w, &machine, here).await);
        assert!(Instant::now() < deadline, "only {} connections", held.len());
    }
    let fourth = certified(&w, &machine, here).await;
    assert!(fourth.is_none(), "a fourth connection was served");

    let second = Ipv4Addr::new(127, 0, 0, 2);
    if TcpListener::bind((second, 0)).is_ok() {
        let other = certified(&w, &machine, second).await;
        assert!(other.is_some(), "the second address is not served");
    } else {
        let _ = writeln!(
            std::io::stderr(),
            "NOT RUN: 8B-16 second source address: no 127.0.0.2 here (unit test of wb-server)"
        );
    }
    for channel in &held {
        let answer = nc::raw_call(channel, GONE).await;
        assert!(answer.is_ok(), "a held connection was lost: {answer:?}");
    }
    // Control: it was the cap.
    held.pop();
    poll("a place to be free", SOON, || async {
        certified(&w, &machine, here).await.is_some()
    })
    .await;
    drop(held);
    w.server.finish().await;
}

/// 8B-17: a second `Connect` on a connection is refused, and the first continues.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b17_a_second_connect_on_one_connection_is_refused() {
    // Lease 10 s: the first stream sends nothing while the second call is made.
    let w = b_common::world_with(|o| o.env("WB_LEASE_HEARTBEATS", "10")).await;
    let org = org(&w, "b17").await;
    let machine = Machine::enrolled(&w, &org, "personal").await;
    let client = TlsClient::new(&machine.ca, Some(&machine.identity));
    let channel = client
        .channel(w.server.node_port())
        .await
        .expect("a connection");
    let mut first = Session::open(&channel, vec![hello(vec![])])
        .await
        .unwrap_or_else(|s| panic!("Connect refused: {}", s.message()));
    welcome(&mut first).await;
    let refused = match Session::open(&channel, vec![hello(vec![])]).await {
        Err(s) => (s.code(), s.message().to_string()),
        Ok(mut second) => final_status(&mut second).await,
    };
    assert_eq!(refused, protocol_violation());
    assert_eq!(client.connects(), 1, "the two calls shared one connection");
    let last = beat(&w, &machine.id).await;
    assert!(first.send(heartbeat()).await, "the first stream ended");
    next_beat(&w, &machine.id, &last).await;
    drop(first);
    w.server.finish().await;
}

/// The server log holds a line with all of `parts`.
fn logged(server: &Server, parts: &[&str]) -> bool {
    std::fs::read_dir(server.log_dir())
        .expect("log directory")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.to_string_lossy().ends_with(".stdout.log"))
        .any(|p| {
            std::fs::read_to_string(p)
                .expect("log")
                .lines()
                .any(|l| parts.iter().all(|part| l.contains(part)))
        })
}

/// 8B-18: a certificate that expires while the session is open: the next message is refused, the
/// daemon ends with exit 4 and `status` says that the machine must enroll again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8b18_an_expired_certificate_ends_the_open_session() {
    let w = b_common::world_with(|o| o.env("WB_TEST_NODE_CERT_TTL_SECONDS", "30")).await;
    let org = org(&w, "b18").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (d, id) = enrolled_daemon(&w, &token).await;
    // Only the certificate of the connection expires: the stored date is moved a day ahead, before
    // the daemon starts, so no slow run can end on the stored date.
    let later = format!(
        "UPDATE execution_node SET cert_expires_at = now() + interval '1 day' WHERE id = '{id}'"
    );
    assert_eq!(w.owner.execute(later.as_str(), &[]).await.ok(), Some(1));
    let running = d.run(&[]);
    connected(&running, 1).await;
    // No renewal may be sent: each one sets the stored end 30 s ahead again, and one that comes
    // first after the expiry is refused outside the stream. A directory at `enroll.lock` makes the
    // daemon skip it (2.11); it is in place long before the first one is due, at 20 s.
    let lock = d.data_dir.join("enroll.lock");
    std::fs::remove_file(&lock).expect("enroll.lock");
    std::fs::create_dir(&lock).expect("a directory at enroll.lock");
    let mut node = Connected { d, running, id };
    wait_status(&w, &node.id, "online").await;
    assert_eq!(node.running.wait().await, Some(4), "{}", node.running.log());
    let line = "the certificate of this node is no longer accepted: enroll again \
                (wb-daemon enroll --force)";
    assert!(node.running.log().contains(line), "{}", node.running.log());
    // The server refused it: the daemon did not only read its own clock at a reconnect.
    // The server writes the line at its own pace.
    poll("the server line of the refusal", SOON, || async {
        logged(
            &w.server,
            &["node_session_ended", &node.id, "certificate_expired"],
        )
    })
    .await;
    let sql = format!(
        "SELECT cert_expires_at > now() + interval '1 hour' FROM execution_node WHERE id = '{}'",
        node.id
    );
    assert!(holds(&w, &sql).await, "the stored date is still ahead");
    let state = std::fs::read_to_string(node.d.data_dir.join("state.json")).expect("state.json");
    assert!(state.contains("reenroll_required"), "{state}");
    std::fs::remove_dir(&lock).expect("the directory at enroll.lock");
    let out = node.d.status().await;
    assert!(
        text_of(&out).contains("state: reenroll_required"),
        "{}",
        text_of(&out)
    );
    w.server.finish().await;
}

// ---- the stop signal of the daemon ----

/// SIGTERM to a connected daemon (2.11, no criterion of its own): it ends its stream and exits 0,
/// the server ends the session as `closed`, and the node is `unreachable` only after its lease.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn node_a_daemon_that_gets_sigterm_ends_its_session_and_exits_0() {
    // Lease 10 s: the node is still `online` when the daemon has ended, on a slow runner too.
    let w = b_common::world_with(|o| o.env("WB_LEASE_HEARTBEATS", "10")).await;
    let org = org(&w, "bterm").await;
    let mut node = running_daemon(&w, &org, "personal", &[]).await;
    wait_status(&w, &node.id, "online").await;
    let sent = Instant::now();
    node.running.terminate();
    assert_eq!(node.running.wait().await, Some(0), "{}", node.running.log());
    let took = sent.elapsed();
    assert!(took < Duration::from_secs(5), "it took {took:?} to exit");
    assert_eq!(status_of(&w, &node.id).await, "online", "before the lease");
    poll("the server line of the closed session", SOON, || async {
        logged(
            &w.server,
            &["node_session_ended", &node.id, "\"reason\":\"closed\""],
        )
    })
    .await;
    let state = std::fs::read_to_string(node.d.data_dir.join("state.json")).expect("state.json");
    assert!(state.contains("connecting"), "{state}");

    wait_status(&w, &node.id, "unreachable").await;
    let after_the_lease = format!(
        "SELECT e.occurred_at - n.last_heartbeat_at >= interval '10 seconds' \
         FROM platform_event e JOIN execution_node n ON n.id = e.node_id \
         WHERE n.id = '{}' AND e.event_type = 'NODE_UNAVAILABLE'",
        node.id
    );
    assert!(
        holds(&w, &after_the_lease).await,
        "before the lease was over"
    );
    assert_eq!(
        node_events(&w, &node.id).await,
        ["NODE_UNAVAILABLE missed_heartbeats"]
    );
    w.server.finish().await;
}

// ---- conditions of the design review ----

/// The message cap of 64 KiB (2.13): 17 entries of almost 4 KiB, each within its limits, are
/// refused and the stored set stays; 10 of them are stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn node_a_message_over_64_kib_is_refused_and_changes_nothing() {
    let w = b_common::world().await;
    let org = org(&w, "bcap").await;
    let machine = Machine::enrolled(&w, &org, "personal").await;
    let entries = |n: usize| -> Vec<pb::Capability> {
        (0..n)
            .map(|i| capability(&format!("test/{i:02}"), &"v".repeat(4000)))
            .collect()
    };
    let (mut session, _) = machine
        .session(&w, hello(vec![capability("test/base", "kept")]))
        .await;
    assert!(session.send(report(entries(17))).await);
    assert_eq!(final_status(&mut session).await, protocol_violation());
    assert_eq!(capabilities(&w, &machine.id).await, ["test/base=\"kept\""]);
    let (session, _) = machine.session(&w, hello(vec![])).await;
    assert!(session.send(report(entries(10))).await);
    poll("the ten entries", SOON, || async {
        capabilities(&w, &machine.id).await.len() == 10
    })
    .await;
    drop(session);
    w.server.finish().await;
}

async fn fetch_secret(channel: &tonic::transport::Channel) -> (Code, String) {
    let request = pb::FetchSecretRequest {
        execution_id: uuid::Uuid::now_v7().to_string(),
        fence: 1,
        secret_ref_id: uuid::Uuid::now_v7().to_string(),
    };
    let r: Result<_, Status> = NodeGatewayClient::new(channel.clone())
        .fetch_secret(request)
        .await;
    refusal(r)
}

/// The budget is per node and certificate serial (2.13): who holds a copy of a superseded
/// certificate cannot use up the budget of the real node.
async fn a_superseded_certificate_has_a_budget_of_its_own(w: &World, org: &str) {
    let token = mint(w, &w.admin, "personal", org).await;
    let (d, id) = enrolled_daemon(w, &token).await;
    let old = identity_of(&d);
    let r = ask_token(&w.admin, "personal", org, None, Some(&id)).await;
    let again = d.enroll_with(&token_of(w, &r), &["--force"]).await;
    assert_eq!(again.status.code(), Some(0), "{}", text_of(&again));
    assert_eq!(field(&again, "node_id"), id, "the same node");

    let (port, ca) = (w.server.node_port(), d.read_identity("ca.pem"));
    // A new connection for each call: the refusal closes it.
    let call = async || {
        let channel = nc::channel(port, &ca, Some(&old))
            .await
            .expect("TLS still accepts the old certificate");
        fetch_secret(&channel).await
    };
    let superseded = (Code::Unauthenticated, "certificate_superseded".to_string());
    for n in 1..=22 {
        assert_eq!(call().await, superseded, "old certificate, call {n}");
    }
    let spent = (Code::Unavailable, "unavailable".to_string());
    assert_eq!(call().await, spent, "the budget of the old one is used up");

    let machine = Machine {
        identity: identity_of(&d),
        id,
        ca,
    };
    let (session, _) = machine.session(w, hello(vec![])).await;
    let last = beat(w, &machine.id).await;
    assert!(session.send(heartbeat()).await, "the session ended");
    next_beat(w, &machine.id, &last).await;
    drop(session);
}

/// The budget of a node (2.13): 22 requests a minute at a heartbeat of 60 s. The 23rd is
/// `unavailable`, and another node is still answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn node_a_node_over_its_budget_is_unavailable_and_alone() {
    let w = n_common::world().await;
    let org = org(&w, "bbud").await;
    let noisy = Machine::enrolled(&w, &org, "personal").await;
    let other = Machine::enrolled(&w, &org, "personal").await;
    let channel = noisy.channel(&w).await;
    let served = (Code::PermissionDenied, "not_dispatched".to_string());
    for call in 1..=22 {
        assert_eq!(fetch_secret(&channel).await, served, "call {call}");
    }
    assert_eq!(
        fetch_secret(&channel).await,
        (Code::Unavailable, "unavailable".to_string()),
        "call 23"
    );
    assert_eq!(fetch_secret(&other.channel(&w).await).await, served);
    a_superseded_certificate_has_a_budget_of_its_own(&w, &org).await;
    w.server.finish().await;
}
