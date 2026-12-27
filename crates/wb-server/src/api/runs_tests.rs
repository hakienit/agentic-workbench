//! Tests of the workflow definitions and the run record (WB-011 11A-T3). Each test has its own
//! migrated database (`TestDb`), the real `freeze`, and the native backend with the relay switch on.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::middleware::{self, Next};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;
use wb_store::Db;
use wb_workflow::backend::{SubmitRun, WorkflowBackend, WorkflowError};
use wb_workflow::native::{Error, NativeBackend, NewDefinition};

use crate::api::mounts;
use crate::api::state::testing::{body_json, config};
use crate::api::state::{AppState, Caller};
use crate::node_gateway::testing::TestDb;

struct World {
    db: TestDb,
    state: AppState,
    org: Uuid,
    workspace: Uuid,
    project: Uuid,
    /// An agent of `project` with `fs.read`.
    agent: Uuid,
    /// An agent of `project` that asks for `shell.exec`, which the baseline closes.
    shell_agent: Uuid,
    /// The admin of the organization.
    caller: Caller,
}

/// Three keys of the installation for `anthropic`: the oldest is disabled, then two enabled. The
/// one that a snapshot names is `KEY_CHOSEN`, the oldest enabled one.
const KEY_DISABLED: u128 = 0xa1;
const KEY_CHOSEN: u128 = 0xa2;
const KEY_LATER: u128 = 0xa3;

async fn world_with(relay: bool, keys: bool) -> World {
    let db = TestDb::create().await;
    let (org, caller) = db.org_and_user("admin", false).await;
    let (workspace, project) = (Uuid::now_v7(), Uuid::now_v7());
    let c = db.sql().await;
    c.execute(
        "INSERT INTO workspace (id, organization_id, slug, name) VALUES ($1, $2, 'w', 'W')",
        &[&workspace, &org],
    )
    .await
    .expect("workspace");
    c.execute(
        "INSERT INTO project (id, organization_id, workspace_id, slug, name, created_by)
         VALUES ($1, $2, $3, 'p', 'P', $4)",
        &[&project, &org, &workspace, &caller.user_id],
    )
    .await
    .expect("project");
    let (agent, shell_agent) = (Uuid::now_v7(), Uuid::now_v7());
    for (id, name, tools) in [
        (agent, "reader", json!(["fs.read"])),
        (shell_agent, "shell", json!(["shell.exec"])),
    ] {
        insert_agent(&db, org, workspace, project, id, name, &tools, &caller).await;
    }
    if keys {
        for (n, disabled, age) in [
            (KEY_DISABLED, true, 30),
            (KEY_CHOSEN, false, 20),
            (KEY_LATER, false, 10),
        ] {
            c.execute(
                "INSERT INTO secret_ref (id, purpose, provider, name, ciphertext, wrapped_dek,
                                         key_id, created_by, created_at, disabled_at)
                 VALUES ($1, 'model_api_key', 'anthropic', $2, '\\x00', '\\x00', 'k', $3,
                         now() - make_interval(days => $4),
                         CASE WHEN $5 THEN now() END)",
                &[
                    &Uuid::from_u128(n),
                    &format!("k{n}"),
                    &caller.user_id,
                    &age,
                    &disabled,
                ],
            )
            .await
            .expect("secret_ref");
        }
    }
    drop(c);
    let pool = Db::connect(&db.app_url, 8).await.expect("app role");
    let mut state = AppState::new(pool, config("http://127.0.0.1:3000", None), 3000);
    state.workflow = Arc::new(NativeBackend::new(
        Arc::clone(&state.db),
        crate::policy::freeze::freeze,
        crate::policy::project_for_execution,
        crate::node_gateway::encode_payload,
        relay,
    ));
    World {
        db,
        state,
        org,
        workspace,
        project,
        agent,
        shell_agent,
        caller,
    }
}

async fn world() -> World {
    world_with(true, true).await
}

#[expect(clippy::too_many_arguments, reason = "a test fixture row")]
async fn insert_agent(
    db: &TestDb,
    org: Uuid,
    workspace: Uuid,
    project: Uuid,
    id: Uuid,
    name: &str,
    tools: &Value,
    by: &Caller,
) {
    db.sql()
        .await
        .execute(
            "INSERT INTO agent_definition (id, organization_id, workspace_id, project_id, name,
                                           version, framework_id, prompt_template, tools, created_by)
             VALUES ($1, $2, $3, $4, $5, 1, 'claude-code', 'Do {{x}}', $6, $7)",
            &[&id, &org, &workspace, &project, &name, tools, &by.user_id],
        )
        .await
        .expect("agent");
}

/// A user with `role` in the organization of the world.
async fn member(w: &World, role: &str) -> Caller {
    let user = Uuid::now_v7();
    let email = format!("m{}@example.com", user.simple());
    let c = w.db.sql().await;
    c.execute(
        "INSERT INTO app_user (id, email, display_name, password_hash) VALUES ($1, $2, 'M', 'x')",
        &[&user, &email],
    )
    .await
    .expect("user");
    c.execute(
        "INSERT INTO membership (id, user_id, organization_id, role) VALUES ($1, $2, $3, $4)",
        &[&Uuid::now_v7(), &user, &w.org, &role],
    )
    .await
    .expect("membership");
    Caller {
        user_id: user,
        email,
        display_name: "M".into(),
        is_installation_admin: false,
        session_id: "0".repeat(64),
        client_ip: None,
        request_id: None,
    }
}

fn task(key: &str, agent: Uuid, deps: &[&str]) -> Value {
    json!({"taskKey": key, "agentDefinitionId": agent.to_string(), "dependsOn": deps})
}

async fn definition(w: &World, name: &str, tasks: Vec<Value>) -> Uuid {
    let spec = json!({ "tasks": tasks });
    w.state
        .workflow
        .create_definition(&NewDefinition {
            organization_id: w.org,
            workspace_id: w.workspace,
            project_id: w.project,
            name,
            spec: &spec,
            created_by: w.caller.user_id,
            client_ip: None,
            request_id: None,
        })
        .await
        .expect("definition")
        .id
        .as_uuid()
}

fn request(w: &World, def: Uuid, key: &str, by: &Caller) -> SubmitRun {
    SubmitRun {
        project_id: w.project,
        workflow_definition_id: def,
        inputs: json!({"repo": "r", "n": 1}),
        idempotency_key: key.to_owned(),
        submitter: by.user_id,
        client_ip: None,
        request_id: None,
    }
}

/// The rows of `sql` as text; `id` is `$1` when the statement has one.
async fn text_rows(w: &World, sql: &str, id: Option<Uuid>) -> Vec<Vec<String>> {
    let c = w.db.sql().await;
    let rows = match id {
        Some(id) => c.query(sql, &[&id]).await,
        None => c.query(sql, &[]).await,
    };
    rows.expect(sql)
        .iter()
        .map(|r| {
            (0..r.len())
                .map(|i| r.get::<_, Option<String>>(i).unwrap_or_default())
                .collect()
        })
        .collect()
}

