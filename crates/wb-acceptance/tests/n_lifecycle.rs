//! WB-008 part C, control and certificates (task C-03): 8C-01 to 8C-33 without 8C-26 (accepted with
//! part D), against the real `wb-server serve`, the real `wb-daemon` and, where a test must send
//! what the daemon never sends, a client of its own. How to run: see `n_common/mod.rs`.
//!
//! Rules that need real time wait on the clock: half of a certificate life (30 or 45 s) and the
//! settling interval (heartbeat 5 s).

mod a_common;
mod b_common;
mod n_common;
mod support;

use std::net::TcpListener;
use std::os::unix::fs::DirBuilderExt;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use b_common::*;
use n_common::*;
use serde_json::{Value, json};
use support::daemon::Running;
use support::node_client::{self as nc, ClientId, Session};
use support::relay::Relay;
use support::{Client, Response, ServerOpts};
use tonic::transport::Channel;
use tonic::{Code, Status};
use uuid::Uuid;
use wb_proto::pb;
use wb_proto::pb::daemon_message::Body;
use wb_proto::pb::node_gateway_client::NodeGatewayClient;

/// Longest wait for something that needs a few heartbeats or a certificate timer.
const SOON: Duration = Duration::from_secs(60);

// ---- the worlds ----

/// Heartbeat 60 s, lease 10: nothing changes a node whose daemon does not run.
async fn quiet_world() -> World {
    n_common::world().await
}

/// `quiet_world` with node certificates of `seconds`: half of the life is reached after half of
/// them, and the other half is left to use the first certificate.
async fn life_world(seconds: &str) -> World {
    n_common::world_with(|o| o.env("WB_TEST_NODE_CERT_TTL_SECONDS", seconds)).await
}

/// Heartbeat 5 s (tests of time rules), lease 10, so no test session ends by silence.
async fn timed_world(tweak: impl FnOnce(ServerOpts) -> ServerOpts) -> World {
    b_common::world_with(|o| {
        tweak(
            o.env("WB_HEARTBEAT_MS", "5000")
                .env("WB_LEASE_HEARTBEATS", "10"),
        )
    })
    .await
}

// ---- the node in the database and over the API ----

async fn one(w: &World, sql: &str) -> String {
    let mut rows = texts(&w.owner, sql).await;
    assert_eq!(rows.len(), 1, "one row expected: {sql}");
    rows.pop().unwrap()
}

/// A column of the node as text; empty for NULL.
async fn column(w: &World, node: &str, name: &str) -> String {
    let sql = format!("SELECT coalesce({name}::text, '') FROM execution_node WHERE id = '{node}'");
    one(w, &sql).await
}

async fn status_of(w: &World, node: &str) -> String {
    column(w, node, "status").await
}

/// What a refused call must leave as it was.
async fn row(w: &World, node: &str) -> String {
    let columns = "status, cert_serial, disabled_by, disabled_at, activated_at, enrolled_at";
    one(
        w,
        &format!("SELECT ROW({columns})::text FROM execution_node WHERE id = '{node}'"),
    )
    .await
}

async fn run_sql(w: &World, sql: &str) {
    assert_eq!(w.owner.execute(sql, &[]).await.ok(), Some(1), "{sql}");
}

