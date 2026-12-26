//! WB-011 part A, definitions (task 11A-T4): 11A-01 to 11A-05 and 11A-15, against a real
//! `wb-server serve`. How run: see `b_common/mod.rs`.

mod a_common;
mod b_common;
mod n_common;
mod r_common;
mod support;

use std::time::Duration;

use a_common::{poll, texts};
use b_common::*;
use n_common::world;
use n_common::*;
use r_common::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use support::Client;
use support::node_client as nc;
use wb_proto::pb;

/// Rows of the two definition tables.
async fn stored(w: &World) -> (i64, i64) {
    (
        w.count("SELECT count(*) FROM agent_definition").await,
        w.count("SELECT count(*) FROM workflow_definition").await,
    )
}

/// 11A-01: a maintainer creates `repo-analyst`: 201, stored as version 1, one audit record that
/// names them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t11a01_a_maintainer_creates_an_agent_definition() {
    let w = world().await;
    let t = tenancy(&w, "a01").await;
    let (user, maintainer) = member(&w, &t, &t.project, "maintainer", "maintainer").await;
    let before = audit_total(&w.owner).await;

    let r = post(&maintainer, &agents_of(&t.project), repo_analyst()).await;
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
    assert_eq!(stored(&w).await, (1, 0));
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
    let r = post(&maintainer, &agents_of(&t.project), repo_analyst()).await;
    assert_eq!(status(&r), 201, "{}", r.text());
    assert_eq!(r.json()["version"], 2);
    w.server.finish().await;
}

/// 11A-02: an operator and a viewer of the project get 403 for both definitions and nothing is
/// stored. Per role and kind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t11a02_an_operator_or_a_viewer_creates_no_definition() {
    let w = world().await;
    let t = tenancy(&w, "a02").await;
    let agent = mk_agent(&w.admin, &t.project, repo_analyst()).await;
    let flow = workflow("repo-analysis", vec![task("analyze", &agent, &[])]);
    for role in ["operator", "viewer"] {
        let (_, client) = member(&w, &t, &t.project, role, role).await;
        for (url, request) in [
            (agents_of(&t.project), repo_analyst()),
            (workflows_of(&t.project), flow.clone()),
        ] {
            let r = post(&client, &url, request).await;
            assert_eq!(refused(&r), forbidden(), "{role}: {url}: {}", r.text());
            assert_eq!(stored(&w).await, (1, 0), "{role}: {url}");
        }
    }
    // Control: the requests themselves are in order.
    let (_, maintainer) = member(&w, &t, &t.project, "maintainer", "maintainer").await;
    body(
        &post(&maintainer, &agents_of(&t.project), repo_analyst()).await,
        201,
    );
    body(
        &post(&maintainer, &workflows_of(&t.project), flow).await,
        201,
    );
    w.server.finish().await;
}

/// 11A-03: a project outside the caller's membership is not found, to create in and to read from.
/// Per caller and kind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t11a03_definitions_of_a_project_outside_the_membership_are_not_found() {
    let w = world().await;
    let t = tenancy(&w, "a03").await;
    let other = tenancy(&w, "a03-other").await;
    let (_, owner) = member(&w, &t, &t.project, "owner", "maintainer").await;
    let (_, sibling) = member(&w, &t, &t.sibling, "sibling", "maintainer").await;
    let (_, stranger) = member(&w, &other, &other.project, "stranger", "maintainer").await;
    let id = mk_agent(&owner, &t.project, repo_analyst()).await;
    let flow = workflow("repo-analysis", vec![task("analyze", &id, &[])]);
    body(
        &post(&owner, &workflows_of(&t.project), flow.clone()).await,
        201,
    );
    let by_id = format!("{API}/agent-definitions/{id}");

    for (who, client) in [("sibling project", &sibling), ("other org", &stranger)] {
        for (url, request) in [
            (agents_of(&t.project), repo_analyst()),
            (workflows_of(&t.project), flow.clone()),
        ] {
            let r = post(client, &url, request).await;
            assert_eq!(
                refused(&r),
                not_found(),
                "{who}: create {url}: {}",
                r.text()
            );
            let r = read(client, &url).await;
            assert_eq!(refused(&r), not_found(), "{who}: list {url}: {}", r.text());
        }
        let r = read(client, &by_id).await;
        assert_eq!(refused(&r), not_found(), "{who}: by id: {}", r.text());
        assert_eq!(stored(&w).await, (1, 1), "{who}");
    }
    // An id that names nothing gets the same answer as a hidden one.
    let nothing = format!("{API}/agent-definitions/{}", uuid::Uuid::now_v7());
    assert_eq!(refused(&read(&owner, &nothing).await), not_found());
    // Control: the member of the project reads all.
    for url in [agents_of(&t.project), workflows_of(&t.project), by_id] {
        body(&read(&owner, &url).await, 200);
    }
    w.server.finish().await;
}

