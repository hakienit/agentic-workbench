//! WB-011 part A, submit and the run record (task 11A-T4): 11A-06 to 11A-14, against a real
//! `wb-server serve`. No node takes part: a valid run waits for one with a queued execution.
//! How run: see `b_common/mod.rs`.

mod a_common;
mod b_common;
mod r_common;
mod support;

use a_common::texts;
use b_common::*;
use r_common::*;
use serde_json::{Value, json};
use support::{Client, Response};
use wb_domain::ids::SecretRefId;
use wb_domain::policy::PolicySnapshot;

const KEY: &str = "Idempotency-Key";

/// A server that lets an `api-key` run pass Validating: the relay switch on, or off.
async fn relay_world(relay: bool) -> World {
    let switch = if relay { "true" } else { "false" };
    let w = world_with(|o| o.env("WB_API_KEY_RELAY_VERIFIED", switch)).await;
    add_key(&w, "anthropic", "k", 0, false).await;
    w
}

/// An installation key of the provider, created this many days ago. Its bytes are a placeholder
/// that nothing opens.
async fn add_key(w: &World, provider: &str, name: &str, days: u32, disabled: bool) -> uuid::Uuid {
    let id = uuid::Uuid::now_v7();
    let disabled_at = if disabled { "now()" } else { "NULL" };
    let sql = format!(
        "INSERT INTO secret_ref (id, purpose, provider, name, ciphertext, wrapped_dek, key_id,
                                 created_by, created_at, disabled_at)
         VALUES ('{id}', 'model_api_key', '{provider}', '{name}', '\\x00', '\\x00', 'k', '{}',
                 now() - interval '{days} days', {disabled_at})",
        w.admin_id
    );
    w.owner.batch_execute(&sql).await.expect("the key");
    id
}

/// A tenancy with one agent that reads files, and a workflow of these task keys, each depending on
/// the one before it.
struct Ready {
    t: Tenancy,
    agent: String,
    definition: String,
}

async fn ready(w: &World, slug: &str, keys: &[&str]) -> Ready {
    let t = tenancy(w, slug).await;
    let mut agent = repo_analyst();
    agent["tools"] = json!(["fs.read"]);
    let agent = mk_agent(&w.admin, &t.project, agent).await;
    let definition = mk_workflow(w, &t, "wf", &agent, keys).await;
    Ready {
        t,
        agent,
        definition,
    }
}

async fn mk_workflow(w: &World, t: &Tenancy, name: &str, agent: &str, keys: &[&str]) -> String {
    let tasks = keys
        .iter()
        .enumerate()
        .map(|(i, key)| task(key, agent, if i == 0 { &[] } else { &keys[i - 1..i] }))
        .collect();
    let request = workflow(name, tasks);
    id_of(&body(
        &post(&w.admin, &workflows_of(&t.project), request).await,
        201,
    ))
}

fn runs_of(project: &str) -> String {
    format!("{API}/projects/{project}/workflow-runs")
}

fn run_url(run: &str) -> String {
    format!("{API}/workflow-runs/{run}")
}

/// A submit with this key and these bytes as its body.
async fn submit_raw(c: &Client, project: &str, key: &str, bytes: &str) -> Response {
    c.request("POST", &runs_of(project))
        .header(KEY, key)
        .header("content-type", "application/json")
        .body(bytes.as_bytes())
        .send()
        .await
}

async fn submit(c: &Client, r: &Ready, key: &str) -> Response {
    let request = json!({"workflowDefinitionId": r.definition, "inputs": {"repo": "r", "n": 1}});
    submit_raw(c, &r.t.project, key, &request.to_string()).await
}

/// Submits the definition with no inputs; the run must start. Returns its first execution.
async fn start(w: &World, t: &Tenancy, key: &str, definition: &str) -> Value {
    let request = json!({"workflowDefinitionId": definition, "inputs": {}});
    let answer = submit_raw(&w.admin, &t.project, key, &request.to_string()).await;
    let run = body(&answer, 202);
    assert_eq!(run["state"], "running", "{key}: {run}");
    let got = body(&read(&w.admin, &run_url(&id_of(&run))).await, 200);
    got["tasks"][0]["executions"][0].clone()
}