/// The state an automatic disable leaves: no person in `disabled_by`.
async fn disabled_by_the_system(w: &World, node: &str) {
    run_sql(
        w,
        &format!(
            "UPDATE execution_node SET status = 'disabled', disabled_at = now(), \
             disabled_by = NULL WHERE id = '{node}'"
        ),
    )
    .await;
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

/// The audit records of one action on one node: `actor_type actor_id outcome certSerial`.
async fn records(w: &World, action: &str, node: &str) -> Vec<String> {
    texts(
        &w.owner,
        &format!(
            "SELECT concat_ws(' ', actor_type, actor_id, outcome, details->>'certSerial') \
             FROM audit_record WHERE action = '{action}' AND target_id = '{node}' \
             ORDER BY chain_seq"
        ),
    )
    .await
}

async fn get_node(c: &Client, node: &str) -> Value {
    let r = get(c, &format!("{API}/nodes/{node}")).await;
    assert_eq!(status(&r), 200, "{}", r.text());
    r.json()
}

/// `POST /nodes/{nodeId}/{action}`.
async fn act(c: &Client, node: &str, action: &str, body: Option<Value>) -> Response {
    send(c, "POST", &format!("{API}/nodes/{node}/{action}"), body).await
}

async fn activate(c: &Client, node: &str, hash: &str) -> Response {
    act(c, node, "activate", Some(json!({ "pubkeySha256": hash }))).await
}

async fn disable(c: &Client, node: &str) {
    let r = act(c, node, "disable", None).await;
    assert_eq!(status(&r), 200, "disable: {}", r.text());
    assert_eq!(r.json()["status"], "disabled");
}

/// Status and error code of an answer.
fn answer(r: &Response) -> (u16, String) {
    (status(r), error_of(r).0)
}

fn concurrent_change() -> (u16, String) {
    (409, "conflict.concurrent_change".to_string())
}

fn reenroll_required() -> (u16, String) {
    (409, "conflict.reenroll_required".to_string())
}

fn denied() -> (u16, String) {
    (403, "auth.forbidden".to_string())
}

/// A user with `role` in the organization.
async fn member(w: &World, org: &str, name: &str, role: &str) -> (String, Client) {
    let (id, client) = w.user(name).await;
    w.grant(&id, org, None, None, role).await;
    (id, client)
}

// ---- a node of the test ----

struct Machine {
    id: String,
    ca: String,
    identity: ClientId,
}

impl Machine {
    async fn enrolled(w: &World, c: &Client, org: &str, kind: &str) -> Machine {
        let token = mint(w, c, kind, org).await;
        let (id, identity) = enroll_raw(w, &token, "machine").await;
        Machine {
            id,
            ca: ca_pem(w).await,
            identity,
        }
    }

    /// A new enrollment of the same node: it gets a new key and certificate.
    async fn enroll_again(&mut self, w: &World, org: &str, kind: &str) {
        let token = reenroll_token(w, &w.admin, org, kind, &self.id).await;
        let (id, identity) = enroll_raw(w, &token, "machine").await;
        assert_eq!(id, self.id, "a re-enrollment keeps the node");
        self.identity = identity;
    }

    async fn channel_of(&self, w: &World, identity: &ClientId) -> Channel {
        nc::channel(w.server.node_port(), &self.ca, Some(identity))
            .await
            .expect("an issued certificate")
    }

    async fn channel(&self, w: &World) -> Channel {
        self.channel_of(w, &self.identity).await
    }

    /// A new connection with `identity`, `Connect` with a `Hello` of `boot`, and the `Welcome`.
    async fn session_of(&self, w: &World, identity: &ClientId, boot: Uuid) -> (Channel, Session) {
        let channel = self.channel_of(w, identity).await;
        let mut session = Session::open(&channel, vec![hello(boot)])
            .await
            .unwrap_or_else(|s| panic!("Connect refused: {:?} {}", s.code(), s.message()));
        match session.next().await {
            Ok(Some(pb::ControlMessage {
                body: Some(pb::control_message::Body::Welcome(_)),
            })) => {}
            Ok(other) => panic!("a Welcome was expected, got {other:?}"),
            Err(s) => panic!("a Welcome was expected: {:?} {}", s.code(), s.message()),
        }
        (channel, session)
    }

    async fn session(&self, w: &World, boot: Uuid) -> (Channel, Session) {
        self.session_of(w, &self.identity, boot).await
    }

    /// The refusal of `Connect` with `first` as its first message, whether it is the answer of the
    /// call or of the stream (2.12).
    async fn refused(&self, w: &World, identity: &ClientId, first: Body) -> (Code, String) {
        let channel = self.channel_of(w, identity).await;
        match Session::open(&channel, vec![first]).await {
            Err(s) => (s.code(), s.message().to_string()),
            Ok(mut session) => final_status(&mut session).await,
        }
    }

    async fn refused_hello(&self, w: &World, identity: &ClientId) -> (Code, String) {
        self.refused(w, identity, hello(Uuid::now_v7())).await
    }
}

async fn reenroll_token(w: &World, c: &Client, org: &str, kind: &str, node: &str) -> String {
    token_of(w, &ask_token(c, kind, org, None, Some(node)).await)
}

fn hello(boot: Uuid) -> Body {
    Body::Hello(pb::Hello {
        protocol_version: 1,
        binary_version: env!("CARGO_PKG_VERSION").to_string(),
        boot_id: boot.to_string(),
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

/// The refusal that ends a stream.
async fn final_status(session: &mut Session) -> (Code, String) {
    match session.next().await {
        Err(s) => (s.code(), s.message().to_string()),
        Ok(other) => panic!("a refusal was expected, got {other:?}"),
    }
}

fn node_disabled() -> (Code, String) {
    (Code::PermissionDenied, "node_disabled".to_string())
}

fn superseded() -> (Code, String) {
    (Code::Unauthenticated, "certificate_superseded".to_string())
}

fn status_parts(s: Status) -> (Code, String) {
    (s.code(), s.message().to_string())
}

async fn refused_renewal(channel: &Channel) -> (Code, String) {
    match nc::renew(channel).await {
        Ok(_) => panic!("a certificate was issued, a refusal was expected"),
        Err(s) => status_parts(s),
    }
}

async fn renewed(channel: &Channel) -> ClientId {
    nc::renew(channel)
        .await
        .unwrap_or_else(|s| panic!("RenewCertificate refused: {:?} {}", s.code(), s.message()))
}

async fn fetch_secret(channel: &Channel) -> (Code, String) {
    let request = pb::FetchSecretRequest {
        execution_id: Uuid::now_v7().to_string(),
        fence: 1,
        secret_ref_id: Uuid::now_v7().to_string(),
    };
    refusal(
        NodeGatewayClient::new(channel.clone())
            .fetch_secret(request)
            .await,
    )
}

// ---- certificates and time ----

/// `notBefore` and `notAfter`, in seconds since 1970.
fn validity(cert_pem: &str) -> (i64, i64) {
    let ders = nc::ders(cert_pem);
    let (_, cert) = x509_parser::parse_x509_certificate(&ders[0]).expect("a certificate");
    let v = cert.validity();
    (v.not_before.timestamp(), v.not_after.timestamp())
}

fn unix_now() -> i64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after 1970");
    i64::try_from(since.as_secs()).expect("seconds")
}

/// Waits for a time of this machine, which is also the clock of the server.
async fn until_unix(second: i64) {
    poll("the clock", Duration::from_secs(120), || async {
        unix_now() >= second
    })
    .await;
}

/// From half of its life a certificate may be renewed (2.10); one second more for whole seconds.
async fn past_half_life(identity: &ClientId) {
    let (from, to) = validity(&identity.cert_pem);
    until_unix(from + (to - from) / 2 + 1).await;
}

/// Waits until `at`: the rules of 2.12 are about time itself.
async fn until(at: Instant) {
    poll("the moment of the rule", SOON, || async {
        Instant::now() >= at
    })
    .await;
}

/// A node whose first certificate S is renewed to N: the session with S is still open.
struct Renewed {
    machine: Machine,
    boot: Uuid,
    old_session: (Channel, Session),
    /// A second connection with S, opened before the renewal: `Connect` with no `Hello` yet.
    held: (Channel, Session),
    new: ClientId,
    old_serial: String,
}

async fn renewed_node(w: &World, org: &str) -> Renewed {
    let machine = Machine::enrolled(w, &w.admin, org, "personal").await;
    let boot = Uuid::now_v7();
    let old_session = machine.session(w, boot).await;
    let old_serial = column(w, &machine.id, "cert_serial").await;
    let channel = machine.channel(w).await;
    let held = Session::open(&channel, vec![])
        .await
        .unwrap_or_else(|s| panic!("Connect refused: {:?} {}", s.code(), s.message()));
    past_half_life(&machine.identity).await;
    let new = renewed(&old_session.0).await;
    Renewed {
        machine,
        boot,
        old_session,
        held: (channel, held),
        new,
        old_serial,
    }
}

impl Renewed {
    /// The daemon switches: a session with N and the same boot id, which is its first use.
    async fn use_new(&self, w: &World) -> (Channel, Session) {
        let session = self.machine.session_of(w, &self.new, self.boot).await;
        assert_ne!(column(w, &self.machine.id, "cert_first_used_at").await, "");
        session
    }
}

// ---- a real daemon ----

fn welcomes(running: &Running) -> usize {
    running
        .log()
        .matches("connected to the control plane")
        .count()
}

async fn connected(running: &Running, times: usize) {
    poll("the daemon to be connected", SOON, || async {
        welcomes(running) >= times
    })
    .await;
}

async fn wait_column_change(w: &World, node: &str, name: &str, from: &str) {
    poll(&format!("{name} to change"), SOON, || async {
        column(w, node, name).await != from
    })
    .await;
}

// ---- activate, disable, enable ----

/// 8C-01: an installation admin activates a `pending` shared node with the hash that `status` shows
/// on the machine.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c01_an_installation_admin_activates_a_pending_shared_node() {
    let w = quiet_world().await;
    let org = org(&w, "c01").await;
    let token = mint(&w, &w.admin, "shared", &org).await;
    let (d, id) = enrolled_daemon(&w, &token).await;
    assert_eq!(status_of(&w, &id).await, "pending");
    let hash = field(&d.status().await, "pubkey_sha256");
    let r = activate(&w.admin, &id, &hash).await;
    assert_eq!(status(&r), 200, "{}", r.text());
    assert_ne!(r.json()["status"], "pending");
    assert_ne!(status_of(&w, &id).await, "pending");
    assert_eq!(column(&w, &id, "activated_by").await, w.admin_id);
    assert_eq!(
        records(&w, "node.activated", &id).await,
        [format!("user {} success", w.admin_id)]
    );
    w.server.finish().await;
}

/// 8C-02: the hash the admin read before a re-enrollment does not activate the node.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c02_an_old_hash_after_a_reenrollment_is_409() {
    let w = quiet_world().await;
    let org = org(&w, "c02").await;
    let mut machine = Machine::enrolled(&w, &w.admin, &org, "shared").await;
    let read = column(&w, &machine.id, "pubkey_sha256").await;
    machine.enroll_again(&w, &org, "shared").await;
    let r = activate(&w.admin, &machine.id, &read).await;
    assert_eq!(answer(&r), concurrent_change(), "{}", r.text());
    assert_eq!(status_of(&w, &machine.id).await, "pending");
    assert!(records(&w, "node.activated", &machine.id).await.is_empty());
    // Control: the hash of the new key activates.
    let now = column(&w, &machine.id, "pubkey_sha256").await;
    assert_eq!(status(&activate(&w.admin, &machine.id, &now).await), 200);
    w.server.finish().await;
}

/// 8C-03: a personal, activated, disabled or never enrolled node is 409.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c03_a_node_that_cannot_be_activated_is_409() {
    let w = quiet_world().await;
    let org = org(&w, "c03").await;
    let personal = Machine::enrolled(&w, &w.admin, &org, "personal").await;
    let activated = Machine::enrolled(&w, &w.admin, &org, "shared").await;
    let disabled = Machine::enrolled(&w, &w.admin, &org, "shared").await;
    let hash = column(&w, &activated.id, "pubkey_sha256").await;
    assert_eq!(status(&activate(&w.admin, &activated.id, &hash).await), 200);
    disable(&w.admin, &disabled.id).await;
    let never = "a".repeat(64);
    let seeded = one(
        &w,
        &format!(
            "INSERT INTO execution_node (id, organization_id, name, kind, status, pubkey_sha256) \
             VALUES (gen_random_uuid(), '{org}', 'seeded', 'shared', 'pending', '{never}') \
             RETURNING id::text"
        ),
    )
    .await;
    for (case, id) in [
        ("personal", &personal.id),
        ("already activated", &activated.id),
        ("disabled", &disabled.id),
        ("never enrolled", &seeded),
    ] {
        let before = row(&w, id).await;
        let hash = column(&w, id, "pubkey_sha256").await;
        let r = activate(&w.admin, id, &hash).await;
        assert_eq!(answer(&r), concurrent_change(), "{case}: {}", r.text());
        assert_eq!(row(&w, id).await, before, "{case}: the node changed");
    }
    w.server.finish().await;
}