/// `(seq, event_type, has execution id, fence)` of the run stream, in order.
async fn events(w: &World, run: Uuid) -> Vec<Vec<String>> {
    text_rows(
        w,
        "SELECT seq::text, event_type, (execution_id IS NOT NULL)::text, COALESCE(fence::text, '')
           FROM platform_event WHERE workflow_run_id = $1 ORDER BY platform_event.seq",
        Some(run),
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_free_tasks_both_start_and_the_events_follow_the_table_of_05_section_12_1() {
    let w = world().await;
    let def = definition(
        &w,
        "wf",
        vec![task("a", w.agent, &[]), task("b", w.agent, &[])],
    )
    .await;
    let run = w
        .state
        .workflow
        .submit_run(&request(&w, def, "k1", &w.caller))
        .await
        .expect("submit");
    assert_eq!(run.state.as_str(), "running");
    assert_eq!(
        run.sub_state.map(|s| s.as_str()),
        Some("waiting_for_execution")
    );
    assert_eq!(run.submitted_by.as_uuid(), w.caller.user_id);
    let id = run.id.as_uuid();

    let types: Vec<String> = events(&w, id)
        .await
        .into_iter()
        .map(|e| e[1].clone())
        .collect();
    let run_ev = "WORKFLOW_RUN_STATE_CHANGED";
    let task_ev = "WORKFLOW_TASK_STATE_CHANGED";
    // R1 R2 R3 R5, TASK_CREATED x2, T1 x2, T2 x2, R6.
    assert_eq!(
        types,
        [
            run_ev,
            run_ev,
            run_ev,
            run_ev,
            "TASK_CREATED",
            "TASK_CREATED",
            task_ev,
            task_ev,
            task_ev,
            task_ev,
            run_ev
        ]
    );
    let all = events(&w, id).await;
    let seqs: Vec<String> = all.iter().map(|e| e[0].clone()).collect();
    assert_eq!(seqs, (1..=11).map(|n| n.to_string()).collect::<Vec<_>>());
    // The two T2 events name the execution with fence 0; no other event names one.
    for (i, e) in all.iter().enumerate() {
        let started = i == 8 || i == 9;
        assert_eq!(
            (e[2].as_str(), e[3].as_str()),
            if started {
                ("true", "0")
            } else {
                ("false", "")
            },
            "{i}"
        );
    }
    // R3, R5 and the rest of step 3 share one transaction: one database time, later than R2.
    let at = text_rows(
        &w,
        "SELECT occurred_at::text FROM platform_event WHERE workflow_run_id = $1 ORDER BY platform_event.seq",
        Some(id),
    )
    .await;
    assert!(at[2..].iter().all(|t| t == &at[2]), "{at:?}");
    assert!(at[1] < at[2], "{at:?}");

    assert_eq!(
        w.db.count("SELECT count(*) FROM workflow_task WHERE state = 'running'")
            .await,
        2
    );
    assert_eq!(
        w.db.count("SELECT count(*) FROM agent_execution WHERE state = 'queued'")
            .await,
        2
    );
    assert_eq!(
        w.db.count("SELECT count(*) FROM execution_policy_snapshot")
            .await,
        2
    );
    assert_eq!(
        w.db.count("SELECT count(*) FROM workflow_task t JOIN agent_execution e ON e.id = t.current_execution_id").await,
        2
    );
    assert_eq!(
        w.db.count("SELECT count(*) FROM audit_record WHERE action = 'run.submitted'")
            .await,
        1
    );
    w.db.drop_database().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chain_starts_only_its_first_task_and_the_run_stream_has_no_gap() {
    let w = world().await;
    let def = definition(
        &w,
        "chain",
        vec![
            task("a", w.agent, &[]),
            task("b", w.agent, &["a"]),
            task("c", w.agent, &["b"]),
        ],
    )
    .await;
    let run = w
        .state
        .workflow
        .submit_run(&request(&w, def, "k", &w.caller))
        .await
        .unwrap();
    let rows = text_rows(
        &w,
        "SELECT task_key, state, (current_execution_id IS NOT NULL)::text FROM workflow_task ORDER BY task_key",
        None,
    )
    .await;
    assert_eq!(
        rows,
        [
            ["a", "running", "true"],
            ["b", "pending", "false"],
            ["c", "pending", "false"]
        ]
    );
    assert_eq!(w.db.count("SELECT count(*) FROM agent_execution").await, 1);
    assert_eq!(
        w.db.count("SELECT count(*) FROM execution_policy_snapshot")
            .await,
        1
    );
    // R1 R2 R3 R5 + 3 TASK_CREATED + 3 pending + 1 running + R6.
    let all = events(&w, run.id.as_uuid()).await;
    assert_eq!(all.len(), 12);
    assert_eq!(all.last().unwrap()[0], "12");
    w.db.drop_database().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_task_whose_policy_fails_leaves_no_execution_and_no_task() {
    let w = world().await;
    let def = definition(
        &w,
        "wf",
        vec![task("a", w.agent, &[]), task("b", w.shell_agent, &[])],
    )
    .await;
    let run = w
        .state
        .workflow
        .submit_run(&request(&w, def, "k", &w.caller))
        .await
        .unwrap();
    assert_eq!(run.state.as_str(), "failed");
    let failure = run.failure.clone().expect("failure");
    assert_eq!(failure["code"], "validation.policy_ceiling");
    assert_eq!(failure["class"], "validation");
    assert!(run.ended_at.is_some());
    for table in [
        "agent_execution",
        "execution_policy_snapshot",
        "workflow_task",
    ] {
        assert_eq!(
            w.db.count(&format!("SELECT count(*) FROM {table}")).await,
            0,
            "{table}"
        );
    }
    // R1, R2 and R4 only.
    let all = events(&w, run.id.as_uuid()).await;
    assert_eq!(all.len(), 3);
    assert!(all.iter().all(|e| e[1] == "WORKFLOW_RUN_STATE_CHANGED"));
    w.db.drop_database().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_relay_switch_off_and_a_missing_key_fail_the_run_with_the_credential_code() {
    for (relay, keys) in [(false, true), (true, false)] {
        let w = world_with(relay, keys).await;
        let def = definition(&w, "wf", vec![task("a", w.agent, &[])]).await;
        let run = w
            .state
            .workflow
            .submit_run(&request(&w, def, "k", &w.caller))
            .await
            .unwrap();
        assert_eq!(run.state.as_str(), "failed");
        assert_eq!(run.failure.unwrap()["code"], "validation.credential_mode");
        assert_eq!(w.db.count("SELECT count(*) FROM agent_execution").await, 0);
        w.db.drop_database().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_audit_record_of_a_submit_holds_the_request_id_and_no_input() {
    let w = world().await;
    let def = definition(&w, "wf", vec![task("a", w.agent, &[])]).await;
    let mut req = request(&w, def, "k", &w.caller);
    let rid = Uuid::now_v7();
    req.request_id = Some(rid);
    req.inputs = json!({"secret": "hunter2-value"});
    w.state.workflow.submit_run(&req).await.unwrap();
    let rows = text_rows(
        &w,
        "SELECT details ->> 'requestId', details::text FROM audit_record WHERE action = 'run.submitted'",
        None,
    )
    .await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0][0], rid.to_string());
    assert!(!rows[0][1].contains("hunter2"), "{}", rows[0][1]);
    w.db.drop_database().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_oldest_enabled_key_is_named_by_the_snapshot_and_the_timeout_never_exceeds_the_wall_clock()
 {
    let w = world().await;
    let mut t = task("a", w.agent, &[]);
    t["timeoutMs"] = json!(5000);
    let def = definition(&w, "wf", vec![t, task("b", w.agent, &[])]).await;
    w.state
        .workflow
        .submit_run(&request(&w, def, "k", &w.caller))
        .await
        .unwrap();
    let rows = text_rows(
        &w,
        "SELECT t.task_key, s.content #>> '{credential,secretRef}',
                e.input ->> 'timeoutMs', ((s.content #>> '{limits,wallClockSeconds}')::bigint * 1000)::text,
                e.input ->> 'attempt', e.input ->> 'fence', e.input ->> 'workspacePath',
                e.input -> 'context' ->> 'repo', e.input ->> 'prompt', s.content_sha256
           FROM workflow_task t
           JOIN agent_execution e ON e.id = t.current_execution_id
           JOIN execution_policy_snapshot s ON s.id = e.policy_snapshot_id
          ORDER BY t.task_key",
        None,
    )
    .await;
    let chosen = Uuid::from_u128(KEY_CHOSEN).to_string();
    assert_eq!(rows.len(), 2);
    // Task a sets 5000; task b sets none: the wall clock of its snapshot.
    assert_eq!(rows[0][2], "5000");
    assert_eq!(rows[1][2], rows[1][3]);
    for r in &rows {
        assert_eq!(r[1], chosen, "the key");
        assert_eq!(
            (r[4].as_str(), r[5].as_str(), r[6].as_str()),
            ("0", "0", "")
        );
        assert_eq!((r[7].as_str(), r[8].as_str()), ("r", "Do {{x}}"));
        assert_eq!(r[9].len(), 64);
        assert!(!r[9].starts_with("sha256:"));
    }
    w.db.drop_database().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_key_and_body_returns_the_first_run_and_another_body_is_refused() {
    let w = world().await;
    let def = definition(&w, "wf", vec![task("a", w.agent, &[])]).await;
    let other = definition(&w, "other", vec![task("a", w.agent, &[])]).await;
    let first = w
        .state
        .workflow
        .submit_run(&request(&w, def, "k", &w.caller))
        .await
        .unwrap();
    let counts = async || {
        let mut v = Vec::new();
        for t in [
            "workflow_run",
            "workflow_task",
            "agent_execution",
            "platform_event",
            "audit_record",
        ] {
            v.push(w.db.count(&format!("SELECT count(*) FROM {t}")).await);
        }
        v
    };
    let before = counts().await;
    // Same body with the key order of `inputs` changed: jsonb equality.
    let mut again = request(&w, def, "k", &w.caller);
    again.inputs = json!({"n": 1, "repo": "r"});
    let second = w.state.workflow.submit_run(&again).await.unwrap();
    assert_eq!(second.id, first.id);
    assert_eq!(counts().await, before, "a replay writes nothing");
    let mut body = request(&w, def, "k", &w.caller);
    body.inputs = json!({"n": 2});
    for refused in [body, request(&w, other, "k", &w.caller)] {
        match w.state.workflow.submit_run(&refused).await {
            Err(Error::Workflow(WorkflowError::KeyReused)) => {}
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(counts().await, before);
    // A definition that is not in the project: not found, nothing written.
    let ghost = request(&w, Uuid::now_v7(), "k2", &w.caller);
    assert!(matches!(
        w.state.workflow.submit_run(&ghost).await,
        Err(Error::Workflow(WorkflowError::DefinitionNotFound))
    ));
    assert_eq!(counts().await, before);
    w.db.drop_database().await;
}

/// The state that a crash after transaction 1 leaves: a run in `created` with its stream, written
/// by the first user. The rows are the ones that transaction 1 writes, except the R1 event.
async fn left_in_created(w: &World, def: Uuid, key: &str, by: &Caller) -> Uuid {
    let run = Uuid::now_v7();
    let c = w.db.sql().await;
    c.execute(
        "INSERT INTO workflow_run (id, organization_id, workspace_id, project_id,
                                   workflow_definition_id, state, inputs, submitted_by, idempotency_key)
         VALUES ($1, $2, $3, $4, $5, 'created', '{\"repo\": \"r\", \"n\": 1}', $6, $7)",
        &[&run, &w.org, &w.workspace, &w.project, &def, &by.user_id, &key],
    )
    .await
    .expect("run");
    c.execute(
        "INSERT INTO event_stream (stream_id, kind, organization_id, workflow_run_id)
         VALUES ($1, 'run', $2, $1)",
        &[&run, &w.org],
    )
    .await
    .expect("stream");
    run
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_left_in_created_is_taken_on_by_the_same_request() {
    let w = world().await;
    let def = definition(&w, "wf", vec![task("a", w.agent, &[])]).await;
    let run = left_in_created(&w, def, "k", &w.caller).await;
    let taken = w
        .state
        .workflow
        .submit_run(&request(&w, def, "k", &w.caller))
        .await
        .unwrap();
    assert_eq!(taken.id.as_uuid(), run);
    assert_eq!(taken.state.as_str(), "running");
    assert_eq!(w.db.count("SELECT count(*) FROM workflow_run").await, 1);
    assert_eq!(w.db.count("SELECT count(*) FROM agent_execution").await, 1);
    // The seq of the stream continues from the counter, without a gap.
    let seqs: Vec<String> = events(&w, run)
        .await
        .into_iter()
        .map(|e| e[0].clone())
        .collect();
    assert_eq!(
        seqs,
        (1..=seqs.len()).map(|n| n.to_string()).collect::<Vec<_>>()
    );
    w.db.drop_database().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_user_sending_the_same_request_never_takes_over_the_run() {
    let w = world().await;
    let def = definition(&w, "wf", vec![task("a", w.agent, &[])]).await;
    let first = w.caller.clone();
    let second = member(&w, "admin").await;
    let run = left_in_created(&w, def, "k", &first).await;
    let taken = w
        .state
        .workflow
        .submit_run(&request(&w, def, "k", &second))
        .await
        .unwrap();
    assert_eq!(taken.id.as_uuid(), run);
    assert_eq!(taken.state.as_str(), "running");
    assert_eq!(taken.submitted_by.as_uuid(), first.user_id);
    let stored = text_rows(
        &w,
        "SELECT r.submitted_by::text, s.content ->> 'submitterUserId'
           FROM workflow_run r
           JOIN agent_execution e ON e.run_id = r.id
           JOIN execution_policy_snapshot s ON s.id = e.policy_snapshot_id",
        None,
    )
    .await;
    let first_id = first.user_id.to_string();
    assert_eq!(stored, [[first_id.clone(), first_id.clone()]]);
    // The actor of every step is the submitter of the row.
    let actors = text_rows(
        &w,
        "SELECT DISTINCT payload #>> '{actor,id}' FROM platform_event WHERE workflow_run_id = $1
          AND payload #>> '{actor,id}' IS NOT NULL",
        Some(run),
    )
    .await;
    assert_eq!(actors, [[first_id]]);
    // The audit record of the submit is not written by the one that took the run on.
    assert_eq!(
        w.db.count("SELECT count(*) FROM audit_record WHERE action = 'run.submitted'")
            .await,
        0
    );
    w.db.drop_database().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn concurrent_submits_of_one_key_make_one_run_one_execution_and_a_gapless_stream() {
    let w = world().await;
    let def = definition(
        &w,
        "wf",
        vec![task("a", w.agent, &[]), task("b", w.agent, &[])],
    )
    .await;
    let backend = Arc::clone(&w.state.workflow);
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let (backend, req) = (Arc::clone(&backend), request(&w, def, "k", &w.caller));
        set.spawn(async move { backend.submit_run(&req).await.map(|r| r.id.as_uuid()) });
    }
    let mut ids = Vec::new();
    while let Some(done) = set.join_next().await {
        ids.push(done.unwrap().expect("every request succeeds"));
    }
    assert!(ids.iter().all(|i| *i == ids[0]), "{ids:?}");
    assert_eq!(w.db.count("SELECT count(*) FROM workflow_run").await, 1);
    assert_eq!(w.db.count("SELECT count(*) FROM workflow_task").await, 2);
    assert_eq!(w.db.count("SELECT count(*) FROM agent_execution").await, 2);
    assert_eq!(
        w.db.count("SELECT count(*) FROM audit_record WHERE action = 'run.submitted'")
            .await,
        1
    );
    let seqs: Vec<String> = events(&w, ids[0])
        .await
        .into_iter()
        .map(|e| e[0].clone())
        .collect();
    assert_eq!(seqs, (1..=11).map(|n| n.to_string()).collect::<Vec<_>>());
    w.db.drop_database().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_definition_gets_the_next_version_and_an_agent_of_another_project_is_refused() {
    let w = world().await;
    let one = definition(&w, "wf", vec![task("a", w.agent, &[])]).await;
    let two = definition(&w, "wf", vec![task("a", w.agent, &[])]).await;
    assert_ne!(one, two);
    let versions = text_rows(
        &w,
        "SELECT version::text FROM workflow_definition ORDER BY version",
        None,
    )
    .await;
    assert_eq!(versions, [["1"], ["2"]]);
    assert_eq!(
        w.db.count(
            "SELECT count(*) FROM audit_record WHERE action = 'workflow_definition.created'"
        )
        .await,
        2
    );

    // An agent of another project of the same organization, and one that does not exist.
    let other_project = Uuid::now_v7();
    w.db.sql()
        .await
        .execute(
            "INSERT INTO project (id, organization_id, workspace_id, slug, name, created_by)
             VALUES ($1, $2, $3, 'q', 'Q', $4)",
            &[&other_project, &w.org, &w.workspace, &w.caller.user_id],
        )
        .await
        .unwrap();
    let foreign = Uuid::now_v7();
    insert_agent(
        &w.db,
        w.org,
        w.workspace,
        other_project,
        foreign,
        "f",
        &json!(["fs.read"]),
        &w.caller,
    )
    .await;
    for agent in [foreign, Uuid::now_v7()] {
        let spec = json!({"tasks": [task("a", agent, &[])]});
        let err = w
            .state
            .workflow
            .create_definition(&NewDefinition {
                organization_id: w.org,
                workspace_id: w.workspace,
                project_id: w.project,
                name: "bad",
                spec: &spec,
                created_by: w.caller.user_id,
                client_ip: None,
                request_id: None,
            })
            .await
            .unwrap_err();
        match err {
            Error::Workflow(WorkflowError::Definition(d)) => {
                assert_eq!(d.field, "spec.tasks[0].agentDefinitionId");
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(
        w.db.count("SELECT count(*) FROM workflow_definition").await,
        2
    );
    w.db.drop_database().await;
}

// ---- HTTP ----

/// The routes with `caller` already authenticated, over the state of `w`.
fn app(w: &World, caller: &Caller) -> Router {
    let mut router = Router::new();
    for m in mounts::all() {
        router = router.route(m.path, m.handler);
    }
    let caller = caller.clone();
    router
        .layer(middleware::from_fn(move |mut req: Request, next: Next| {
            let caller = caller.clone();
            async move {
                req.extensions_mut().insert(caller);
                next.run(req).await
            }
        }))
        .with_state(w.state.clone())
}

async fn send(
    w: &World,
    caller: &Caller,
    method: &str,
    uri: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (u16, Value) {
    let app = app(w, caller);
    let mut b = crate::api::state::testing::request(method, uri);
    if let Some(k) = key {
        b = b.header("idempotency-key", k);
    }
    let req = match body {
        Some(v) => b
            .header("content-type", "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => b.body(Body::empty()).unwrap(),
    };
    let res = app.oneshot(req).await.unwrap();
    (res.status().as_u16(), body_json(res).await)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_http_routes_submit_read_page_the_events_and_hide_the_run_from_another_scope() {
    let w = world().await;
    let base = format!("/api/v1/projects/{}", w.project);
    let spec = json!({"tasks": [task("a", w.agent, &[]), task("b", w.agent, &["a"])]});
    let (status, def) = send(
        &w,
        &w.caller,
        "POST",
        &format!("{base}/workflow-definitions"),
        None,
        Some(json!({"name": "wf", "spec": spec})),
    )
    .await;
    assert_eq!(status, 201, "{def}");
    assert_eq!(def["version"], 1);
    let (status, list) = send(
        &w,
        &w.caller,
        "GET",
        &format!("{base}/workflow-definitions"),
        None,
        None,
    )
    .await;
    assert_eq!(
        (status, list["items"].as_array().map(Vec::len)),
        (200, Some(1))
    );

    let submit = json!({"workflowDefinitionId": def["id"], "inputs": {"x": 1}});
    let runs = format!("{base}/workflow-runs");
    // The key is checked after the permission and before the body.
    let (status, e) = send(&w, &w.caller, "POST", &runs, None, Some(submit.clone())).await;
    assert_eq!(
        (status, e["error"]["field"].as_str()),
        (400, Some("Idempotency-Key"))
    );
    for bad in ["", "a b", &"k".repeat(256)] {
        let (status, _) = send(
            &w,
            &w.caller,
            "POST",
            &runs,
            Some(bad),
            Some(submit.clone()),
        )
        .await;
        assert_eq!(status, 400, "{bad:?}");
    }
    for inputs in [json!([1]), json!("s"), json!({"a\u{0}": 1})] {
        let body = json!({"workflowDefinitionId": def["id"], "inputs": inputs});
        let (status, e) = send(&w, &w.caller, "POST", &runs, Some("k"), Some(body)).await;
        assert_eq!(
            (status, e["error"]["field"].as_str()),
            (400, Some("inputs")),
            "{e}"
        );
    }
    let (status, run) = send(
        &w,
        &w.caller,
        "POST",
        &runs,
        Some("k"),
        Some(submit.clone()),
    )
    .await;
    assert_eq!(status, 202, "{run}");
    assert_eq!(run["state"], "running");
    assert_eq!(run["idempotencyKey"], "k");
    assert!(run.get("tasks").is_none());
    // Another body for the same key: 409 conflict.duplicate on the header.
    let other = json!({"workflowDefinitionId": def["id"], "inputs": {"x": 2}});
    let (status, e) = send(&w, &w.caller, "POST", &runs, Some("k"), Some(other)).await;
    assert_eq!(
        (
            status,
            e["error"]["code"].as_str(),
            e["error"]["field"].as_str()
        ),
        (409, Some("conflict.duplicate"), Some("Idempotency-Key"))
    );
    // A definition that is not in the project: 404 on the field.
    let ghost = json!({"workflowDefinitionId": Uuid::now_v7().to_string(), "inputs": {}});
    let (status, e) = send(&w, &w.caller, "POST", &runs, Some("g"), Some(ghost)).await;
    assert_eq!(
        (status, e["error"]["field"].as_str()),
        (404, Some("workflowDefinitionId"))
    );

    let id = run["id"].as_str().unwrap().to_owned();
    let (status, got) = send(
        &w,
        &w.caller,
        "GET",
        &format!("/api/v1/workflow-runs/{id}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, 200);
    let tasks = got["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    let running: Vec<&Value> = tasks.iter().filter(|t| t["state"] == "running").collect();
    assert_eq!(running.len(), 1);
    assert_eq!(running[0]["executions"][0]["state"], "queued");
    assert!(
        running[0]["executions"][0]
            .get("leftOutShellCommands")
            .is_none()
    );
    assert!(running[0]["executions"][0].get("input").is_none());

    // Events: pages of 4 with the cursor reach all 10 events once, in order.
    let mut seen = Vec::new();
    let mut uri = format!("/api/v1/workflow-runs/{id}/events?limit=4");
    loop {
        let (status, page) = send(&w, &w.caller, "GET", &uri, None, None).await;
        assert_eq!(status, 200, "{page}");
        seen.extend(
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["sequence"].as_u64().unwrap()),
        );
        match page["nextCursor"].as_str() {
            Some(c) => uri = format!("/api/v1/workflow-runs/{id}/events?limit=4&cursor={c}"),
            None => break,
        }
    }
    assert_eq!(seen, (1..=10).collect::<Vec<u64>>());
    let (status, e) = send(
        &w,
        &w.caller,
        "GET",
        &format!("/api/v1/workflow-runs/{id}/events?cursor=!!"),
        None,
        None,
    )
    .await;
    assert_eq!(
        (status, e["error"]["field"].as_str()),
        (400, Some("cursor"))
    );

    let (status, ev) = send(
        &w,
        &w.caller,
        "GET",
        &format!("/api/v1/workflow-runs/{id}/evidence"),
        None,
        None,
    )
    .await;
    assert_eq!(
        (status, ev["items"].as_array().map(Vec::len)),
        (200, Some(0))
    );

    // The same 404 for a run that does not exist and one that the caller cannot see.
    let stranger = {
        let (_, caller) = w.db.org_and_user("admin", false).await;
        caller
    };
    let missing = Uuid::now_v7();
    for (who, run) in [
        (&stranger, id.as_str()),
        (&w.caller, missing.to_string().as_str()),
    ] {
        for suffix in ["", "/events", "/evidence"] {
            let (status, e) = send(
                &w,
                who,
                "GET",
                &format!("/api/v1/workflow-runs/{run}{suffix}"),
                None,
                None,
            )
            .await;
            assert_eq!(
                (status, e["error"]["code"].as_str()),
                (404, Some("not_found")),
                "{suffix}"
            );
        }
    }
    // A viewer may read and not submit: 403 before the key is looked at.
    let viewer = member(&w, "viewer").await;
    let (status, _) = send(&w, &viewer, "POST", &runs, None, Some(submit.clone())).await;
    assert_eq!(status, 403);
    let (status, _) = send(
        &w,
        &viewer,
        "GET",
        &format!("/api/v1/workflow-runs/{id}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, 200);
    w.db.drop_database().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_workflow_spec_with_a_struct_sent_as_an_array_is_refused_with_422() {
    let w = world().await;
    let uri = format!("/api/v1/projects/{}/workflow-definitions", w.project);
    let a = w.agent.to_string();
    let cases = [
        json!({"tasks": [{"taskKey": "a", "agentDefinitionId": a, "retry": [null, null]}]}),
        json!({"tasks": [{"taskKey": "a", "agentDefinitionId": a, "retry": {"framework": [1, null]}}]}),
        json!({"tasks": [{"taskKey": "a", "agentDefinitionId": a, "cancel": [5]}]}),
        json!({"tasks": [["a", a]]}),
        json!({"tasks": []}),
        json!({"tasks": [task("a", w.agent, &["a"])]}),
        json!({"tasks": [task("a", w.agent, &[]), task("a", w.agent, &[])]}),
        json!({"tasks": [task("a", w.agent, &["zz"])]}),
        json!({"tasks": [{"taskKey": "a", "agentDefinitionId": a, "idempotent": false,
                          "retry": {"framework": {"maxRetries": 1}}}]}),
        json!({"tasks": [{"taskKey": "a", "agentDefinitionId": a, "timeoutMs": 1000,
                          "approval": {"timeoutMs": 1000}}]}),
        json!({"tasks": [{"taskKey": "a\u{0}", "agentDefinitionId": a}]}),
    ];
    for spec in cases {
        let (status, e) = send(
            &w,
            &w.caller,
            "POST",
            &uri,
            None,
            Some(json!({"name": "wf", "spec": spec})),
        )
        .await;
        assert_eq!(status, 422, "{spec} {e}");
        assert_eq!(e["error"]["code"], "input.unprocessable", "{spec}");
    }
    assert_eq!(
        w.db.count("SELECT count(*) FROM workflow_definition").await,
        0
    );
    assert_eq!(
        w.db.count(
            "SELECT count(*) FROM audit_record WHERE action = 'workflow_definition.created'"
        )
        .await,
        0
    );
    w.db.drop_database().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn concurrent_creations_of_one_name_get_gapless_versions_or_the_409_of_a_lost_race() {
    let w = world().await;
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let (backend, spec) = (
            Arc::clone(&w.state.workflow),
            json!({"tasks": [task("a", w.agent, &[])]}),
        );
        let (org, ws, project, user) = (w.org, w.workspace, w.project, w.caller.user_id);
        set.spawn(async move {
            backend
                .create_definition(&NewDefinition {
                    organization_id: org,
                    workspace_id: ws,
                    project_id: project,
                    name: "same",
                    spec: &spec,
                    created_by: user,
                    client_ip: None,
                    request_id: None,
                })
                .await
                .map(|d| d.version)
        });
    }
    let (mut won, mut lost) = (Vec::new(), 0);
    while let Some(done) = set.join_next().await {
        match done.unwrap() {
            Ok(v) => won.push(v),
            Err(Error::Workflow(WorkflowError::ConcurrentChange)) => lost += 1,
            other => panic!("{other:?}"),
        }
    }
    assert!(!won.is_empty());
    assert_eq!(won.len() + lost, 8);
    // The versions that exist are 1..=n with no gap, one audit record each, and each winner is one.
    let n = w.db.count("SELECT count(*) FROM workflow_definition").await;
    assert_eq!(n, i64::try_from(won.len()).unwrap());
    assert_eq!(
        w.db.count("SELECT max(version)::bigint FROM workflow_definition")
            .await,
        n
    );
    assert_eq!(
        w.db.count(
            "SELECT count(*) FROM audit_record WHERE action = 'workflow_definition.created'"
        )
        .await,
        n
    );
    w.db.drop_database().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_stored_spec_is_the_typed_value_with_its_defaults_not_the_text_of_the_request() {
    let w = world().await;
    let uri = format!("/api/v1/projects/{}/workflow-definitions", w.project);
    let body = json!({"name": "wf", "spec": {"tasks": [{
        "taskKey": "a", "agentDefinitionId": w.agent.to_string()}]}});
    let (status, _) = send(&w, &w.caller, "POST", &uri, None, Some(body)).await;
    assert_eq!(status, 201);
    let stored = text_rows(&w, "SELECT spec::text FROM workflow_definition", None).await;
    let spec: Value = serde_json::from_str(&stored[0][0]).unwrap();
    let t = &spec["tasks"][0];
    // Keys that the request left out are there, filled by the typed value.
    assert_eq!(
        (&t["idempotent"], &t["requiredEvidence"], &t["dependsOn"]),
        (&json!(false), &json!([]), &json!([]))
    );
    // The same at the writer, whatever the caller passes in: a bare spec value.
    let bare = json!({"tasks": [{"taskKey": "b", "agentDefinitionId": w.agent.to_string()}]});
    w.state
        .workflow
        .create_definition(&NewDefinition {
            organization_id: w.org,
            workspace_id: w.workspace,
            project_id: w.project,
            name: "bare",
            spec: &bare,
            created_by: w.caller.user_id,
            client_ip: None,
            request_id: None,
        })
        .await
        .unwrap();
    let stored = text_rows(
        &w,
        "SELECT spec::text FROM workflow_definition WHERE name = 'bare'",
        None,
    )
    .await;
    let spec: Value = serde_json::from_str(&stored[0][0]).unwrap();
    assert_eq!(spec["tasks"][0]["idempotent"], json!(false));
    w.db.drop_database().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_left_in_validating_is_taken_on_and_six_tasks_read_back_in_the_order_of_the_spec() {
    let w = world().await;
    let keys = ["t0", "t1", "t2", "t3", "t4", "t5"];
    let def = definition(
        &w,
        "wf",
        keys.iter().map(|k| task(k, w.agent, &[])).collect(),
    )
    .await;
    let run = left_in_created(&w, def, "k", &w.caller).await;
    w.db.run(&format!(
        "UPDATE workflow_run SET state = 'validating' WHERE id = '{run}'"
    ))
    .await;
    let taken = w
        .state
        .workflow
        .submit_run(&request(&w, def, "k", &w.caller))
        .await
        .unwrap();
    assert_eq!((taken.id.as_uuid(), taken.state.as_str()), (run, "running"));
    let view = w.state.workflow.query_run(taken.id).await.unwrap().unwrap();
    let order: Vec<&str> = view
        .tasks
        .iter()
        .map(|t| t.task.task_key.as_str())
        .collect();
    assert_eq!(order, keys);
    assert!(
        view.tasks
            .iter()
            .all(|t| t.executions.len() == 1 && t.executions[0].snapshot.is_some())
    );
    w.db.drop_database().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shell_argv_with_a_space_is_left_out_and_named_by_the_execution_dto() {
    let w = world().await;
    let def = definition(&w, "wf", vec![task("a", w.agent, &[])]).await;
    let run = w
        .state
        .workflow
        .submit_run(&request(&w, def, "k", &w.caller))
        .await
        .unwrap();
    let view = w.state.workflow.query_run(run.id).await.unwrap().unwrap();
    let mut exec = view.tasks[0].executions[0].clone();
    assert!(
        super::runs::execution_dto(&exec)
            .unwrap()
            .left_out_shell_commands
            .is_none()
    );
    // The stored snapshot with a shell that is not closed and one word with a space in it.
    let snapshot = exec.snapshot.as_mut().expect("snapshot");
    snapshot["shell"]["mode"] = json!("approval");
    snapshot["shell"]["allow"] = json!([["echo", "a b"], ["ls", "-l"]]);
    let dto = super::runs::execution_dto(&exec).unwrap();
    assert_eq!(
        dto.left_out_shell_commands,
        Some(vec![vec!["echo".to_owned(), "a b".to_owned()]])
    );
    // A snapshot that does not read back is a stored-data fault.
    exec.snapshot = Some(json!({"shell": 1}));
    assert_eq!(
        super::runs::execution_dto(&exec)
            .unwrap_err()
            .status
            .as_u16(),
        500
    );
    w.db.drop_database().await;
}

/// A fault in transaction 3 after R2 (here: the run stream is missing, so the events cannot be
/// written, after the rows were): everything of the step rolls back, the run stays `validating`, and
/// the same request, once the fault is gone, redoes the step from `validating` exactly as from
/// `created`: nothing is written twice and the stream has no gap.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fault_in_transaction_3_rolls_back_and_the_same_request_redoes_the_step() {
    let w = world().await;
    let def = definition(
        &w,
        "wf",
        vec![task("a", w.agent, &[]), task("b", w.agent, &["a"])],
    )
    .await;
    let run = left_in_created(&w, def, "k", &w.caller).await;
    w.db.run(&format!(
        "DELETE FROM event_stream WHERE stream_id = '{run}'"
    ))
    .await;
    w.db.run(&format!(
        "UPDATE workflow_run SET state = 'validating' WHERE id = '{run}'"
    ))
    .await;
    let req = request(&w, def, "k", &w.caller);
    match w.state.workflow.submit_run(&req).await {
        Err(Error::Workflow(WorkflowError::Internal(_))) => {}
        other => panic!("{other:?}"),
    }
    for table in [
        "workflow_task",
        "agent_execution",
        "execution_policy_snapshot",
        "platform_event",
    ] {
        assert_eq!(
            w.db.count(&format!("SELECT count(*) FROM {table}")).await,
            0,
            "{table}"
        );
    }
    let state = text_rows(&w, "SELECT state FROM workflow_run", None).await;
    assert_eq!(state, [["validating"]]);
    // The fault is gone; the same key and body, by another user, redoes the step.
    w.db.run(&format!(
        "INSERT INTO event_stream (stream_id, kind, organization_id, workflow_run_id)
         VALUES ('{run}', 'run', '{}', '{run}')",
        w.org
    ))
    .await;
    let again = w
        .state
        .workflow
        .submit_run(&request(&w, def, "k", &member(&w, "admin").await))
        .await
        .unwrap();
    assert_eq!((again.id.as_uuid(), again.state.as_str()), (run, "running"));
    assert_eq!(again.submitted_by.as_uuid(), w.caller.user_id);
    assert_eq!(w.db.count("SELECT count(*) FROM workflow_task").await, 2);
    assert_eq!(w.db.count("SELECT count(*) FROM agent_execution").await, 1);
    let seqs: Vec<String> = events(&w, run)
        .await
        .into_iter()
        .map(|e| e[0].clone())
        .collect();
    assert_eq!(
        seqs,
        (1..=seqs.len()).map(|n| n.to_string()).collect::<Vec<_>>()
    );
    assert!(!seqs.is_empty());
    // A third request changes nothing.
    let after = w.db.count("SELECT count(*) FROM platform_event").await;
    w.state.workflow.submit_run(&req).await.unwrap();
    assert_eq!(
        w.db.count("SELECT count(*) FROM platform_event").await,
        after
    );
    w.db.drop_database().await;
}

/// A short timeout with no approval set: the run starts, and the stored approval is below it. An
/// explicit approval not below the timeout, in a definition stored by an older version of the rules
/// (written by SQL here), fails the run at Validating with `validation.definition` naming the field.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_short_timeout_runs_with_a_clamped_approval_and_an_explicit_one_above_it_fails_validating()
 {
    let w = world().await;
    let mut t = task("a", w.agent, &[]);
    t["timeoutMs"] = json!(5000);
    let def = definition(&w, "short", vec![t]).await;
    let run = w
        .state
        .workflow
        .submit_run(&request(&w, def, "k", &w.caller))
        .await
        .unwrap();
    assert_eq!(run.state.as_str(), "running");
    let stored = text_rows(
        &w,
        "SELECT retry_policy #>> '{approval,timeoutMs}' FROM workflow_task",
        None,
    )
    .await;
    assert_eq!(stored, [["4999"]]);

    // A definition that the rules of today refuse: written by SQL.
    let spec = json!({"tasks": [{"taskKey": "a", "agentDefinitionId": w.agent.to_string(),
        "timeoutMs": 1000, "approval": {"timeoutMs": 2000}}]});
    let bad_id = Uuid::now_v7();
    w.db.sql().await.execute(
        "INSERT INTO workflow_definition (id, organization_id, workspace_id, project_id, name, version,
                                          spec, spec_sha256, created_by)
         VALUES ($1, $2, $3, $4, 'worse', 1, $5, 'x', $6)",
        &[&bad_id, &w.org, &w.workspace, &w.project, &spec, &w.caller.user_id],
    ).await.unwrap();
    let failed = w
        .state
        .workflow
        .submit_run(&request(&w, bad_id, "k2", &w.caller))
        .await
        .unwrap();
    assert_eq!(failed.state.as_str(), "failed");
    let failure = failed.failure.unwrap();
    assert_eq!(failure["code"], "validation.definition");
    assert!(
        failure["message"]
            .as_str()
            .unwrap()
            .contains("spec.tasks[0].approval.timeoutMs"),
        "{failure}"
    );
    w.db.drop_database().await;
}

/// An agent that asks for `subagents.maxDepth` 2 cannot run (the cap is 1), so its creation is
/// refused at the route with the field, instead of accepted and failing every run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_with_a_subagent_depth_above_the_cap_is_refused_at_creation() {
    let w = world().await;
    let uri = format!("/api/v1/projects/{}/agent-definitions", w.project);
    // The one enabled framework of the seed, read back: CI-02 allows no framework literal here.
    let framework =
        text_rows(&w, "SELECT id FROM agent_framework WHERE enabled", None).await[0][0].clone();
    let body = |depth: u32| {
        json!({"name": format!("d{depth}"), "frameworkId": framework, "promptTemplate": "p",
               "tools": ["fs.read"], "defaultPolicy": {"subagents": {"maxDepth": depth}}})
    };
    let (status, e) = send(&w, &w.caller, "POST", &uri, None, Some(body(2))).await;
    assert_eq!(status, 422, "{e}");
    assert_eq!(e["error"]["field"], "defaultPolicy.subagents.maxDepth");
    assert_eq!(
        w.db.count("SELECT count(*) FROM agent_definition WHERE name = 'd2'")
            .await,
        0
    );
    for depth in [0, 1] {
        let (status, e) = send(&w, &w.caller, "POST", &uri, None, Some(body(depth))).await;
        assert_eq!(status, 201, "{e}");
    }
    w.db.drop_database().await;
}

/// A run with `extra` more streams of `per_stream` events each, next to its own run stream: every
/// extra event copies the first event of the run stream. Returns the run id. One statement per table,
/// so the seed of 1,500 streams takes a moment.
async fn run_with_streams(w: &World, extra: i64, per_stream: i64) -> Uuid {
    let def = definition(w, "one", vec![task("a", w.agent, &[])]).await;
    let run = w
        .state
        .workflow
        .submit_run(&request(w, def, "k", &w.caller))
        .await
        .unwrap()
        .id
        .as_uuid();
    let c = w.db.sql().await;
    c.execute(
        "INSERT INTO event_stream (stream_id, kind, organization_id, workflow_run_id, last_seq)
         SELECT gen_random_uuid(), 'worker', $2, $1, $4 FROM generate_series(1, $3::bigint)",
        &[&run, &w.org, &extra, &per_stream],
    )
    .await
    .expect("streams");
    c.execute(
        "INSERT INTO platform_event (stream_id, seq, event_id, event_type, schema_version,
             organization_id, workspace_id, project_id, workflow_run_id, source_type, source_id,
             correlation_id, occurred_at, payload)
         SELECT s.stream_id, g, gen_random_uuid(), t.event_type, t.schema_version,
             t.organization_id, t.workspace_id, t.project_id, t.workflow_run_id, t.source_type,
             t.source_id, gen_random_uuid(), t.occurred_at, t.payload
         FROM event_stream s
         CROSS JOIN generate_series(1, $2::bigint) g
         CROSS JOIN (SELECT * FROM platform_event WHERE stream_id = $1 AND seq = 1) t
         WHERE s.workflow_run_id = $1 AND s.stream_id <> $1",
        &[&run, &per_stream],
    )
    .await
    .expect("events");
    run
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sixty_five_streams_are_paged_to_the_end_with_every_event_once() {
    let w = world().await;
    let run = run_with_streams(&w, 64, 3).await;
    let mut expected: Vec<(Uuid, i64)> =
        w.db.sql()
            .await
            .query(
                "SELECT stream_id, seq FROM platform_event WHERE workflow_run_id = $1",
                &[&run],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| (r.get(0), r.get(1)))
            .collect();
    expected.sort();
    assert!(expected.len() > 64 * 3);

    let mut seen = Vec::new();
    let mut uri = format!("/api/v1/workflow-runs/{run}/events?limit=7");
    for _ in 0..expected.len() {
        let (status, page) = send(&w, &w.caller, "GET", &uri, None, None).await;
        assert_eq!(status, 200, "{page}");
        for e in page["items"].as_array().unwrap() {
            let stream: Uuid = e["streamId"].as_str().unwrap().parse().unwrap();
            seen.push((stream, e["sequence"].as_i64().unwrap()));
        }
        match page["nextCursor"].as_str() {
            Some(c) => uri = format!("/api/v1/workflow-runs/{run}/events?limit=7&cursor={c}"),
            None => break,
        }
    }
    // Every event once, in the order of (stream, sequence), over 65 streams.
    assert_eq!(seen, expected);
    assert_eq!(
        seen.iter()
            .map(|e| e.0)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        65
    );
    w.db.drop_database().await;
}

/// More than 1,500 streams cannot ride in one cursor (docs/specs/WB-011-tasks-2.md 11A-T5). The server says
/// so with 500 and a log line at the first full page whose cursor would need the 1,501st entry; it never ends the
/// list early with no word and never hands out a cursor that it refuses on the next request.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_with_more_streams_than_a_cursor_holds_ends_in_an_internal_error() {
    let w = world().await;
    let run = run_with_streams(&w, 1_700, 1).await;
    let mut uri = format!("/api/v1/workflow-runs/{run}/events?limit=200");
    let mut statuses = Vec::new();
    for _ in 0..20 {
        let (status, page) = send(&w, &w.caller, "GET", &uri, None, None).await;
        statuses.push(status);
        if status != 200 {
            assert_eq!(page["error"]["code"], "internal.error", "{page}");
            break;
        }
        let cursor = page["nextCursor"]
            .as_str()
            .expect("a full page has a cursor");
        uri = format!("/api/v1/workflow-runs/{run}/events?limit=200&cursor={cursor}");
    }
    // Seven full pages carry at most 1,400 streams; the eighth needs more than 1,500.
    assert_eq!(statuses, [200, 200, 200, 200, 200, 200, 200, 500]);
    w.db.drop_database().await;
}

/// A cursor of `n` invented streams (ids 1 to `n`, sequence 0), in the form of the server.
fn invented_cursor(n: u128) -> String {
    use base64::Engine as _;
    let mut bytes = Vec::new();
    for i in 1..=n {
        bytes.extend_from_slice(Uuid::from_u128(i).as_bytes());
        bytes.extend_from_slice(&0u64.to_be_bytes());
    }
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// 11A-T5: a cursor of 1,500 streams is 48,000 characters in the request line. A unit test of
/// `decode_cursor` cannot show that the HTTP server library takes such a line (the `http` crate
/// refuses a URI above 65,534), so this goes through `axum::serve` and a socket.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cursor_of_1500_streams_crosses_the_real_listener_and_1501_is_refused_cleanly() {
    let w = world().await;
    let def = definition(&w, "one", vec![task("a", w.agent, &[])]).await;
    let run = w
        .state
        .workflow
        .submit_run(&request(&w, def, "k", &w.caller))
        .await
        .unwrap()
        .id
        .as_uuid();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(axum::serve(listener, app(&w, &w.caller)).into_future());
    let get = move |n: u128, limit: u32| {
        let uri = format!(
            "/api/v1/workflow-runs/{run}/events?limit={limit}&cursor={}",
            invented_cursor(n)
        );
        tokio::task::spawn_blocking(move || {
            use std::io::{Read, Write};
            let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.set_read_timeout(Some(std::time::Duration::from_secs(10)))
                .unwrap();
            let line = format!("GET {uri} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
            assert!(
                line.len() > 48_000,
                "the request line is the 48,000 characters"
            );
            s.write_all(line.as_bytes()).unwrap();
            let mut out = Vec::new();
            s.read_to_end(&mut out).unwrap();
            String::from_utf8_lossy(&out).into_owned()
        })
    };
    // 1,500 streams, a page that is not full: 200 and the events of the run stream.
    let ok = get(1_500, 200).await.unwrap();
    assert!(
        ok.starts_with("HTTP/1.1 200 "),
        "{}",
        &ok[..ok.len().min(300)]
    );
    assert!(ok.contains("\"items\":[{"), "{}", &ok[..ok.len().min(300)]);
    assert!(!ok.contains("nextCursor"));
    // 1,501 streams: 400 on the field `cursor`, not a reset and not a 414/431 of the library.
    let bad = get(1_501, 200).await.unwrap();
    assert!(
        bad.starts_with("HTTP/1.1 400 "),
        "{}",
        &bad[..bad.len().min(300)]
    );
    assert!(bad.contains("\"field\":\"cursor\""), "{bad}");
    // 1,500 invented streams and a full page: the next cursor would hold 1,501. The server says
    // so with a plain 500 (a limit of the server, logged); the answer is complete, not a reset.
    let full = get(1_500, 1).await.unwrap();
    assert!(
        full.starts_with("HTTP/1.1 500 "),
        "{}",
        &full[..full.len().min(300)]
    );
    assert!(full.contains("internal.error"));
    server.abort();
    w.db.drop_database().await;
}
