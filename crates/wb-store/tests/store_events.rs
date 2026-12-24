//! The daemon stream functions of `events` (docs/specs/WB-008-tasks.md 2.18).

#[expect(
    dead_code,
    reason = "shared helper module; each test file uses a part of it"
)]
mod common;

use std::sync::Arc;

use common::{Session, TestDb, seed_execution_chain, seed_node, seed_org};
use serde_json::json;
use uuid::Uuid;
use wb_store::db::{begin, commit};
use wb_store::events::{
    Placeholder, count_new_daemon_streams, count_quarantined, get_stream_id_taken,
    insert_daemon_stream, insert_node_stream, insert_quarantined, list_claimed_event_ids,
    lock_daemon_stream, update_daemon_stream_seq,
};
use wb_store::{Db, migrate};

struct World {
    db: Arc<Db>,
    owner: Session,
    org: Uuid,
    node: Uuid,
    other: Uuid,
    /// Last, so that the connections are gone when the database is dropped.
    _t: TestDb,
}

async fn world() -> World {
    let t = TestDb::create().await;
    migrate(&t.owner_url).await.expect("migrate");
    let db = Arc::new(Db::connect(&t.app_url, 8).await.expect("connect"));
    let owner = t.owner().await;
    let org = seed_org(&owner, "acme").await;
    let node = seed_node(&owner, org).await;
    let other = seed_node(&owner, org).await;
    World {
        db,
        owner,
        org,
        node,
        other,
        _t: t,
    }
}

/// A daemon stream of `node`.
async fn stream_of(w: &World, node: Uuid) -> Uuid {
    let stream = Uuid::now_v7();
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    assert!(
        insert_daemon_stream(&tx, stream, node, w.org)
            .await
            .unwrap()
    );
    commit(tx).await.unwrap();
    stream
}

fn placeholder(seq: i64, claimed: Option<Uuid>) -> Placeholder<'static> {
    Placeholder {
        seq,
        event_id: Uuid::now_v7(),
        correlation_id: Uuid::now_v7(),
        event_type: "UNKNOWN",
        payload: json!({ "claimedEventId": claimed }),
    }
}