/// 8C-04: who sees the node but lacks the permission gets 403 on activate, disable and enable.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c04_a_user_without_the_permission_is_403() {
    let w = quiet_world().await;
    let org = org(&w, "c04").await;
    let shared = Machine::enrolled(&w, &w.admin, &org, "shared").await;
    let off = Machine::enrolled(&w, &w.admin, &org, "shared").await;
    disable(&w.admin, &off.id).await;
    // Activate is of the installation: an organization admin does not hold it.
    let (_, org_admin) = member(&w, &org, "orgadmin04", "admin").await;
    let hash = column(&w, &shared.id, "pubkey_sha256").await;
    let before = (row(&w, &shared.id).await, row(&w, &off.id).await);
    let r = activate(&org_admin, &shared.id, &hash).await;
    assert_eq!(answer(&r), denied(), "activate, organization admin");
    for role in ["maintainer", "operator", "viewer"] {
        let (_, user) = member(&w, &org, &format!("{role}04"), role).await;
        for (action, r) in [
            ("activate", activate(&user, &shared.id, &hash).await),
            ("disable", act(&user, &shared.id, "disable", None).await),
            ("enable", act(&user, &off.id, "enable", None).await),
        ] {
            assert_eq!(answer(&r), denied(), "{action}, {role}: {}", r.text());
        }
    }
    assert_eq!((row(&w, &shared.id).await, row(&w, &off.id).await), before);
    for (action, id, times) in [
        ("node.activated", &shared.id, 4),
        ("node.disabled", &shared.id, 3),
        ("node.enabled", &off.id, 3),
    ] {
        let denials = records(&w, action, id).await;
        let denials = denials.iter().filter(|r| r.contains("denied")).count();
        assert_eq!(denials, times, "{action}: denied records");
    }
    // Control: the organization admin holds `node.revoke`.
    disable(&org_admin, &shared.id).await;
    w.server.finish().await;
}