/// 11A-04: `repo-analysis` v1, one idempotent task `analyze` that requires `report.md`, on an agent
/// with an output schema: 201 and stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t11a04_a_workflow_definition_of_one_task_is_stored() {
    let w = world().await;
    let t = tenancy(&w, "a04").await;
    let (user, maintainer) = member(&w, &t, &t.project, "maintainer", "maintainer").await;
    let agent = mk_agent(&maintainer, &t.project, repo_analyst()).await;
    let request = workflow(
        "repo-analysis",
        vec![json!({
            "taskKey": "analyze",
            "agentDefinitionId": agent,
            "idempotent": true,
            "requiredEvidence": ["report.md"],
        })],
    );
    let made = body(
        &post(&maintainer, &workflows_of(&t.project), request).await,
        201,
    );
    assert_eq!(made["name"], "repo-analysis");
    assert_eq!(made["version"], 1);
    assert_eq!(made["projectId"], t.project.as_str());
    assert_eq!(made["createdBy"], user.as_str());
    let task = &made["spec"]["tasks"][0];
    assert_eq!(task["taskKey"], "analyze");
    assert_eq!(task["agentDefinitionId"], agent.as_str());
    assert_eq!(task["idempotent"], true);
    assert_eq!(task["requiredEvidence"], json!(["report.md"]));
    // The request left it out: what is stored is the typed spec, not the bytes of the request.
    assert_eq!(task["dependsOn"], json!([]));

    // ADR-0035 point 5: the hash is the SHA-256 of the JSON of that stored spec.
    let column = |name: &str| format!("SELECT {name} FROM workflow_definition");
    let spec = texts(&w.owner, &column("spec::text")).await.pop();
    let spec: Value = serde_json::from_str(&spec.expect("the spec")).expect("JSON");
    assert_eq!(spec, made["spec"]);
    let want: String = Sha256::digest(serde_json::to_vec(&spec).expect("JSON"))
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(texts(&w.owner, &column("spec_sha256")).await, [want]);

    let list = body(&read(&maintainer, &workflows_of(&t.project)).await, 200);
    assert_eq!(list["items"], json!([made]));
    assert_eq!(stored(&w).await, (1, 1));
    let records = audit_of(&w.owner, "workflow_definition.created", "success").await;
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0].0.as_deref(), Some(user.as_str()));
    w.server.finish().await;
}

/// 11A-05: a cycle, a duplicate `taskKey` or an unknown agent answers 422 and nothing is stored.
/// Per case; also the other refusals of WB-011-tasks 2.2.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t11a05_a_definition_that_cannot_run_is_refused_with_422() {
    let w = world().await;
    let t = tenancy(&w, "a05").await;
    let agent = mk_agent(&w.admin, &t.project, repo_analyst()).await;
    let elsewhere = mk_agent(&w.admin, &t.sibling, repo_analyst()).await;
    let unknown = uuid::Uuid::now_v7().to_string();
    let with = |extra: Value| {
        let mut one = task("a", &agent, &[]);
        for (k, v) in extra.as_object().expect("an object") {
            one[k] = v.clone();
        }
        vec![one]
    };
    let cases = [
        (
            "cycle",
            vec![task("a", &agent, &["b"]), task("b", &agent, &["a"])],
            "spec.tasks[0].dependsOn",
        ),
        (
            "a task that depends on itself",
            vec![task("a", &agent, &["a"])],
            "spec.tasks[0].dependsOn",
        ),
        (
            "duplicate key",
            vec![task("a", &agent, &[]), task("a", &agent, &[])],
            "spec.tasks[1].taskKey",
        ),
        (
            "unknown agent",
            vec![task("a", &unknown, &[])],
            "spec.tasks[0].agentDefinitionId",
        ),
        (
            "agent of another project",
            vec![task("a", &elsewhere, &[])],
            "spec.tasks[0].agentDefinitionId",
        ),
        ("empty list", vec![], "spec.tasks"),
        (
            "unknown dependency",
            vec![task("a", &agent, &["zz"])],
            "spec.tasks[0].dependsOn",
        ),
        (
            "approval not below the timeout",
            with(json!({"timeoutMs": 1000, "approval": {"timeoutMs": 1000}})),
            "spec.tasks[0].approval.timeoutMs",
        ),
        (
            "retry of a task that is not idempotent",
            with(json!({"retry": {"framework": {"maxRetries": 1}}})),
            "spec.tasks[0].retry.framework.maxRetries",
        ),
    ];
    for (case, tasks, field) in cases {
        let r = post(&w.admin, &workflows_of(&t.project), workflow("wf", tasks)).await;
        assert_eq!(
            refused(&r),
            (422, "input.unprocessable".to_string()),
            "{case}: {}",
            r.text()
        );
        let got: Value = r.json();
        let got = got["error"]["field"].as_str().unwrap_or_default();
        assert_eq!(got, field, "{case}");
        assert_eq!(stored(&w).await.1, 0, "{case}");
    }
    // Control: the two tasks in a line are accepted.
    let line = vec![task("a", &agent, &[]), task("b", &agent, &["a"])];
    body(
        &post(&w.admin, &workflows_of(&t.project), workflow("wf", line)).await,
        201,
    );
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
