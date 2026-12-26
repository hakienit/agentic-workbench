//! WB-012 part A, what a node refuses (12A-01 to 12A-06, 12A-08, 12A-09, 12A-12), against a real
//! `wb-daemon` of a `failpoints` build. The control plane is the fake one and the commands come
//! from the test feed, except for 12A-06, which enrolls at a real server.
//!
//! "No container starts" of 12A-02 and 12A-08 needs a runtime: `t12a02k_` of `d_container.rs`.
//! "No key is requested" of 12A-08 has no test: the protocol has no key request yet. 12A-11 has no
//! test on purpose (WB-012-tasks section 1). How run: see `d_supervisor.rs`.

mod a_common;
mod b_common;
mod n_common;
#[path = "support/node.rs"]
mod node;
mod support;

use std::os::unix::fs::PermissionsExt as _;

use n_common::world;
use n_common::*;
use node::*;
use serde_json::{Value, json};
use support::feed::*;
use uuid::Uuid;
use wb_domain::policy::RepoAgentConfig;
use wb_domain::values::IsolationProfile;
use wb_proto::pb::EventType as Kind;

const PROFILES: [IsolationProfile; 2] = [IsolationProfile::Process, IsolationProfile::Container];
// What the contract fixes in the log line of a refusal (3.3): the field, or the file and the
// remedy. The reason is asserted on the event.
const NOT_THE_OWNER: &str = ": field submitterUserId";
const INJECTION: &str = ": field credentialInjection";
const REMEDY: &str = "enroll the node again";

/// A node of this kind with consent for the project of its commands. Not running yet.
async fn node(kind: &str, owner: Option<&str>) -> Node {
    beside_the_daemon("wb-worker");
    let agent = beside_the_daemon("wb-fake-agent");
    Node::enrolled_as(kind, owner, "", &agent, "repo", Some("repo")).await
}

fn user() -> Uuid {
    Uuid::now_v7()
}

fn command(node: &Node, profile: IsolationProfile, submitter: Uuid) -> Dispatch {
    let mut d = node.command(dump());
    d.snapshot.submitter_user_id = submitter.to_string().parse().expect("an id");
    if profile == IsolationProfile::Container {
        d.snapshot.isolation = profile;
        // The fixture says `allow`, which only `process` may.
        d.snapshot.filesystem.repo_agent_config = RepoAgentConfig::Ignore;
    }
    d
}

/// Sends the command and expects `TASK_REJECTED` with this reason, and nothing else.
async fn refused(node: &mut Node, d: &Dispatch, reason: &str, case: &str) {
    node.dispatch(d);
    assert_eq!(node.refused(d).await, reason, "{case}");
    let events = daemon_events(&node.data(), &d.execution);
    assert_eq!(events.len(), 1, "{case}: TASK_REJECTED and nothing else");
}

/// Sends the command and expects `TASK_ACCEPTED` and a worker that runs to its end.
async fn accepted(node: &mut Node, d: &Dispatch, case: &str) {
    node.dispatch(d);
    node.closed(d).await;
    let events = daemon_events(&node.data(), &d.execution);
    let kinds: Vec<Kind> = events.iter().map(kind).collect();
    assert_eq!(
        kinds.first(),
        Some(&Kind::TaskAccepted),
        "{case}: {kinds:?}"
    );
    assert!(kinds.contains(&Kind::WorkerStarted), "{case}: {kinds:?}");
}

/// Nothing was started for any command of this node.
async fn nothing_started(node: &mut Node) {
    // Once the marker is answered, the daemon is past all before it.
    node.marker().await;
    let data = node.data();
    assert_eq!(lines_of(&data, "spawned"), 0);
    assert!(tree(&data.join("work")).is_empty());
    assert!(tree(&data.join("workers")).is_empty());
}

fn log(node: &Node) -> String {
    node.run.as_ref().expect("a daemon").log()
}