/// The stored input of the execution, and the policy snapshot it holds.
async fn stored_execution(w: &World, execution: &Value) -> (Value, PolicySnapshot) {
    let sql = format!(
        "SELECT ARRAY[e.input::text, s.content::text] FROM agent_execution e
         JOIN execution_policy_snapshot s ON s.id = e.policy_snapshot_id WHERE e.id = '{}'",
        id_of(execution)
    );
    let row = w.owner.query_one(&sql, &[]).await.expect("the execution");
    let both: Vec<String> = row.get(0);
    (
        serde_json::from_str(&both[0]).expect("JSON"),
        PolicySnapshot::from_json(both[1].as_bytes()).expect("a snapshot of C4"),
    )
}

async fn runs(w: &World) -> i64 {
    w.count("SELECT count(*) FROM workflow_run").await
}

/// Executions and policy snapshots of the run.
async fn executions(w: &World, run: &str) -> i64 {
    let sql = format!(
        "SELECT count(*) FROM agent_execution e JOIN workflow_task t ON t.id = e.task_id
         WHERE t.run_id = '{run}'"
    );
    w.count(&sql).await
}

/// The stored run, all of it, as one text.
async fn stored_run(w: &World, run: &str) -> Vec<String> {
    let sql = format!("SELECT row_to_json(r)::text FROM workflow_run r WHERE id = '{run}'");
    texts(&w.owner, &sql).await
}

/// 11A-06: the same request with the same key returns the same run, and one run exists. The same
/// body written another way is the same body; another user takes nothing over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t11a06_the_same_key_and_body_returns_the_first_run() {
    let w = relay_world(true).await;
    let r = ready(&w, "a06", &["analyze"]).await;
    let (first_user, first) = member(&w, &r.t, &r.t.project, "operator", "operator").await;
    let (_, second) = member(&w, &r.t, &r.t.project, "maintainer", "maintainer").await;
    let run = id_of(&body(&submit(&first, &r, "k1").await, 202));
    let rewritten = format!(
        "{{ \"inputs\" : {{\"n\": 1.0, \"repo\": \"r\"}},\n \"workflowDefinitionId\": \"{}\" }}",
        r.definition
    );
    for (who, answer) in [
        ("the same request", submit(&first, &r, "k1").await),
        (
            "keys in another order, 1.0 for 1",
            submit_raw(&first, &r.t.project, "k1", &rewritten).await,
        ),
        ("another user", submit(&second, &r, "k1").await),
    ] {
        let again = body(&answer, 202);
        assert_eq!(id_of(&again), run, "{who}");
        assert_eq!(again["submittedBy"], first_user.as_str(), "{who}");
        assert_eq!(runs(&w).await, 1, "{who}");
    }
    assert_eq!(executions(&w, &run).await, 1);
    w.server.finish().await;
}

/// 11A-07: the same key with another body is 409 on the key; no second run, the first unchanged.
/// Per case: other inputs, another definition.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t11a07_the_same_key_with_another_body_is_a_conflict() {
    let w = relay_world(true).await;
    let r = ready(&w, "a07", &["analyze"]).await;
    let other = mk_workflow(&w, &r.t, "other", &r.agent, &["analyze"]).await;
    let run = id_of(&body(&submit(&w.admin, &r, "k1").await, 202));
    let before = stored_run(&w, &run).await;
    let inputs = json!({"repo": "r", "n": 1});
    for (case, request) in [
        (
            "other inputs",
            json!({"workflowDefinitionId": r.definition, "inputs": {"repo": "r", "n": "1"}}),
        ),
        (
            "another definition",
            json!({"workflowDefinitionId": other, "inputs": inputs}),
        ),
    ] {
        let answer = submit_raw(&w.admin, &r.t.project, "k1", &request.to_string()).await;
        assert_eq!(
            refused(&answer),
            (409, "conflict.duplicate".to_string()),
            "{case}: {}",
            answer.text()
        );
        assert_eq!(answer.json()["error"]["field"], KEY, "{case}");
        assert_eq!(runs(&w).await, 1, "{case}");
        assert_eq!(stored_run(&w, &run).await, before, "{case}");
    }
    w.server.finish().await;
}

