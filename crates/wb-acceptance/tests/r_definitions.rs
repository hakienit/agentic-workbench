//! WB-011 part A, definitions (task 11A-T4): what 11A-T1 serves, against a real `wb-server serve`.
//! 11A-01 and 11A-15, and the agent half of 11A-02 and 11A-03. The workflow definitions
//! (11A-04, 11A-05 and the other halves) come with 11A-T3. How run: see `b_common/mod.rs`.
//!
//! A test that holds half of a criterion carries no id: the name counts as proof in
//! `scripts/check.sh`.

mod a_common;
mod b_common;
mod n_common;
mod support;

use std::time::Duration;

use a_common::{poll, texts};
use b_common::*;
use n_common::world;
use n_common::*;
use serde_json::{Value, json};
use support::node_client as nc;
use support::{Client, Response};
use wb_proto::pb;

/// An organization with a workspace and two projects, made by the installation admin.
struct Tenancy {
    org: String,
    workspace: String,
    project: String,
    sibling: String,
}

async fn tenancy(w: &World, slug: &str) -> Tenancy {
    let org = mk_org(&w.admin, slug).await;
    let workspace = mk_ws(&w.admin, &org, "ws").await;
    let project = mk_project(&w.admin, &workspace, "one").await;
    let sibling = mk_project(&w.admin, &workspace, "two").await;
    Tenancy {
        org,
        workspace,
        project,
        sibling,
    }
}

/// A new user with `role` on one project only.
async fn member(w: &World, t: &Tenancy, project: &str, name: &str, role: &str) -> (String, Client) {
    let (id, client) = w.user(name).await;
    w.grant(&id, &t.org, Some(&t.workspace), Some(project), role)
        .await;
    (id, client)
}

fn repo_analyst() -> Value {
    json!({
        "name": "repo-analyst",
        "frameworkId": "claude-code",
        "promptTemplate": "Analyse the repository and write report.md.",
        "tools": ["fs.read", "fs.write"],
        "outputSchema": {"type": "object", "required": ["summary"]},
    })
}

fn collection(project: &str) -> String {
    format!("{API}/projects/{project}/agent-definitions")
}

async fn create(c: &Client, project: &str) -> Response {
    send(c, "POST", &collection(project), Some(repo_analyst())).await
}

async fn read(c: &Client, url: &str) -> Response {
    send(c, "GET", url, None).await
}

async fn stored(w: &World) -> i64 {
    w.count("SELECT count(*) FROM agent_definition").await
}

/// Status and error code of a refusal.
fn refused(r: &Response) -> (u16, String) {
    let body: Value = r.json();
    let code = body["error"]["code"].as_str().unwrap_or_default();
    (status(r), code.to_string())
}

/// 11A-01: a maintainer creates `repo-analyst`: 201, stored as version 1, one audit record that
/// names them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t11a01_a_maintainer_creates_an_agent_definition() {
    let w = world().await;
    let t = tenancy(&w, "a01").await;
    let (user, maintainer) = member(&w, &t, &t.project, "maintainer", "maintainer").await;
    let before = audit_total(&w.owner).await;

    let r = create(&maintainer, &t.project).await;
    assert_eq!(status(&r), 201, "{}", r.text());
    let made: Value = r.json();
    let id = made["id"].as_str().expect("an id").to_string();
    for (field, want) in repo_analyst().as_object().expect("an object") {
        assert_eq!(&made[field], want, "{field}");
    }
    assert_eq!(made["version"], 1);
    assert_eq!(made["organizationId"], t.org.as_str());
    assert_eq!(made["workspaceId"], t.workspace.as_str());
    assert_eq!(made["projectId"], t.project.as_str());
    assert_eq!(made["createdBy"], user.as_str());

    // Stored, not only answered.
    let again = read(&maintainer, &format!("{API}/agent-definitions/{id}")).await;
    assert_eq!(status(&again), 200, "{}", again.text());
    assert_eq!(again.json(), made);
    assert_eq!(stored(&w).await, 1);
    let version = format!("SELECT version::text FROM agent_definition WHERE id = '{id}'");
    assert_eq!(texts(&w.owner, &version).await, ["1"]);

    assert_eq!(audit_total(&w.owner).await, before + 1, "one record");
    let records = audit_of(&w.owner, "agent_definition.created", "success").await;
    let want = (
        Some(user.clone()),
        "user".to_string(),
        Some(id),
        Some(t.org.clone()),
    );
    assert_eq!(records, [want]);

    // Version 1 is counted, not fixed: the same name again is version 2.
    let r = create(&maintainer, &t.project).await;
    assert_eq!(status(&r), 201, "{}", r.text());
    assert_eq!(r.json()["version"], 2);
    w.server.finish().await;
}

/// The agent half of 11A-02: an operator and a viewer of the project get 403 and nothing is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_definitions_are_not_created_by_an_operator_or_a_viewer() {
    let w = world().await;
    let t = tenancy(&w, "a02").await;
    for role in ["operator", "viewer"] {
        let (_, client) = member(&w, &t, &t.project, role, role).await;
        let r = create(&client, &t.project).await;
        assert_eq!(
            refused(&r),
            (403, "auth.forbidden".to_string()),
            "{role}: {}",
            r.text()
        );
        assert_eq!(stored(&w).await, 0, "{role}");
    }
    // Control: the request itself is in order.
    let (_, maintainer) = member(&w, &t, &t.project, "maintainer", "maintainer").await;
    let r = create(&maintainer, &t.project).await;
    assert_eq!(status(&r), 201, "{}", r.text());
    w.server.finish().await;
}