/// 8C-05: who cannot see the node gets 404 on activate, disable and enable.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c05_a_user_who_cannot_see_the_node_is_404() {
    let w = quiet_world().await;
    let org = org(&w, "c05").await;
    let shared = Machine::enrolled(&w, &w.admin, &org, "shared").await;
    let off = Machine::enrolled(&w, &w.admin, &org, "personal").await;
    disable(&w.admin, &off.id).await;
    let (_, outsider) = w.user("outsider05").await;
    // An installation admin without a membership has no implicit view (PM-2 (b)).
    let (second_id, second) = w.user("second05").await;
    run_sql(
        &w,
        &format!("UPDATE app_user SET is_installation_admin = true WHERE id = '{second_id}'"),
    )
    .await;
    let hash = column(&w, &shared.id, "pubkey_sha256").await;
    let before = (row(&w, &shared.id).await, row(&w, &off.id).await);
    for (who, user) in [("an outsider", &outsider), ("an admin outside", &second)] {
        for (action, r) in [
            ("activate", activate(user, &shared.id, &hash).await),
            ("disable", act(user, &shared.id, "disable", None).await),
            ("enable", act(user, &off.id, "enable", None).await),
        ] {
            assert_eq!(status(&r), 404, "{action}, {who}: {}", r.text());
        }
    }
    assert_eq!((row(&w, &shared.id).await, row(&w, &off.id).await), before);
    // Control: the routes answer who can see the node, so the 404s are about the caller.
    disable(&w.admin, &shared.id).await;
    w.server.finish().await;
}

/// 8C-06: a disable closes the open stream within one heartbeat (10 s here), also when the node
/// sends nothing: the check at the next message cannot be what closes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c06_a_disable_closes_the_open_stream_within_one_heartbeat() {
    let w = b_common::world_with(|o| o.env("WB_HEARTBEAT_MS", "10000")).await;
    let org = org(&w, "c06").await;
    let machine = Machine::enrolled(&w, &w.admin, &org, "personal").await;
    let (_channel, mut session) = machine.session(&w, Uuid::now_v7()).await;
    let since = Instant::now();
    disable(&w.admin, &machine.id).await;
    assert_eq!(final_status(&mut session).await, node_disabled());
    let took = since.elapsed();
    assert!(took < Duration::from_secs(10), "closed after {took:?}");
    w.server.finish().await;
}

/// 8C-07: one `NODE_UNAVAILABLE` `disabled` and one `node.disabled` record.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c07_a_disable_leaves_one_event_and_one_audit_record() {
    let w = quiet_world().await;
    let org = org(&w, "c07").await;
    let machine = Machine::enrolled(&w, &w.admin, &org, "personal").await;
    disable(&w.admin, &machine.id).await;
    // A second disable changes nothing, so there is still one of each.
    let again = act(&w.admin, &machine.id, "disable", None).await;
    assert_eq!(answer(&again), concurrent_change(), "{}", again.text());
    assert_eq!(
        node_events(&w, &machine.id).await,
        ["NODE_UNAVAILABLE disabled"]
    );
    assert_eq!(
        records(&w, "node.disabled", &machine.id).await,
        [format!("user {} success", w.admin_id)]
    );
    w.server.finish().await;
}

/// 8C-08: a daemon told that its node is disabled stops, leaves its spool and `status` says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c08_a_disabled_daemon_stops_and_keeps_its_spool() {
    let w = b_common::world().await;
    let org = org(&w, "c08").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (d, id) = enrolled_daemon(&w, &token).await;
    // The spool arrives in part D: a marker file stands for it.
    let spool = d.data_dir.join("spool").join("marker");
    // Mode 0700: the start checks of part D refuse a `spool/` that is open to others (2.14).
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(spool.parent().expect("a parent"))
        .expect("spool/");
    std::fs::write(&spool, "unacknowledged").expect("a marker");
    let mut running = d.run(&[]);
    connected(&running, 1).await;
    disable(&w.admin, &id).await;
    // The process is gone, so it makes no further attempt.
    assert_eq!(running.wait().await, Some(3), "{}", running.log());
    assert!(
        running
            .log()
            .contains("this node is disabled on the control plane"),
        "{}",
        running.log()
    );
    assert_eq!(field(&d.status().await, "state"), "disabled");
    assert_eq!(
        std::fs::read_to_string(&spool).ok().as_deref(),
        Some("unacknowledged")
    );
    w.server.finish().await;
}

/// 8C-09: the certificate of a disabled node neither connects nor renews.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c09_the_certificate_of_a_disabled_node_is_refused() {
    let w = quiet_world().await;
    let org = org(&w, "c09").await;
    let machine = Machine::enrolled(&w, &w.admin, &org, "personal").await;
    disable(&w.admin, &machine.id).await;
    let connect = machine.refused_hello(&w, &machine.identity).await;
    assert_eq!(connect, node_disabled(), "Connect");
    let channel = machine.channel(&w).await;
    assert_eq!(refused_renewal(&channel).await, node_disabled(), "renew");
    assert!(
        records(&w, "node.cert_renewed", &machine.id)
            .await
            .is_empty()
    );
    w.server.finish().await;
}

/// 8C-10: the owner cannot enable a personal node an admin disabled, also not one the owner had
/// disabled first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c10_the_owner_cannot_enable_what_an_admin_disabled() {
    let w = quiet_world().await;
    let org = org(&w, "c10").await;
    let (_, owner) = member(&w, &org, "owner10", "operator").await;
    let by_admin = Machine::enrolled(&w, &owner, &org, "personal").await;
    let owner_first = Machine::enrolled(&w, &owner, &org, "personal").await;
    disable(&w.admin, &by_admin.id).await;
    disable(&owner, &owner_first.id).await;
    disable(&w.admin, &owner_first.id).await;
    for (case, id) in [
        ("disabled by an admin", &by_admin.id),
        ("disabled by the owner first", &owner_first.id),
    ] {
        let before = row(&w, id).await;
        let r = act(&owner, id, "enable", None).await;
        assert_eq!(answer(&r), denied(), "{case}: {}", r.text());
        assert_eq!(row(&w, id).await, before, "{case}: the node changed");
    }
    // Control: what the owner alone disabled, the owner enables.
    let own = Machine::enrolled(&w, &owner, &org, "personal").await;
    disable(&owner, &own.id).await;
    let r = act(&owner, &own.id, "enable", None).await;
    assert_eq!(status(&r), 200, "{}", r.text());
    w.server.finish().await;
}