/// 11A-08: two submits with one key at the same moment make one run. 20 times.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t11a08_two_submits_with_one_key_at_the_same_moment_make_one_run() {
    let w = relay_world(true).await;
    let r = ready(&w, "a08", &["analyze"]).await;
    for n in 1..=20 {
        let key = format!("k{n}");
        let (a, b) = tokio::join!(submit(&w.admin, &r, &key), submit(&w.admin, &r, &key));
        let (a, b) = (body(&a, 202), body(&b, 202));
        assert_eq!(id_of(&a), id_of(&b), "round {n}");
        assert_eq!(runs(&w).await, n, "round {n}");
        assert_eq!(executions(&w, &id_of(&a)).await, 1, "round {n}");
    }
    w.server.finish().await;
}

/// 11A-09: after a valid submit the run waits for an execution, one task runs, its execution is
/// queued, and the run stream holds the events of `docs/p0/05` section 12.1 in order.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t11a09_a_valid_submit_queues_one_execution_and_records_the_steps_in_order() {
    let w = relay_world(true).await;
    // `verify` depends on `analyze`: it is created and waits.
    let r = ready(&w, "a09", &["analyze", "verify"]).await;
    let run = id_of(&body(&submit(&w.admin, &r, "k1").await, 202));
    let got = body(&read(&w.admin, &run_url(&run)).await, 200);
    assert_eq!(got["state"], "running", "{got}");
    assert_eq!(got["subState"], "waiting_for_execution");
    let tasks = got["tasks"].as_array().expect("tasks");
    let state = |key: &str| {
        let found = tasks.iter().find(|t| t["taskKey"] == key);
        found.unwrap_or_else(|| panic!("no task {key}: {got}"))
    };
    let (analyze, verify) = (state("analyze"), state("verify"));
    assert_eq!(analyze["state"], "running");
    assert_eq!(verify["state"], "pending");
    assert_eq!(verify["executions"], json!([]));
    let execution = &analyze["executions"][0];
    assert_eq!(analyze["executions"].as_array().map(Vec::len), Some(1));
    assert_eq!(execution["state"], "queued");
    assert_eq!(execution["fence"], 0);
    assert_eq!(execution["attempt"], 0);

    let url = format!("{}/events", run_url(&run));
    let events = body(&read(&w.admin, &url).await, 200);
    let events = events["items"].as_array().expect("items");
    let id = |t: &Value| t["id"].clone();
    let got: Vec<Value> = events
        .iter()
        .map(|e| {
            let p = &e["payload"];
            let what = match e["eventType"].as_str() {
                Some("TASK_CREATED") => json!([p["taskKey"]]),
                Some("WORKFLOW_TASK_STATE_CHANGED") => json!([p["to"], p["taskId"]]),
                _ => json!([p["to"], p["subState"]]),
            };
            json!([e["eventType"], what])
        })
        .collect();
    let run_to = |to: &str, sub: Value| json!(["WORKFLOW_RUN_STATE_CHANGED", [to, sub]]);
    let task_to = |to: &str, t: &Value| json!(["WORKFLOW_TASK_STATE_CHANGED", [to, id(t)]]);
    let want = vec![
        run_to("created", Value::Null),
        run_to("validating", Value::Null),
        run_to("ready", Value::Null),
        run_to("running", Value::Null),
        json!(["TASK_CREATED", ["analyze"]]),
        json!(["TASK_CREATED", ["verify"]]),
        task_to("pending", analyze),
        task_to("pending", verify),
        task_to("running", analyze),
        run_to("running", json!("waiting_for_execution")),
    ];
    assert_eq!(got, want);
    for (n, e) in events.iter().enumerate() {
        assert_eq!(e["sequence"], n + 1, "{e}");
        assert_eq!(e["correlationId"], run.as_str(), "{e}");
    }
    assert_eq!(events[8]["payload"]["executionId"], execution["id"]);
    w.server.finish().await;
}

