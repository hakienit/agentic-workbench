//! The agent registry store (WB-011 11A-T1): the version number, the race of two creations, the
//! lists, the frameworks and the visibility of the adapter capabilities.
//!
//! Needs the throwaway cluster of `scripts/pg-test-cluster.sh` and FAILS without it. Each test has
//! its own database (`common::TestDb`). Store calls run as the `wb_app` role through `Db`; fixtures
//! run as the owner.

#[expect(
    dead_code,
    reason = "shared helper module; each test file uses a part of it"
)]
mod common;

use std::sync::Arc;

use common::{TestDb, seed_node, seed_org, seed_project, seed_user, seed_workspace};
use serde_json::{Value, json};
use tokio::sync::Barrier;
use uuid::Uuid;
use wb_domain::entity::MemberRole;
use wb_store::agents::{self, AgentDefinitionRow, NewAgentDefinition, VERSION_CONSTRAINT};
use wb_store::db::{begin, commit};
use wb_store::projects;
use wb_store::{Db, StoreError, migrate};

async fn setup() -> (TestDb, Db) {
    let t = TestDb::create().await;
    migrate(&t.owner_url).await.expect("migrate");
    let db = Db::connect(&t.app_url, 8).await.expect("connect");
    (t, db)
}

/// An organization with a workspace and two projects, and a user.
struct Org {
    id: Uuid,
    ws: Uuid,
    p1: Uuid,
    p2: Uuid,
    user: Uuid,
}

async fn org(t: &TestDb, slug: &str) -> Org {
    let c = t.owner().await;
    let user = seed_user(&c, &format!("{slug}@example.test")).await;
    let id = seed_org(&c, slug).await;
    let ws = seed_workspace(&c, id, "w1").await;
    let p1 = seed_project(&c, id, ws, user, "p1").await;
    let p2 = seed_project(&c, id, ws, user, "p2").await;
    Org {
        id,
        ws,
        p1,
        p2,
        user,
    }
}

async fn create(
    db: &Db,
    o: &Org,
    project: Uuid,
    name: &str,
) -> Result<AgentDefinitionRow, StoreError> {
    create_with(db, o, project, name, &json!(["fs.read"]), None, None).await
}