/// 8C-11: enabled after a disable by a person, or after a new enrollment since the disable, a shared
/// node is `pending` and a personal one `online`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c11_an_enabled_node_is_pending_or_online_and_audited() {
    let w = quiet_world().await;
    let org = org(&w, "c11").await;
    let (owner_id, owner) = member(&w, &org, "owner11", "operator").await;
    for (case, kind, again, want) in [
        ("shared", "shared", false, "pending"),
        ("personal", "personal", false, "online"),
        ("shared, enrolled again", "shared", true, "pending"),
        ("personal, enrolled again", "personal", true, "online"),
    ] {
        // The owner acts on the personal node, the admin on the shared one.
        let (who, who_id) = match kind {
            "personal" => (&owner, &owner_id),
            _ => (&w.admin, &w.admin_id),
        };
        let mut machine = Machine::enrolled(&w, who, &org, kind).await;
        disable(who, &machine.id).await;
        if again {
            let token = reenroll_token(&w, who, &org, kind, &machine.id).await;
            let (_, identity) = enroll_raw(&w, &token, "machine").await;
            machine.identity = identity;
        }
        let r = act(who, &machine.id, "enable", None).await;
        assert_eq!(status(&r), 200, "{case}: {}", r.text());
        assert_eq!(r.json()["status"], want, "{case}");
        assert_eq!(
            records(&w, "node.enabled", &machine.id).await,
            [format!("user {who_id} success")],
            "{case}"
        );
    }
    w.server.finish().await;
}

// ---- re-enrollment ----

/// 8C-12: `enroll --force` with a re-enrollment token keeps the node id, and the old certificate is
/// refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c12_a_reenrollment_keeps_the_node_and_refuses_the_old_certificate() {
    let w = quiet_world().await;
    let org = org(&w, "c12").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (d, id) = enrolled_daemon(&w, &token).await;
    let (ca, old) = (d.read_identity("ca.pem"), identity_of(&d));
    let token = reenroll_token(&w, &w.admin, &org, "personal", &id).await;
    let out = d.enroll_with(&token, &["--force"]).await;
    assert_eq!(out.status.code(), Some(0), "{}", text_of(&out));
    assert_eq!(field(&out, "node_id"), id);
    let port = w.server.node_port();
    let channel = nc::channel(port, &ca, Some(&old)).await.expect("TLS");
    assert_eq!(fetch_secret(&channel).await, superseded());
    let channel = nc::channel(port, &ca, Some(&identity_of(&d)))
        .await
        .expect("TLS");
    assert_eq!(fetch_secret(&channel).await.1, "not_dispatched");
    w.server.finish().await;
}

/// 8C-13: an activated shared node that is enrolled again is `pending`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c13_an_activated_node_enrolled_again_is_pending() {
    let w = quiet_world().await;
    let org = org(&w, "c13").await;
    let mut machine = Machine::enrolled(&w, &w.admin, &org, "shared").await;
    let hash = column(&w, &machine.id, "pubkey_sha256").await;
    assert_eq!(status(&activate(&w.admin, &machine.id, &hash).await), 200);
    assert_ne!(status_of(&w, &machine.id).await, "pending");
    machine.enroll_again(&w, &org, "shared").await;
    assert_eq!(status_of(&w, &machine.id).await, "pending");
    assert_eq!(column(&w, &machine.id, "activated_at").await, "");
    w.server.finish().await;
}

/// 8C-14: a disabled node that is enrolled again stays `disabled` and is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c14_a_disabled_node_enrolled_again_stays_disabled() {
    let w = quiet_world().await;
    let org = org(&w, "c14").await;
    let mut machine = Machine::enrolled(&w, &w.admin, &org, "personal").await;
    disable(&w.admin, &machine.id).await;
    machine.enroll_again(&w, &org, "personal").await;
    let refused = machine.refused_hello(&w, &machine.identity).await;
    assert_eq!(refused, node_disabled());
    assert_eq!(status_of(&w, &machine.id).await, "disabled");
    w.server.finish().await;
}

// ---- renewal by the real daemon ----

/// 8C-15: past two thirds of its life (20 s of 30) the daemon renews, with a new key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c15_a_renewal_past_two_thirds_of_the_life_has_a_new_key() {
    let w = b_common::world_with(|o| o.env("WB_TEST_NODE_CERT_TTL_SECONDS", "30")).await;
    let org = org(&w, "c15").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (d, id) = enrolled_daemon(&w, &token).await;
    let old = identity_of(&d);
    let hash = column(&w, &id, "pubkey_sha256").await;
    let mut running = d.run(&[]);
    connected(&running, 2).await;
    wait_column_change(&w, &id, "pubkey_sha256", &hash).await;
    let new = identity_of(&d);
    assert!(new.key_pem != old.key_pem, "the key did not change");
    let after = validity(&new.cert_pem).0 - validity(&old.cert_pem).0;
    assert!(after >= 19, "renewed {after} s after the first certificate");
    // `status` also registers the new key for the secret scan.
    assert_eq!(
        field(&d.status().await, "pubkey_sha256"),
        column(&w, &id, "pubkey_sha256").await
    );
    running.kill().await;
    w.server.finish().await;
}

/// 8C-17: the daemon reconnects with the new certificate and the same boot id, and no
/// `NODE_UNAVAILABLE` is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c17_the_switch_to_the_new_certificate_keeps_the_boot_id() {
    let w = b_common::world_with(|o| {
        o.env("WB_TEST_NODE_CERT_TTL_SECONDS", "30")
            .env("WB_LEASE_HEARTBEATS", "5")
    })
    .await;
    let org = org(&w, "c17").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (d, id) = enrolled_daemon(&w, &token).await;
    let serial = column(&w, &id, "cert_serial").await;
    let mut running = d.run(&[]);
    connected(&running, 1).await;
    let boot = column(&w, &id, "last_boot_id").await;
    assert_ne!(boot, "");
    connected(&running, 2).await;
    assert_ne!(column(&w, &id, "cert_serial").await, serial);
    // The new certificate was used: the second session is the one with it.
    assert_ne!(column(&w, &id, "cert_first_used_at").await, "");
    assert_eq!(column(&w, &id, "last_boot_id").await, boot);
    let seen = column(&w, &id, "last_heartbeat_at").await;
    wait_column_change(&w, &id, "last_heartbeat_at", &seen).await;
    assert_eq!(node_events(&w, &id).await, Vec::<String>::new());
    d.status().await;
    running.kill().await;
    w.server.finish().await;
}