/// 11A-10: the execution holds one frozen policy snapshot with its hash, ids and submitter, and a
/// new version of the agent does not change it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t11a10_the_execution_holds_one_frozen_policy_snapshot() {
    let w = relay_world(true).await;
    let r = ready(&w, "a10", &["analyze"]).await;
    let (user, operator) = member(&w, &r.t, &r.t.project, "operator", "operator").await;
    let run = id_of(&body(&submit(&operator, &r, "k1").await, 202));
    let got = body(&read(&operator, &run_url(&run)).await, 200);
    let execution = id_of(&got["tasks"][0]["executions"][0]);

    let sql = format!(
        "SELECT s.content::text FROM execution_policy_snapshot s
         JOIN agent_execution e ON e.policy_snapshot_id = s.id WHERE e.id = '{execution}'"
    );
    let stored = texts(&w.owner, &sql).await;
    assert_eq!(stored.len(), 1, "{stored:?}");
    let count = "SELECT count(*) FROM execution_policy_snapshot";
    assert_eq!(w.count(count).await, 1);
    let snapshot = PolicySnapshot::from_json(stored[0].as_bytes()).expect("a snapshot of C4");
    assert!(snapshot.hash_matches(), "the hash is not of the content");
    let content: Value = serde_json::from_str(&stored[0]).expect("JSON");
    assert_eq!(content["submitterUserId"], user.as_str());
    assert_eq!(content["agentExecutionId"], execution.as_str());
    // The snapshot names the scopes it was frozen from (docs/p0/08 section 3, `sources`).
    let sources = content["sources"].as_array().expect("sources");
    for (scope, want) in [
        ("org", &r.t.org),
        ("workspace", &r.t.workspace),
        ("project", &r.t.project),
        ("agent", &r.agent),
    ] {
        let ids: Vec<&Value> = sources
            .iter()
            .filter(|s| s["scope"] == scope)
            .map(|s| &s["id"])
            .collect();
        assert_eq!(ids, [want.as_str()], "{scope}");
    }
    // The column beside the content holds the same hash, without the name of the algorithm.
    let column = format!(
        "SELECT s.content_sha256 FROM execution_policy_snapshot s
         JOIN agent_execution e ON e.policy_snapshot_id = s.id WHERE e.id = '{execution}'"
    );
    let column = texts(&w.owner, &column).await.pop().expect("the column");
    assert_eq!(format!("sha256:{column}"), snapshot.hash);

    // And the rows that hold it carry the same ids.
    let row = format!(
        "SELECT concat_ws(' ', s.organization_id, s.project_id, e.organization_id,
                          e.workspace_id, e.project_id)
         FROM execution_policy_snapshot s
         JOIN agent_execution e ON e.policy_snapshot_id = s.id WHERE e.id = '{execution}'"
    );
    let Tenancy {
        org,
        workspace,
        project,
        ..
    } = &r.t;
    let want = format!("{org} {project} {org} {workspace} {project}");
    assert_eq!(texts(&w.owner, &row).await, [want]);

    let input = format!("SELECT input::text FROM agent_execution WHERE id = '{execution}'");
    let before = texts(&w.owner, &input).await;
    let mut second = repo_analyst();
    second["tools"] = json!(["fs.write"]);
    second["promptTemplate"] = json!("Another prompt.");
    let made = body(&post(&w.admin, &agents_of(&r.t.project), second).await, 201);
    assert_eq!(made["version"], 2);
    assert_eq!(texts(&w.owner, &sql).await, stored);
    assert_eq!(texts(&w.owner, &input).await, before);
    w.server.finish().await;
}

/// The run that a submit made failed validation with this code, and nothing of an execution exists.
async fn failed_with(w: &World, answer: &Response, code: &str) {
    let run = body(answer, 202);
    assert_eq!(run["state"], "failed", "{run}");
    assert_eq!(run["failure"]["code"], code, "{run}");
    assert_eq!(executions(w, &id_of(&run)).await, 0, "{run}");
}