/// The same command with `submitterUserId` of the snapshot replaced; `None`: without the field.
fn with_submitter_text(mut d: Dispatch, value: Option<Value>) -> Dispatch {
    let text = d.snapshot.clone().sealed().to_json();
    let mut json: Value = serde_json::from_slice(&text).expect("the snapshot");
    let fields = json.as_object_mut().expect("an object");
    assert!(fields.remove("submitterUserId").is_some(), "the field");
    if let Some(value) = value {
        fields.insert("submitterUserId".to_owned(), value);
    }
    d.raw_snapshot = Some(serde_json::to_vec(&json).expect("JSON"));
    d
}

/// 12A-01: a personal node takes the work of its owner.
#[tokio::test]
async fn t12a01_a_personal_node_accepts_the_execution_of_its_owner() {
    // Not the id that the harness uses by default: the node compares with what it stored.
    let owner = user();
    let mut node = node("personal", Some(&owner.to_string())).await;
    node.start(&[]);
    let d = command(&node, IsolationProfile::Process, owner);
    accepted(&mut node, &d, "the owner").await;
}

/// 12A-02: a personal node refuses the work of another user. Per profile.
#[tokio::test]
async fn t12a02_a_personal_node_refuses_another_submitter() {
    let owner = user();
    let mut node = node("personal", Some(&owner.to_string())).await;
    node.start(&[]);
    for profile in PROFILES {
        let d = command(&node, profile, user());
        refused(&mut node, &d, "consent_missing", &format!("{profile:?}")).await;
    }
    nothing_started(&mut node).await;
    assert_eq!(log(&node).matches(NOT_THE_OWNER).count(), 2);
    // Control: only the submitter differs.
    let d = command(&node, IsolationProfile::Process, owner);
    accepted(&mut node, &d, "the owner").await;
}

/// 12A-03: an empty submitter is refused, never guessed. Also the other ways to name nobody
/// (WB-012-tasks 3.3): missing, `null`, the nil UUID.
#[tokio::test]
async fn t12a03_an_empty_submitter_is_refused() {
    let owner = user();
    let mut node = node("personal", Some(&owner.to_string())).await;
    node.start(&[]);
    let cases = [
        ("empty", Some(json!(""))),
        ("missing", None),
        ("null", Some(Value::Null)),
        ("nil", Some(json!(Uuid::nil().to_string()))),
    ];
    let total = cases.len();
    for (case, value) in cases {
        let d = command(&node, IsolationProfile::Process, owner);
        let d = with_submitter_text(d, value);
        refused(&mut node, &d, "consent_missing", case).await;
    }
    nothing_started(&mut node).await;
    assert_eq!(log(&node).matches(NOT_THE_OWNER).count(), total);
    // Control: the same way to send the text, with the owner in it, is accepted.
    let d = command(&node, IsolationProfile::Process, owner);
    let d = with_submitter_text(d, Some(json!(owner.to_string())));
    accepted(&mut node, &d, "the owner as raw text").await;
}

/// 12A-04: a `node.toml` of the version before holds no kind: every execution is refused, also the
/// one of the former owner, and the log says what to do. Per profile.
#[tokio::test]
async fn t12a04_a_node_toml_without_a_kind_refuses_every_execution() {
    let owner = user();
    let mut node = node("personal", Some(&owner.to_string())).await;
    let file = node.d.identity("node.toml");
    let text = std::fs::read_to_string(&file).expect("node.toml");
    let old: String = text
        .lines()
        .filter(|l| l.starts_with("node_id = ") || l.starts_with("control_plane_url = "))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(old.lines().count(), 2, "the two lines of the old format");
    // The file is there with its mode; a write keeps it.
    std::fs::write(&file, old).expect("node.toml");
    node.start(&[]);
    for profile in PROFILES {
        for submitter in [owner, user()] {
            let d = command(&node, profile, submitter);
            refused(&mut node, &d, "consent_missing", &format!("{profile:?}")).await;
        }
    }
    nothing_started(&mut node).await;
    let text = log(&node);
    let named = text
        .lines()
        .filter(|l| l.contains("node.toml") && l.contains(REMEDY));
    assert_eq!(named.count(), 4, "{text}");
}

/// 12A-05: a shared node has no owner: who sends the work does not matter.
#[tokio::test]
async fn t12a05_a_shared_node_accepts_any_submitter() {
    let mut node = node("shared", None).await;
    node.start(&[]);
    let d = command(&node, IsolationProfile::Process, user());
    accepted(&mut node, &d, "a submitter who is nobody here").await;
}