/// 8C-25: with an expired certificate the daemon connects to nothing and `status` says that the
/// machine must enroll again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c25_an_expired_certificate_makes_no_connection() {
    let grpc = TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("a free port")
        .port();
    let relay = Relay::start(grpc).await;
    let url = format!("https://127.0.0.1:{}", relay.port());
    let w = n_common::world_with(|o| {
        o.env("WB_GRPC_ADDR", &format!("127.0.0.1:{grpc}"))
            .env("WB_NODE_GATEWAY_URL", &url)
            .env("WB_TEST_NODE_CERT_TTL_SECONDS", "10")
    })
    .await;
    let org = org(&w, "c25").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (d, _) = enrolled_daemon(&w, &token).await;
    until_unix(validity(&d.read_identity("cert.pem")).1 + 1).await;
    let before = relay.connections().len();
    assert!(before > 0, "`enroll` did not pass the relay");
    let mut running = d.run(&[]);
    assert_eq!(running.wait().await, Some(4), "{}", running.log());
    assert_eq!(relay.connections().len(), before, "a connection was made");
    assert_eq!(field(&d.status().await, "state"), "reenroll_required");
    w.server.finish().await;
}

/// 8C-33: `enroll --force` replaced the identity while the daemon runs; the renewal of the old one,
/// when it falls due, leaves the new identity as it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c33_a_renewal_does_not_overwrite_a_replaced_identity() {
    let w = b_common::world_with(|o| o.env("WB_TEST_NODE_CERT_TTL_SECONDS", "30")).await;
    let org = org(&w, "c33").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (d, old_id) = enrolled_daemon(&w, &token).await;
    let issued = validity(&d.read_identity("cert.pem")).0;
    let mut running = d.run(&[]);
    connected(&running, 1).await;
    // An ordinary token: with a re-enrollment token the server would refuse the old certificate
    // first and the renewal would never fall due.
    let token = mint(&w, &w.admin, "personal", &org).await;
    let out = d.enroll_with(&token, &["--force"]).await;
    assert_eq!(out.status.code(), Some(0), "{}", text_of(&out));
    assert!(
        unix_now() < issued + 20,
        "replaced after the renewal fell due"
    );
    let files = ["key.pem", "cert.pem", "ca.pem", "node.toml"];
    let new: Vec<String> = files.iter().map(|f| d.read_identity(f)).collect();
    assert_eq!(running.wait().await, Some(1), "{}", running.log());
    assert!(
        running.log().contains("identity changed, start again"),
        "{}",
        running.log()
    );
    assert!(
        unix_now() >= issued + 19,
        "it ended before the renewal fell due"
    );
    for (name, content) in files.iter().zip(&new) {
        assert!(&d.read_identity(name) == content, "identity/{name} changed");
    }
    assert!(records(&w, "node.cert_renewed", &old_id).await.is_empty());
    w.server.finish().await;
}

// ---- renewal by a client of the test ----

/// 8C-16: after a renewal the node's row has the previous serial.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c16_a_renewal_records_the_previous_serial() {
    let w = life_world("30").await;
    let org = org(&w, "c16").await;
    let node = renewed_node(&w, &org).await;
    let id = &node.machine.id;
    assert_eq!(column(&w, id, "prev_cert_serial").await, node.old_serial);
    assert_ne!(column(&w, id, "cert_serial").await, node.old_serial);
    w.server.finish().await;
}

/// 8C-18: the renewed certificate is for `clientAuth` only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c18_a_renewed_certificate_is_for_client_auth_only() {
    let w = life_world("30").await;
    let org = org(&w, "c18").await;
    let node = renewed_node(&w, &org).await;
    let ders = nc::ders(&node.new.cert_pem);
    let (_, cert) = x509_parser::parse_x509_certificate(&ders[0]).expect("a certificate");
    let eku = cert
        .extended_key_usage()
        .expect("one extension")
        .expect("an extended key usage")
        .value;
    assert!(eku.client_auth, "no clientAuth");
    assert!(
        !(eku.any || eku.server_auth || eku.code_signing || eku.email_protection)
            && !(eku.time_stamping || eku.ocsp_signing)
            && eku.other.is_empty(),
        "another usage: {eku:?}"
    );
    assert!(!cert.is_ca(), "a CA certificate");
    w.server.finish().await;
}

/// 8C-19: one audit record names a renewal, and one a re-enrollment.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c19_a_renewal_and_a_reenrollment_have_one_record_each() {
    let w = life_world("30").await;
    let org = org(&w, "c19").await;
    let node = renewed_node(&w, &org).await;
    let renewals = records(&w, "node.cert_renewed", &node.machine.id).await;
    assert_eq!(renewals.len(), 1, "{renewals:?}");
    let mut other = Machine::enrolled(&w, &w.admin, &org, "personal").await;
    other.enroll_again(&w, &org, "personal").await;
    let again = records(&w, "node.reenrolled", &other.id).await;
    assert_eq!(again.len(), 1, "{again:?}");
    w.server.finish().await;
}

/// 8C-20: once N was used, a new connection with S is refused and the node is disabled.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c20_the_previous_certificate_after_use_disables_the_node() {
    let w = life_world("45").await;
    let org = org(&w, "c20").await;
    let node = renewed_node(&w, &org).await;
    let (_channel, mut in_use) = node.use_new(&w).await;
    // Another boot id than the session that used N.
    let refused = node.machine.refused_hello(&w, &node.machine.identity).await;
    assert_eq!(refused, node_disabled());
    let id = &node.machine.id;
    assert_eq!(status_of(&w, id).await, "disabled");
    assert_eq!(column(&w, id, "disabled_by").await, "");
    // The other copy is closed too.
    assert_eq!(final_status(&mut in_use).await, node_disabled());
    // 8C-27 with the real cause.
    let r = act(&w.admin, id, "enable", None).await;
    assert_eq!(answer(&r), reenroll_required(), "{}", r.text());
    w.server.finish().await;
}

/// 8C-21: `RenewCertificate` with S after N was used disables the node, audited `node.cert_reuse`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c21_a_renewal_with_the_previous_certificate_after_use_disables_the_node() {
    let w = life_world("45").await;
    let org = org(&w, "c21").await;
    let node = renewed_node(&w, &org).await;
    let _in_use = node.use_new(&w).await;
    // A new connection without `Hello`.
    let channel = node.machine.channel(&w).await;
    assert_eq!(refused_renewal(&channel).await, node_disabled());
    let id = &node.machine.id;
    assert_eq!(status_of(&w, id).await, "disabled");
    assert_eq!(
        records(&w, "node.cert_reuse", id).await,
        [format!("node {id} success {}", node.old_serial)]
    );
    assert_eq!(records(&w, "node.cert_renewed", id).await.len(), 1);
    let r = act(&w.admin, id, "enable", None).await;
    assert_eq!(answer(&r), reenroll_required(), "{}", r.text());
    w.server.finish().await;
}