/// 11A-11: a request wider than a ceiling, or a credential mode that the installation switched
/// off, ends the run `failed` with a `validation.*` code and no execution. Per case, each with the
/// valid submit as control.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t11a11_a_run_that_fails_validation_has_no_execution() {
    // A tool of the agent that the organization does not allow.
    let w = relay_world(true).await;
    let r = ready(&w, "a11", &["analyze"]).await;
    let control = body(&submit(&w.admin, &r, "control").await, 202);
    assert_eq!(control["state"], "running", "{control}");
    let sql = format!(
        "UPDATE organization SET default_policy = '{{\"tools\": {{\"allow\": [\"fs.write\"]}}}}'
         WHERE id = '{}'",
        r.t.org
    );
    w.owner.batch_execute(&sql).await.expect("the policy");
    let answer = submit(&w.admin, &r, "wider").await;
    failed_with(&w, &answer, "validation.policy_ceiling").await;
    assert_eq!(w.count("SELECT count(*) FROM agent_execution").await, 1);
    w.server.finish().await;

    // The relay switch off, with a submitter who may not write secrets.
    for relay in [true, false] {
        let w = relay_world(relay).await;
        let r = ready(&w, "a11", &["analyze"]).await;
        let (_, operator) = member(&w, &r.t, &r.t.project, "operator", "operator").await;
        let answer = submit(&operator, &r, "k1").await;
        if relay {
            assert_eq!(body(&answer, 202)["state"], "running", "control");
        } else {
            failed_with(&w, &answer, "validation.credential_mode").await;
            assert_eq!(w.count("SELECT count(*) FROM agent_execution").await, 0);
        }
        w.server.finish().await;
    }
}

/// 11A-12: an allowed argv with a space in a word is left out of the projection and the run record
/// names it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t11a12_the_run_record_names_the_shell_entry_that_was_left_out() {
    let w = relay_world(true).await;
    let t = tenancy(&w, "a12").await;
    let sql = format!(
        "UPDATE organization SET default_policy = '{{\"shell\": {{\"mode\": \"allowlist\"}}}}'
         WHERE id = '{}'",
        t.org
    );
    w.owner.batch_execute(&sql).await.expect("the policy");
    let spaced = json!(["echo", "two words"]);
    // The control has no such entry: its record names nothing.
    for (name, allow, left_out) in [
        (
            "spaced",
            json!([["git", "status"], spaced]),
            json!([spaced]),
        ),
        ("plain", json!([["git", "status"]]), Value::Null),
    ] {
        let mut agent = repo_analyst();
        agent["name"] = json!(name);
        agent["tools"] = json!(["fs.read", "shell.exec"]);
        agent["defaultPolicy"] = json!({"shell": {"mode": "allowlist", "allow": allow}});
        let agent = mk_agent(&w.admin, &t.project, agent).await;
        let definition = mk_workflow(&w, &t, name, &agent, &["analyze"]).await;
        let execution = start(&w, &t, name, &definition).await;
        assert_eq!(
            execution["leftOutShellCommands"], left_out,
            "{name}: {execution}"
        );
        // What the worker gets: an empty projection, or one that keeps the spaced entry, would
        // still pass the check above.
        let (input, _) = stored_execution(&w, &execution).await;
        let tools = input["tools"].as_array().expect("tools");
        assert!(
            tools.iter().any(|tool| tool["name"] == "fs.read"),
            "{name}: {input}"
        );
        let shell: Vec<&Value> = input["permissions"]
            .as_array()
            .expect("permissions")
            .iter()
            .filter(|p| p["resource"] == "shell")
            .collect();
        let want = json!(
            {"resource": "shell", "target": "git status", "access": "execute", "effect": "allow"}
        );
        assert_eq!(shell, [&want], "{name}: {input}");
    }
    w.server.finish().await;
}

/// The stored input holds the smaller of the timeout of the task and the wall clock of the snapshot,
/// and the wall clock when the task sets none. No criterion id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_input_timeout_is_the_smaller_of_the_task_and_the_wall_clock() {
    let w = relay_world(true).await;
    let t = tenancy(&w, "timeout").await;
    // The wall clock is in whole seconds, so 1500 ms under a wall clock of 2 s is the task's value.
    for (name, agent_seconds, task_ms, clock_seconds, want_ms) in [
        ("task-smaller", None, Some(1500), 2, 1500),
        ("clock-smaller", Some(60), Some(90_000), 60, 60_000),
        ("unset", Some(60), None, 60, 60_000),
        ("unset-baseline", None, None, 3600, 3_600_000),
    ] {
        let mut agent = repo_analyst();
        agent["name"] = json!(name);
        if let Some(seconds) = agent_seconds {
            agent["defaultPolicy"] = json!({"limits": {"wallClockSeconds": seconds}});
        }
        let agent = mk_agent(&w.admin, &t.project, agent).await;
        let mut only = task("analyze", &agent, &[]);
        if let Some(ms) = task_ms {
            only["timeoutMs"] = json!(ms);
        }
        let request = workflow(name, vec![only]);
        let made = post(&w.admin, &workflows_of(&t.project), request).await;
        let definition = id_of(&body(&made, 201));
        let execution = start(&w, &t, name, &definition).await;
        let (input, snapshot) = stored_execution(&w, &execution).await;
        assert_eq!(snapshot.limits.wall_clock_seconds, clock_seconds, "{name}");
        assert_eq!(input["timeoutMs"], want_ms, "{name}: {input}");
    }
    w.server.finish().await;
}