async fn create_with(
    db: &Db,
    o: &Org,
    project: Uuid,
    name: &str,
    tools: &Value,
    schema: Option<&Value>,
    policy: Option<&Value>,
) -> Result<AgentDefinitionRow, StoreError> {
    let mut conn = db.client().await?;
    let tx = begin(&mut conn).await?;
    let row = agents::insert_agent_definition(
        &tx,
        &NewAgentDefinition {
            organization_id: o.id,
            workspace_id: o.ws,
            project_id: project,
            name,
            framework_id: "claude-code",
            prompt_template: "prompt",
            tools,
            output_schema: schema,
            default_policy: policy,
            model: None,
            created_by: o.user,
        },
    )
    .await?;
    commit(tx).await?;
    Ok(row)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_version_is_max_plus_one_per_name_in_the_organization() {
    let (t, db) = setup().await;
    let a = org(&t, "a").await;
    let b = org(&t, "b").await;
    let v = |r: Result<AgentDefinitionRow, StoreError>| r.unwrap().version;
    assert_eq!(v(create(&db, &a, a.p1, "x").await), 1);
    assert_eq!(v(create(&db, &a, a.p1, "x").await), 2);
    // Another project of the organization shares the name, so the number goes on (2.2).
    assert_eq!(v(create(&db, &a, a.p2, "x").await), 3);
    assert_eq!(v(create(&db, &a, a.p1, "y").await), 1);
    // Another organization starts again.
    assert_eq!(v(create(&db, &b, b.p1, "x").await), 1);
    // An archived version still counts, so the number is never used twice.
    t.owner()
        .await
        .execute(
            "UPDATE agent_definition SET archived_at = now() WHERE name = 'x' AND version = 3",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(v(create(&db, &a, a.p1, "x").await), 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_row_has_what_was_stored_and_ids_come_from_the_caller_of_the_store() {
    let (t, db) = setup().await;
    let o = org(&t, "a").await;
    let tools = json!(["fs.read", "shell.exec"]);
    let schema = json!({"type": "object", "properties": {"n": {"type": "integer"}}});
    let policy = json!({"network": {"allowIpLiterals": false}});
    let r = create_with(&db, &o, o.p1, "full", &tools, Some(&schema), Some(&policy))
        .await
        .unwrap();
    assert_eq!(r.id.get_version_num(), 7);
    assert_eq!(
        (
            r.organization_id,
            r.workspace_id,
            r.project_id,
            r.created_by
        ),
        (o.id, Some(o.ws), Some(o.p1), o.user)
    );
    assert_eq!(
        (
            r.name.as_str(),
            r.framework_id.as_str(),
            r.prompt_template.as_str()
        ),
        ("full", "claude-code", "prompt")
    );
    assert_eq!(r.tools, tools);
    assert_eq!(r.output_schema, Some(schema));
    assert_eq!(r.default_policy, Some(policy));
    assert_eq!(r.model, None);
    let c = db.client().await.unwrap();
    assert_eq!(
        agents::get_agent_definition(&c, r.id).await.unwrap(),
        Some(r)
    );
    let bare = create(&db, &o, o.p1, "bare").await.unwrap();
    assert_eq!((bare.output_schema, bare.default_policy), (None, None));
    assert_eq!(
        agents::get_agent_definition(&c, Uuid::now_v7())
            .await
            .unwrap(),
        None
    );
}

/// 11A-T1: the second creation of a name waits for the first one, then loses on the unique key: a
/// 409 for the caller, who repeats the request. Deterministic: the first transaction is held open
/// until the second one is seen waiting on its lock.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_creation_that_waits_for_another_of_the_name_loses_and_can_repeat() {
    let (t, db) = setup().await;
    let o = Arc::new(org(&t, "a").await);
    let db = Arc::new(db);
    let mut conn = db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    let new = |o: &Org| NewAgentDefinition {
        organization_id: o.id,
        workspace_id: o.ws,
        project_id: o.p1,
        name: "held",
        framework_id: "claude-code",
        prompt_template: "p",
        tools: &Value::Null,
        output_schema: None,
        default_policy: None,
        model: None,
        created_by: o.user,
    };
    let first = agents::insert_agent_definition(&tx, &new(&o))
        .await
        .unwrap();
    assert_eq!(first.version, 1);
    let second = {
        let (db, o) = (db.clone(), o.clone());
        tokio::spawn(async move { create(&db, &o, o.p1, "held").await })
    };
    // The owner role cannot read the activity of the app role: the superuser can.
    let owner = t.superuser().await;
    let mut waiting = 0_i64;
    for _ in 0..500 {
        waiting = owner
            .query_one(
                "SELECT count(*) FROM pg_stat_activity
                  WHERE datname = $1 AND wait_event_type = 'Lock'
                    AND query LIKE 'INSERT INTO agent_definition%'",
                &[&t.name],
            )
            .await
            .unwrap()
            .get(0);
        if waiting == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(waiting, 1, "the second creation never waited on the first");
    commit(tx).await.unwrap();
    let lost = second.await.unwrap().unwrap_err();
    assert!(
        matches!(&lost, StoreError::UniqueViolation { constraint } if constraint == VERSION_CONSTRAINT),
        "{lost:?}"
    );
    // The loser left nothing, and the repeat takes the next number.
    assert_eq!(create(&db, &o, o.p1, "held").await.unwrap().version, 2);
}

/// Many creations of one name, any interleaving: no version is stored twice, and every failure is
/// the unique key of the version (never another store error).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn creations_at_once_never_store_a_version_twice() {
    let (t, db) = setup().await;
    let o = Arc::new(org(&t, "a").await);
    let db = Arc::new(db);
    for n in 0..10 {
        let name = format!("race-{n}");
        let barrier = Arc::new(Barrier::new(4));
        let tasks: Vec<_> = (0..4)
            .map(|_| {
                let (db, o, barrier, name) = (db.clone(), o.clone(), barrier.clone(), name.clone());
                tokio::spawn(async move {
                    barrier.wait().await;
                    create(&db, &o, o.p1, &name).await
                })
            })
            .collect();
        let mut versions = Vec::new();
        for task in tasks {
            match task.await.unwrap() {
                Ok(r) => versions.push(r.version),
                Err(StoreError::UniqueViolation { constraint }) => {
                    assert_eq!(constraint, VERSION_CONSTRAINT, "{name}");
                }
                Err(other) => panic!("{name}: {other:?}"),
            }
        }
        let stored: i64 = t
            .owner()
            .await
            .query_one(
                "SELECT count(DISTINCT version) FROM agent_definition WHERE name = $1",
                &[&name],
            )
            .await
            .unwrap()
            .get(0);
        assert!(!versions.is_empty());
        assert_eq!(stored as usize, versions.len(), "{name}: {versions:?}");
        let mut sorted = versions.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), versions.len(), "{name}");
        // Versions are 1..=k with no gap.
        assert_eq!(
            sorted,
            (1..=versions.len() as i32).collect::<Vec<_>>(),
            "{name}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_list_is_per_project_keyset_and_hides_archived() {
    let (t, db) = setup().await;
    let o = org(&t, "a").await;
    let mut p1 = Vec::new();
    for n in 0..5 {
        p1.push(create(&db, &o, o.p1, &format!("a{n}")).await.unwrap().id);
    }
    let other = create(&db, &o, o.p2, "b").await.unwrap().id;
    t.owner()
        .await
        .execute(
            "UPDATE agent_definition SET archived_at = now() WHERE id = $1",
            &[&p1[1]],
        )
        .await
        .unwrap();
    let c = db.client().await.unwrap();
    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let page = agents::list_agent_definitions(&c, o.p1, after, 2)
            .await
            .unwrap();
        assert!(page.len() <= 2);
        seen.extend(page.iter().map(|r| r.id));
        match page.last() {
            Some(last) if page.len() == 2 => after = Some(last.id),
            _ => break,
        }
    }
    let mut want: Vec<Uuid> = p1.iter().copied().filter(|i| *i != p1[1]).collect();
    want.sort();
    assert_eq!(seen, want);
    assert!(!seen.contains(&other));
    // `get` shows an archived row: runs of older versions still name it.
    assert!(
        agents::get_agent_definition(&c, p1[1])
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frameworks_are_listed_by_id_with_paging_and_the_enabled_flag() {
    let (t, db) = setup().await;
    let _ = &t;
    let c = db.client().await.unwrap();
    assert_eq!(
        agents::get_framework_enabled(&c, "claude-code")
            .await
            .unwrap(),
        Some(true)
    );
    assert_eq!(
        agents::get_framework_enabled(&c, "codex").await.unwrap(),
        Some(false)
    );
    assert_eq!(
        agents::get_framework_enabled(&c, "nope").await.unwrap(),
        None
    );
    let mut ids = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let page = agents::list_frameworks(&c, after.as_deref(), 3)
            .await
            .unwrap();
        ids.extend(page.iter().map(|f| (f.id.clone(), f.enabled)));
        match page.last() {
            Some(last) if page.len() == 3 => after = Some(last.id.clone()),
            _ => break,
        }
    }
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids, sorted);
    assert_eq!(ids.len(), 7);
    assert_eq!(ids.iter().filter(|(_, e)| *e).count(), 1);
    assert!(ids.contains(&("claude-code".to_owned(), true)));
}

async fn capability(t: &TestDb, node: Uuid, key: &str, value: &Value) {
    t.owner()
        .await
        .execute(
            "INSERT INTO node_capability (node_id, key, value) VALUES ($1, $2, $3)",
            &[&node, &key, value],
        )
        .await
        .unwrap();
}

async fn online(t: &TestDb, node: Uuid) {
    t.owner()
        .await
        .execute(
            "UPDATE execution_node SET status = 'online' WHERE id = $1",
            &[&node],
        )
        .await
        .unwrap();
}

/// The framework list must not show a fact of a node that the caller cannot see (`GET /nodes`
/// hides it too): another organization, a node that is not online, and keys that were not asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn capabilities_come_only_from_online_nodes_the_caller_can_see() {
    let (t, db) = setup().await;
    let a = org(&t, "a").await;
    let b = org(&t, "b").await;
    let owner = t.owner().await;
    let reader = seed_user(&owner, "reader@example.test").await;
    let outsider = seed_user(&owner, "outsider@example.test").await;
    {
        let mut conn = db.client().await.unwrap();
        let tx = begin(&mut conn).await.unwrap();
        projects::upsert_membership(&tx, reader, a.id, None, None, MemberRole::Viewer, a.user)
            .await
            .unwrap();
        commit(tx).await.unwrap();
    }
    let visible = seed_node(&owner, a.id).await;
    let other_org = seed_node(&owner, b.id).await;
    let pending = seed_node(&owner, a.id).await;
    for n in [visible, other_org] {
        online(&t, n).await;
    }
    let key = "adapter/claude-code";
    capability(&t, visible, key, &json!({"status": "healthy"})).await;
    capability(&t, visible, "adapter/codex", &json!({"status": "healthy"})).await;
    capability(&t, visible, "os", &json!({"status": "healthy"})).await;
    capability(&t, other_org, key, &json!({"status": "degraded"})).await;
    capability(&t, pending, key, &json!({"status": "unavailable"})).await;

    let c = db.client().await.unwrap();
    let keys = vec![key.to_owned()];
    let got = agents::list_adapter_capabilities(&c, reader, &keys)
        .await
        .unwrap();
    assert_eq!(got, vec![(key.to_owned(), json!({"status": "healthy"}))]);
    // A user with no membership sees no node, so no value at all.
    assert!(
        agents::list_adapter_capabilities(&c, outsider, &keys)
            .await
            .unwrap()
            .is_empty()
    );
    // The member of the other organization sees only that organization's node.
    let member_b = seed_user(&owner, "member-b@example.test").await;
    {
        let mut conn = db.client().await.unwrap();
        let tx = begin(&mut conn).await.unwrap();
        projects::upsert_membership(
            &tx,
            member_b,
            b.id,
            None,
            None,
            MemberRole::Operator,
            b.user,
        )
        .await
        .unwrap();
        commit(tx).await.unwrap();
    }
    assert_eq!(
        agents::list_adapter_capabilities(&c, member_b, &keys)
            .await
            .unwrap(),
        vec![(key.to_owned(), json!({"status": "degraded"}))]
    );
    // Several keys at once: only the ones named.
    let both = vec![key.to_owned(), "adapter/codex".to_owned()];
    assert_eq!(
        agents::list_adapter_capabilities(&c, reader, &both)
            .await
            .unwrap()
            .len(),
        2
    );
}

/// A definition cannot be changed after it was written (only `archived_at`), also by the app role.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_app_role_cannot_change_a_stored_version() {
    let (t, db) = setup().await;
    let o = org(&t, "a").await;
    let r = create(&db, &o, o.p1, "x").await.unwrap();
    let app = t.app().await;
    assert!(
        app.execute(
            "UPDATE agent_definition SET prompt_template = 'changed' WHERE id = $1",
            &[&r.id],
        )
        .await
        .is_err()
    );
    assert!(
        app.execute("DELETE FROM agent_definition WHERE id = $1", &[&r.id])
            .await
            .is_err()
    );
}