/// 12A-06: `enroll` writes the kind, and for a personal node the owner, to `node.toml` (0600).
/// Per kind, at a real server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t12a06_enroll_stores_the_kind_and_the_owner_of_a_personal_node() {
    let w = world().await;
    let org = org(&w, "a06").await;
    let (owner, client) = w.user("owner").await;
    w.grant(&owner, &org, None, None, "maintainer").await;
    for (kind, minter) in [("personal", &client), ("shared", &w.admin)] {
        let token = mint(&w, minter, kind, &org).await;
        let (d, id) = enrolled_daemon(&w, &token).await;
        let file = d.identity("node.toml");
        let mode = std::fs::metadata(&file)
            .expect("node.toml")
            .permissions()
            .mode();
        assert_eq!(mode & 0o7777, 0o600, "{kind}");
        let text = std::fs::read_to_string(&file).expect("node.toml");
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| !l.starts_with("control_plane_url = "))
            .collect();
        let mut want = vec![
            format!("node_id = \"{id}\""),
            format!("node_kind = \"{kind}\""),
        ];
        if kind == "personal" {
            want.push(format!("owner_user_id = \"{owner}\""));
        }
        assert_eq!(lines, want, "{kind}");
        assert_eq!(text.lines().count(), want.len() + 1, "{kind}: {text}");
    }
    w.server.finish().await;
}

/// 12A-08: a container never gets the credential as a variable: refused by name of the field.
#[tokio::test]
async fn t12a08_env_in_a_container_is_refused() {
    let mut node = node("personal", Some(OWNER)).await;
    // Without the test skip: the answer comes before any profile is needed.
    node.run_with(&[]);
    let mut d = command(&node, IsolationProfile::Container, OWNER.parse().unwrap());
    d.credential_injection = "env".to_owned();
    refused(&mut node, &d, "adapter_unavailable", "env").await;
    nothing_started(&mut node).await;
    assert_eq!(log(&node).matches(INJECTION).count(), 1, "{}", log(&node));
}

/// 12A-09: `relay` passes the rule, in both profiles (control of 12A-08 and 12A-12). The node of
/// the `container` half has no runtime configured, so the next check answers; the same command with
/// `env` never gets there. That a container then starts is proven in `d_container.rs`.
#[tokio::test]
async fn t12a09_relay_passes_admission() {
    let owner: Uuid = OWNER.parse().unwrap();
    // `process`, with the test skip: not every system has the sandbox.
    let mut process = node("personal", Some(OWNER)).await;
    process.start(&[]);
    let d = command(&process, IsolationProfile::Process, owner);
    assert_eq!(d.credential_injection, "relay");
    accepted(&mut process, &d, "process").await;
    // `container`, without it.
    let mut contained = node("personal", Some(OWNER)).await;
    contained.run_with(&[]);
    let d = command(&contained, IsolationProfile::Container, owner);
    assert_eq!(d.credential_injection, "relay");
    refused(&mut contained, &d, "isolation_unavailable", "relay").await;
    let mut d = command(&contained, IsolationProfile::Container, owner);
    d.credential_injection = "env".to_owned();
    refused(&mut contained, &d, "adapter_unavailable", "env").await;
}

/// 12A-12: an empty or unknown `credentialInjection` is refused, never guessed. Per value and
/// profile.
#[tokio::test]
async fn t12a12_an_empty_or_unknown_credential_injection_is_refused() {
    let mut node = node("personal", Some(OWNER)).await;
    node.start(&[]);
    let owner: Uuid = OWNER.parse().unwrap();
    for value in ["", "wbmarker-injection"] {
        for profile in PROFILES {
            let mut d = command(&node, profile, owner);
            d.credential_injection = value.to_owned();
            let case = format!("{value:?}, {profile:?}");
            refused(&mut node, &d, "adapter_unavailable", &case).await;
        }
    }
    nothing_started(&mut node).await;
    let text = log(&node);
    assert_eq!(text.matches(INJECTION).count(), 4, "{text}");
    assert!(
        !text.contains("wbmarker"),
        "the value is in the log: {text}"
    );
}