/// The snapshot names the oldest enabled installation key of the provider. No criterion id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_snapshot_names_the_oldest_enabled_key_of_the_provider() {
    let w = relay_world(true).await;
    let r = ready(&w, "keys", &["analyze"]).await;
    // Added after the key of `relay_world`, so its id is larger: only `created_at` can pick it.
    let oldest = add_key(&w, "anthropic", "oldest", 2, false).await;
    add_key(&w, "anthropic", "disabled", 3, true).await;
    add_key(&w, "openai", "other-provider", 4, false).await;
    let execution = start(&w, &r.t, "k1", &r.definition).await;
    let (_, snapshot) = stored_execution(&w, &execution).await;
    assert_eq!(
        snapshot.credential.secret_ref,
        Some(SecretRefId::from_uuid(oldest))
    );
    w.server.finish().await;
}

/// 11A-13: a viewer who submits gets 403, the refusal is audited and no run exists.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t11a13_a_viewer_cannot_submit_and_the_refusal_is_audited() {
    let w = relay_world(true).await;
    let r = ready(&w, "a13", &["analyze"]).await;
    let (user, viewer) = member(&w, &r.t, &r.t.project, "viewer", "viewer").await;
    let answer = submit(&viewer, &r, "k1").await;
    assert_eq!(refused(&answer), forbidden(), "{}", answer.text());
    assert_eq!(runs(&w).await, 0);
    let records = audit_of(&w.owner, "run.submitted", "denied").await;
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0].0.as_deref(), Some(user.as_str()));
    assert!(
        audit_of(&w.owner, "run.submitted", "success")
            .await
            .is_empty()
    );
    w.server.finish().await;
}

/// 11A-14: outside the membership there is no project to submit to and no run to read, nor its
/// events or evidence. Per caller and request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t11a14_a_run_outside_the_membership_is_not_found() {
    let w = relay_world(true).await;
    let r = ready(&w, "a14", &["analyze"]).await;
    let other = tenancy(&w, "a14-other").await;
    let (_, owner) = member(&w, &r.t, &r.t.project, "owner", "maintainer").await;
    let (_, sibling) = member(&w, &r.t, &r.t.sibling, "sibling", "maintainer").await;
    let (_, stranger) = member(&w, &other, &other.project, "stranger", "maintainer").await;
    let run = id_of(&body(&submit(&owner, &r, "k1").await, 202));
    let base = run_url(&run);
    let urls = [
        base.clone(),
        format!("{base}/events"),
        format!("{base}/evidence"),
    ];
    for (who, client) in [("sibling project", &sibling), ("other org", &stranger)] {
        let answer = submit(client, &r, "k2").await;
        assert_eq!(refused(&answer), not_found(), "{who}: {}", answer.text());
        assert_eq!(runs(&w).await, 1, "{who}");
        for url in &urls {
            let answer = read(client, url).await;
            assert_eq!(refused(&answer), not_found(), "{who}: {url}");
        }
    }
    // An id that names nothing gets the same answer as a hidden one.
    let nothing = run_url(&uuid::Uuid::now_v7().to_string());
    assert_eq!(refused(&read(&owner, &nothing).await), not_found());
    // Control: the member reads all three.
    for url in &urls {
        body(&read(&owner, url).await, 200);
    }
    w.server.finish().await;
}

/// A workflow of one task. The agent's own policy asks `memory_mb`, the task's `timeoutMs` is the
/// wall clock; `None` asks nothing. Its name is unique, so a test may call it again.
async fn limited(
    w: &World,
    t: &Tenancy,
    name: &str,
    memory_mb: Option<u64>,
    ms: Option<u64>,
) -> String {
    let mut agent = repo_analyst();
    agent["name"] = json!(name);
    if let Some(memory_mb) = memory_mb {
        agent["defaultPolicy"] = json!({"limits": {"memoryMb": memory_mb}});
    }
    let agent = mk_agent(&w.admin, &t.project, agent).await;
    let mut only = task("analyze", &agent, &[]);
    if let Some(ms) = ms {
        only["timeoutMs"] = json!(ms);
    }
    let made = post(
        &w.admin,
        &workflows_of(&t.project),
        workflow(name, vec![only]),
    )
    .await;
    id_of(&body(&made, 201))
}