async fn stored(w: &World, stream: Uuid, node: Uuid, rows: &[Placeholder<'_>]) {
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    insert_quarantined(&tx, stream, w.org, node, rows)
        .await
        .unwrap();
    commit(tx).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_daemon_stream_of_the_node_is_locked_and_moved() {
    let w = world().await;
    let mine = stream_of(&w, w.node).await;
    let theirs = stream_of(&w, w.other).await;
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    assert!(insert_node_stream(&tx, w.node, w.org).await.unwrap());
    assert_eq!(
        lock_daemon_stream(&tx, mine, w.node).await.unwrap(),
        Some(0)
    );
    for foreign in [theirs, w.node, Uuid::now_v7()] {
        assert_eq!(
            lock_daemon_stream(&tx, foreign, w.node).await.unwrap(),
            None
        );
    }
    // A foreign row is not locked.
    w.owner
        .query(
            "SELECT 1 FROM event_stream WHERE stream_id = $1 FOR UPDATE NOWAIT",
            &[&theirs],
        )
        .await
        .expect("not locked");
    update_daemon_stream_seq(&tx, mine, 7).await.unwrap();
    update_daemon_stream_seq(&tx, w.node, 7).await.unwrap();
    assert!(
        !insert_daemon_stream(&tx, mine, w.node, w.org)
            .await
            .unwrap()
    );
    assert!(
        !insert_daemon_stream(&tx, theirs, w.node, w.org)
            .await
            .unwrap()
    );
    commit(tx).await.unwrap();
    let seqs: Vec<i64> = w
        .owner
        .query(
            "SELECT last_seq FROM event_stream WHERE stream_id = ANY($1) ORDER BY last_seq",
            &[&vec![mine, theirs, w.node]],
        )
        .await
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(seqs, [0, 0, 7], "the node stream is not a daemon stream");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_id_is_taken_by_a_worker_a_foreign_stream_or_the_boot_of_another_node() {
    let w = world().await;
    let mine = stream_of(&w, w.node).await;
    let theirs = stream_of(&w, w.other).await;
    let mut conn = w.db.client().await.unwrap();
    let tx = begin(&mut conn).await.unwrap();
    insert_node_stream(&tx, w.node, w.org).await.unwrap();
    commit(tx).await.unwrap();
    let (my_boot, their_boot, worker) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    for (node, boot) in [(w.node, my_boot), (w.other, their_boot)] {
        w.owner
            .execute(
                "UPDATE execution_node SET last_boot_id = $2 WHERE id = $1",
                &[&node, &boot],
            )
            .await
            .unwrap();
    }
    let chain = seed_execution_chain(&w.owner, "chain").await;
    w.owner
        .execute(
            "INSERT INTO worker_instance (id, organization_id, agent_execution_id, attempt, fence,
                                          node_id)
             VALUES ($1, $2, $3, 1, 1, $4)",
            &[&worker, &chain.tenancy.org, &chain.execution, &chain.node],
        )
        .await
        .unwrap();

    let taken = async |id| get_stream_id_taken(&conn, id, w.node).await.unwrap();
    for free in [mine, my_boot, Uuid::now_v7()] {
        assert!(!taken(free).await);
    }
    for (what, id) in [
        ("a worker", worker),
        ("a daemon stream of another node", theirs),
        ("a node stream", w.node),
        ("the boot of another node", their_boot),
    ] {
        assert!(taken(id).await, "{what}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_counts_hold_one_node_and_one_hour() {
    let w = world().await;
    let conn = w.db.client().await.unwrap();
    assert_eq!(
        count_new_daemon_streams(&conn, w.node).await.unwrap(),
        (0, 0)
    );
    let old = stream_of(&w, w.node).await;
    let young = stream_of(&w, w.node).await;
    let theirs = stream_of(&w, w.other).await;
    w.owner
        .execute(
            "UPDATE event_stream SET created_at = now() - interval '50 minutes'
             WHERE stream_id = $1",
            &[&old],
        )
        .await
        .unwrap();
    let (n, retry) = count_new_daemon_streams(&conn, w.node).await.unwrap();
    assert_eq!(n, 2);
    assert!((540_000..=600_000).contains(&retry), "{retry}");
    w.owner
        .execute(
            "UPDATE event_stream SET created_at = now() - interval '61 minutes'
             WHERE stream_id = $1",
            &[&old],
        )
        .await
        .unwrap();
    assert_eq!(count_new_daemon_streams(&conn, w.node).await.unwrap().0, 1);

    stored(
        &w,
        young,
        w.node,
        &[placeholder(1, None), placeholder(2, None)],
    )
    .await;
    stored(&w, theirs, w.other, &[placeholder(1, None)]).await;
    assert_eq!(count_quarantined(&conn, w.node).await.unwrap(), 2);
    // Neither an older placeholder nor an accepted event counts.
    for (seq, disposition, age) in [(3_i64, "quarantined", 61), (4, "accepted", 1)] {
        w.owner
            .execute(
                &format!(
                    "INSERT INTO platform_event (stream_id, seq, event_id, event_type,
                         schema_version, organization_id, node_id, source_type, source_id,
                         correlation_id, occurred_at, payload, disposition, recorded_at)
                     VALUES ($1, $2, gen_random_uuid(), 'UNKNOWN', 1, $3, $4, 'daemon', 'n',
                             gen_random_uuid(), now(), '{{}}', '{disposition}',
                             now() - interval '{age} minutes')"
                ),
                &[&young, &seq, &w.org, &w.node],
            )
            .await
            .unwrap();
    }
    assert_eq!(count_quarantined(&conn, w.node).await.unwrap(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_placeholder_holds_its_number_and_the_claimed_event_id() {
    let w = world().await;
    let stream = stream_of(&w, w.node).await;
    let claimed = Uuid::now_v7();
    stored(
        &w,
        stream,
        w.node,
        &[placeholder(1, Some(claimed)), placeholder(2, None)],
    )
    .await;
    let conn = w.db.client().await.unwrap();
    assert_eq!(
        list_claimed_event_ids(&conn, stream, 1, 9).await.unwrap(),
        [(1, Some(claimed)), (2, None)]
    );
    assert_eq!(
        list_claimed_event_ids(&conn, stream, 2, 2).await.unwrap(),
        [(2, None)]
    );
    let row = w
        .owner
        .query_one(
            "SELECT disposition, source_type, source_id, schema_version, node_id, organization_id,
                    num_nonnulls(workspace_id, project_id, workflow_run_id, task_id, execution_id,
                                 worker_id, fence, causation_id)
             FROM platform_event WHERE stream_id = $1 AND seq = 1",
            &[&stream],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, &str>(0), "quarantined");
    assert_eq!(row.get::<_, &str>(1), "daemon");
    assert_eq!(row.get::<_, String>(2), w.node.to_string());
    assert_eq!(row.get::<_, i32>(3), 1);
    assert_eq!(row.get::<_, Uuid>(4), w.node);
    assert_eq!(row.get::<_, Uuid>(5), w.org);
    assert_eq!(row.get::<_, i32>(6), 0);
}