/// 8C-22: while N was never used, `RenewCertificate` with S gets a certificate again: for a client
/// of the test, and for a daemon that drops every answer and is then started without that fault.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t8c22_an_unused_new_certificate_lets_the_previous_one_renew_again() {
    tokio::join!(
        the_client_renews_twice(),
        the_daemon_that_lost_its_answers()
    );
}

async fn the_client_renews_twice() {
    let w = timed_world(|o| o.env("WB_TEST_NODE_CERT_TTL_SECONDS", "60")).await;
    let org = org(&w, "c22a").await;
    let node = renewed_node(&w, &org).await;
    let first = column(&w, &node.machine.id, "cert_serial").await;
    // Not before one heartbeat interval after N was issued (2.10); one second for whole seconds.
    until_unix(validity(&node.new.cert_pem).0 + 6).await;
    let _second = renewed(&node.old_session.0).await;
    let id = &node.machine.id;
    assert_ne!(column(&w, id, "cert_serial").await, first);
    assert_eq!(column(&w, id, "prev_cert_serial").await, node.old_serial);
    assert_eq!(status_of(&w, id).await, "online");
    w.server.finish().await;
}

async fn the_daemon_that_lost_its_answers() {
    // Life 60 s: due at 40 s, and time left for the restart before S ends.
    let w = b_common::world_with(|o| {
        o.env("WB_TEST_NODE_CERT_TTL_SECONDS", "60")
            .env("WB_LEASE_HEARTBEATS", "10")
    })
    .await;
    let org = org(&w, "c22b").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (d, id) = enrolled_daemon(&w, &token).await;
    let old = identity_of(&d);
    let mut running = d.run(&[("WB_FAILPOINTS", "daemon.renew_discard")]);
    connected(&running, 1).await;
    poll("two issued certificates", SOON, || async {
        records(&w, "node.cert_renewed", &id).await.len() >= 2
    })
    .await;
    assert_eq!(status_of(&w, &id).await, "online");
    running.kill().await;
    assert!(
        identity_of(&d).key_pem == old.key_pem,
        "the answer was not dropped"
    );
    let mut again = d.run(&[]);
    connected(&again, 2).await;
    assert!(identity_of(&d).key_pem != old.key_pem, "no new key");
    d.status().await;
    assert_eq!(status_of(&w, &id).await, "online");
    assert_eq!(node_events(&w, &id).await, Vec::<String>::new());
    again.kill().await;
    w.server.finish().await;
}

/// 8C-29: a `Hello` with S after N was used disables the node, audited `node.cert_reuse`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c29_a_hello_with_the_previous_certificate_is_audited_as_reuse() {
    let w = life_world("45").await;
    let org = org(&w, "c29").await;
    let mut node = renewed_node(&w, &org).await;
    let _in_use = node.use_new(&w).await;
    let id = &node.machine.id;
    // The exception (amendment of the PM under 8C-33): the same process, on a connection older
    // than the first use of N, is refused and disables nothing.
    assert!(node.held.1.send(hello(node.boot)).await, "the held stream");
    let unavailable = (Code::Unavailable, "unavailable".to_string());
    assert_eq!(final_status(&mut node.held.1).await, unavailable);
    assert_ne!(status_of(&w, id).await, "disabled", "the same process");
    assert!(records(&w, "node.cert_reuse", id).await.is_empty());
    let refusals = records(&w, "node.cert_refused", id).await;
    assert!(
        refusals.len() == 1 && refusals[0].ends_with(&node.old_serial),
        "{refusals:?}"
    );
    // A `Connect` without a `Hello` is refused and disables nothing.
    let without = node
        .machine
        .refused(&w, &node.machine.identity, heartbeat())
        .await;
    assert_eq!(without.1, "protocol_violation", "{without:?}");
    assert_ne!(status_of(&w, id).await, "disabled", "without a Hello");
    assert!(records(&w, "node.cert_reuse", id).await.is_empty());
    node.machine.refused_hello(&w, &node.machine.identity).await;
    assert_eq!(status_of(&w, id).await, "disabled");
    assert_eq!(
        records(&w, "node.cert_reuse", id).await,
        [format!("node {id} success {}", node.old_serial)]
    );
    w.server.finish().await;
}

// ---- two copies of one identity ----

/// 8C-23: a session that sends more than one heartbeat interval (5 s) after a `Hello` with another
/// boot id disables the node; inside the interval its message is dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c23_a_late_message_of_a_second_copy_disables_the_node() {
    let w = timed_world(|o| o).await;
    let org = org(&w, "c23").await;
    let machine = Machine::enrolled(&w, &w.admin, &org, "personal").await;
    let (_a, mut older) = machine.session(&w, Uuid::now_v7()).await;
    let (_b, mut newer) = machine.session(&w, Uuid::now_v7()).await;
    let replaced = Instant::now();
    assert!(older.send(heartbeat()).await);
    until(replaced + Duration::from_secs(6)).await;
    assert_eq!(
        status_of(&w, &machine.id).await,
        "online",
        "inside the interval"
    );
    assert!(older.send(heartbeat()).await, "the older session is gone");
    assert_eq!(final_status(&mut older).await, node_disabled());
    assert_eq!(final_status(&mut newer).await, node_disabled());
    let id = &machine.id;
    assert_eq!(status_of(&w, id).await, "disabled");
    let audited = records(&w, "node.duplicate_session", id).await;
    let serial = column(&w, id, "cert_serial").await;
    assert_eq!(audited, [format!("node {id} success {serial}")]);
    let r = act(&w.admin, id, "enable", None).await;
    assert_eq!(answer(&r), reenroll_required(), "{}", r.text());
    w.server.finish().await;
}