/// 12B-23: a request above the installation maximum (3,600 s and 4,096 MB) ends the run `failed`
/// with `validation.policy_ceiling` that names the field, and no execution and no snapshot exist.
/// Per case: one millisecond above the wall clock (the `timeoutMs` of the task), one MB above the
/// memory (the policy of the agent). One field in each request: the agent is checked first, so a
/// request with both would never show the time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t12b23_a_request_above_the_installation_maximum_fails_validation_naming_the_field() {
    let w = relay_world(true).await;
    let t = tenancy(&w, "b23").await;
    // The whole message: the field, who asked, and no user data (no name, id or value).
    let text = |field: &str, who: &str| {
        format!("{field} of the {who} is wider than the installation ceiling")
    };
    for (case, memory_mb, ms, want) in [
        (
            "3,600,001 ms",
            None,
            Some(3_600_001),
            text("limits.wallClockSeconds", "task"),
        ),
        (
            "4097 MB",
            Some(4097),
            None,
            text("limits.memoryMb", "agent"),
        ),
    ] {
        let key = case.replace([',', ' '], "-");
        let definition = limited(&w, &t, &key, memory_mb, ms).await;
        let request = json!({"workflowDefinitionId": definition, "inputs": {}});
        let answer = submit_raw(&w.admin, &t.project, &key, &request.to_string()).await;
        failed_with(&w, &answer, "validation.policy_ceiling").await;
        let run = body(&answer, 202);
        assert_eq!(run["failure"]["message"], want.as_str(), "{case}: {run}");
        // The same run, read again.
        let got = body(&read(&w.admin, &run_url(&id_of(&run))).await, 200);
        assert_eq!(got["state"], "failed", "{case}: {got}");
        assert_eq!(got["failure"], run["failure"], "{case}");
    }
    for table in ["agent_execution", "execution_policy_snapshot"] {
        let rows = w.count(&format!("SELECT count(*) FROM {table}")).await;
        assert_eq!(rows, 0, "{table}");
    }
    w.server.finish().await;
}

/// 12B-25a: exactly the maximum is accepted (control of 12B-23): the run is accepted and has an
/// execution whose frozen snapshot holds the value, and no `validation.policy_ceiling` is written.
/// Per case: 3,600,000 ms, 4096 MB, both. The maximum is also the baseline, so the snapshot alone
/// would hold it if the request were dropped: only the stored input of the time case, which holds
/// the task's `timeoutMs`, shows that the request was read. A dropped memory request cannot be told
/// from an accepted one here; what proves the memory side is `t12b23_` (4097 refused).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t12b25a_a_request_exactly_at_the_installation_maximum_is_accepted() {
    let w = relay_world(true).await;
    let t = tenancy(&w, "b25a").await;
    for (case, memory_mb, ms) in [
        ("3,600,000 ms", None, Some(3_600_000)),
        ("4096 MB", Some(4096), None),
        ("both", Some(4096), Some(3_600_000)),
    ] {
        let key = case.replace([',', ' '], "-");
        let definition = limited(&w, &t, &key, memory_mb, ms).await;
        let execution = start(&w, &t, &key, &definition).await;
        let (input, snapshot) = stored_execution(&w, &execution).await;
        assert_eq!(snapshot.limits.wall_clock_seconds, 3600, "{case}");
        assert_eq!(snapshot.limits.memory_mb, 4096, "{case}");
        if ms.is_some() {
            assert_eq!(input["timeoutMs"], 3_600_000, "{case}: {input}");
        }
        assert_eq!(execution["state"], "queued", "{case}: {execution}");
    }
    let sql = "SELECT count(*) FROM workflow_run WHERE failure IS NOT NULL";
    assert_eq!(w.count(sql).await, 0);
    assert_eq!(w.count("SELECT count(*) FROM agent_execution").await, 3);
    w.server.finish().await;
}