/// The agent half of 11A-03: a project outside the caller's membership is not found, to create in
/// and to read from, by list and by id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_definitions_of_a_project_outside_the_membership_are_not_found() {
    let w = world().await;
    let t = tenancy(&w, "a03").await;
    let other = tenancy(&w, "a03-other").await;
    let (_, owner) = member(&w, &t, &t.project, "owner", "maintainer").await;
    let (_, sibling) = member(&w, &t, &t.sibling, "sibling", "maintainer").await;
    let (_, stranger) = member(&w, &other, &other.project, "stranger", "maintainer").await;
    let r = create(&owner, &t.project).await;
    assert_eq!(status(&r), 201, "{}", r.text());
    let id = r.json()["id"].as_str().expect("an id").to_string();
    let by_id = format!("{API}/agent-definitions/{id}");
    let not_found = (404, "not_found".to_string());

    for (who, client) in [("sibling project", &sibling), ("other org", &stranger)] {
        let r = create(client, &t.project).await;
        assert_eq!(refused(&r), not_found, "{who}: create: {}", r.text());
        let r = read(client, &collection(&t.project)).await;
        assert_eq!(refused(&r), not_found, "{who}: list: {}", r.text());
        let r = read(client, &by_id).await;
        assert_eq!(refused(&r), not_found, "{who}: by id: {}", r.text());
        assert_eq!(stored(&w).await, 1, "{who}");
    }
    // An id that names nothing gets the same answer as a hidden one.
    let nothing = format!("{API}/agent-definitions/{}", uuid::Uuid::now_v7());
    assert_eq!(refused(&read(&owner, &nothing).await), not_found);
    // Control: the member of the project reads both.
    for url in [collection(&t.project), by_id] {
        let r = read(&owner, &url).await;
        assert_eq!(status(&r), 200, "{url}: {}", r.text());
    }
    w.server.finish().await;
}

/// A node of the organization that reports `claude-code` with this health, connected for as long as
/// the session is held.
async fn node_with_health(w: &World, org: &str, health: &str) -> nc::Session {
    admin_member(w, org).await;
    let token = mint(w, &w.admin, "personal", org).await;
    let (node, identity) = enroll_raw(w, &token, health).await;
    let value = json!({
        "frameworkId": "claude-code",
        "implementation": "claude_code",
        "status": health,
        "protocol": "claude-code/stream-json",
        "credentialModes": ["api-key"],
        "capabilities": [],
        "checkedAt": "2026-12-26T00:00:00.000000Z",
        "repoConfigPaths": [],
    });
    let hello = pb::daemon_message::Body::Hello(pb::Hello {
        protocol_version: 1,
        binary_version: env!("CARGO_PKG_VERSION").to_string(),
        boot_id: uuid::Uuid::now_v7().to_string(),
        capabilities: vec![pb::Capability {
            key: "adapter/claude-code".to_owned(),
            value: Some(serde_json::from_value(value).expect("a Value")),
        }],
        capacity: Some(pb::Capacity {
            max_workers: 1,
            ..Default::default()
        }),
        ..Default::default()
    });
    let channel = nc::channel(w.server.node_port(), &ca_pem(w).await, Some(&identity))
        .await
        .expect("an issued certificate");
    let session = nc::Session::open(&channel, vec![hello])
        .await
        .unwrap_or_else(|s| panic!("Connect refused: {:?} {}", s.code(), s.message()));
    let sql = format!(
        "SELECT n.status FROM execution_node n JOIN node_capability c ON c.node_id = n.id
         WHERE n.id = '{node}' AND c.key = 'adapter/claude-code'"
    );
    poll(
        "the node online with its report",
        Duration::from_secs(20),
        || async { texts(&w.owner, &sql).await == ["online"] },
    )
    .await;
    session
}

/// The health of `claude-code` in `GET /agent-frameworks` for this caller.
async fn health_of_claude_code(c: &Client) -> String {
    let r = read(c, &format!("{API}/agent-frameworks")).await;
    assert_eq!(status(&r), 200, "{}", r.text());
    let body: Value = r.json();
    let rows = body["items"].as_array().expect("items");
    let found: Vec<&Value> = rows.iter().filter(|f| f["id"] == "claude-code").collect();
    assert_eq!(found.len(), 1, "{body}");
    found[0]["health"].as_str().expect("a health").to_string()
}

/// 11A-15: the list holds `claude-code` with the health that a node reports, `healthy` or
/// `degraded`; a node of an organization that the caller cannot see changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t11a15_the_framework_list_shows_the_health_from_the_nodes_the_caller_sees() {
    let w = world().await;
    let mut sessions = Vec::new();
    let mut viewers = Vec::new();
    // Two organizations, one node each: the better health of one must not reach the other.
    for health in ["degraded", "healthy"] {
        let org = mk_org(&w.admin, &format!("a15-{health}")).await;
        let (id, client) = w.user(health).await;
        w.grant(&id, &org, None, None, "viewer").await;
        assert_eq!(health_of_claude_code(&client).await, "unknown", "no node");
        sessions.push(node_with_health(&w, &org, health).await);
        viewers.push((health, client));
    }
    for (health, client) in &viewers {
        assert_eq!(health_of_claude_code(client).await, *health);
    }
    // Signed in and a member of nothing: no node to see.
    let (_, nobody) = w.user("nobody").await;
    assert_eq!(health_of_claude_code(&nobody).await, "unknown");
    drop(sessions);
    w.server.finish().await;
}