/// 8C-24: a daemon killed while it sends, and started again, is not disabled (five times).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c24_a_killed_and_restarted_daemon_stays_enabled() {
    let w = b_common::world_with(|o| o.env("WB_LEASE_HEARTBEATS", "10")).await;
    let org = org(&w, "c24").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (d, id) = enrolled_daemon(&w, &token).await;
    let mut running = d.run(&[]);
    for _ in 0..5 {
        connected(&running, 1).await;
        // Right after a heartbeat arrived, so it was sending.
        let seen = column(&w, &id, "last_heartbeat_at").await;
        wait_column_change(&w, &id, "last_heartbeat_at", &seen).await;
        running.kill().await;
        running = d.run(&[]);
    }
    connected(&running, 1).await;
    // Past three intervals: a late message of a killed process would have shown by now.
    until(Instant::now() + Duration::from_secs(4)).await;
    let seen = column(&w, &id, "last_heartbeat_at").await;
    wait_column_change(&w, &id, "last_heartbeat_at", &seen).await;
    assert_eq!(status_of(&w, &id).await, "online");
    assert!(records(&w, "node.duplicate_session", &id).await.is_empty());
    assert_eq!(node_events(&w, &id).await, Vec::<String>::new());
    running.kill().await;
    w.server.finish().await;
}

/// 8C-30: while a replaced session is open, no certificate is issued.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c30_an_unsettled_node_gets_no_certificate() {
    let w = timed_world(|o| o).await;
    let org = org(&w, "c30").await;
    let machine = Machine::enrolled(&w, &w.admin, &org, "personal").await;
    let (a, mut older) = machine.session(&w, Uuid::now_v7()).await;
    let (b, _newer) = machine.session(&w, Uuid::now_v7()).await;
    let before = row(&w, &machine.id).await;
    let unsettled = (Code::Unavailable, "session_unsettled".to_string());
    assert_eq!(refused_renewal(&b).await, unsettled, "the newer session");
    assert_eq!(refused_renewal(&a).await, unsettled, "the replaced session");
    assert_eq!(row(&w, &machine.id).await, before);
    assert!(
        records(&w, "node.cert_renewed", &machine.id)
            .await
            .is_empty()
    );
    // Control: once the replaced session has ended, the refusal is the one of a young certificate.
    assert_eq!(final_status(&mut older).await.1, "session_replaced");
    let young = (Code::InvalidArgument, "bad_request".to_string());
    assert_eq!(
        refused_renewal(&b).await,
        young,
        "after the replaced session"
    );
    w.server.finish().await;
}

/// 8C-31: the interval counts from the first replacement: a third `Hello` does not restart it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c31_a_third_hello_does_not_restart_the_interval() {
    let w = timed_world(|o| o).await;
    let org = org(&w, "c31").await;
    let machine = Machine::enrolled(&w, &w.admin, &org, "personal").await;
    let (_a, mut first) = machine.session(&w, Uuid::now_v7()).await;
    let _b = machine.session(&w, Uuid::now_v7()).await;
    let replaced = Instant::now();
    until(replaced + Duration::from_secs(4)).await;
    let third = Instant::now();
    let _c = machine.session(&w, Uuid::now_v7()).await;
    until(replaced + Duration::from_millis(6_500)).await;
    assert!(first.send(heartbeat()).await, "the first session is gone");
    // Else the message is late also when counted from the third `Hello`, and proves nothing.
    assert!(
        third.elapsed() < Duration::from_secs(5),
        "the runner was too slow"
    );
    assert_eq!(final_status(&mut first).await, node_disabled());
    assert_eq!(status_of(&w, &machine.id).await, "disabled");
    w.server.finish().await;
}

// ---- a node the system disabled ----

/// 8C-27: a node the system disabled and that was not enrolled since is not enabled: 409. The row is
/// seeded; 8C-20, 8C-21 and 8C-23 ask the same after each real cause.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c27_a_system_disabled_node_is_not_enabled_before_a_new_enrollment() {
    let w = quiet_world().await;
    let org = org(&w, "c27").await;
    let (_, owner) = member(&w, &org, "owner27", "operator").await;
    for (kind, client) in [("shared", &w.admin), ("personal", &owner)] {
        let machine = Machine::enrolled(&w, client, &org, kind).await;
        disabled_by_the_system(&w, &machine.id).await;
        let before = row(&w, &machine.id).await;
        let r = act(&w.admin, &machine.id, "enable", None).await;
        assert_eq!(answer(&r), reenroll_required(), "{kind}: {}", r.text());
        assert_eq!(
            row(&w, &machine.id).await,
            before,
            "{kind}: the node changed"
        );
        assert_eq!(
            get_node(&w.admin, &machine.id).await["disabledAutomatically"],
            true
        );
        if kind == "personal" {
            // The owner did not disable it, so the owner may not enable it.
            let r = act(&owner, &machine.id, "enable", None).await;
            assert_eq!(answer(&r), denied(), "{}", r.text());
        }
    }
    w.server.finish().await;
}

/// 8C-28: enrolled again after the disable, a holder of `node.revoke` enables it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c28_a_system_disabled_node_enrolled_again_can_be_enabled() {
    let w = quiet_world().await;
    let org = org(&w, "c28").await;
    let (_, org_admin) = member(&w, &org, "orgadmin28", "admin").await;
    for (kind, want) in [("shared", "pending"), ("personal", "online")] {
        let mut machine = Machine::enrolled(&w, &w.admin, &org, kind).await;
        disabled_by_the_system(&w, &machine.id).await;
        machine.enroll_again(&w, &org, kind).await;
        assert_eq!(status_of(&w, &machine.id).await, "disabled", "{kind}");
        let r = act(&org_admin, &machine.id, "enable", None).await;
        assert_eq!(status(&r), 200, "{kind}: {}", r.text());
        assert_eq!(r.json()["status"], want, "{kind}");
    }
    w.server.finish().await;
}

/// 8C-32: after `enroll --force` with an ordinary token the machine is a new node, and the node the
/// system disabled stays disabled. The disable is seeded; the daemon learns it from the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8c32_a_new_token_after_a_system_disable_makes_a_new_node() {
    let w = b_common::world().await;
    let org = org(&w, "c32").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (d, old_id) = enrolled_daemon(&w, &token).await;
    let mut running = d.run(&[]);
    connected(&running, 1).await;
    disabled_by_the_system(&w, &old_id).await;
    assert_eq!(running.wait().await, Some(3), "{}", running.log());
    let token = mint(&w, &w.admin, "personal", &org).await;
    let out = d.enroll_with(&token, &["--force"]).await;
    assert_eq!(out.status.code(), Some(0), "{}", text_of(&out));
    let new_id = field(&out, "node_id");
    assert_ne!(new_id, old_id);
    let mut again = d.run(&[]);
    connected(&again, 1).await;
    assert_eq!(status_of(&w, &new_id).await, "online");
    assert_eq!(status_of(&w, &old_id).await, "disabled");
    again.kill().await;
    w.server.finish().await;
}
