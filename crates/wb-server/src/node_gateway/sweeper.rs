//! The sweeper (docs/specs/WB-008-tasks.md 2.10, 2.12): once per heartbeat interval a silent `online`
//! node becomes `unreachable`, in one transaction per node with its event. It also sets the gauge
//! `wb_nodes`. It runs inside the future of the node listener.

use std::sync::Arc;
use std::time::Duration;

use time::OffsetDateTime;
use tokio::time::{MissedTickBehavior, interval};
use uuid::Uuid;
use wb_domain::event::{EventPayload, NodeUnavailablePayload, NodeUnavailableReason};
use wb_store::StoreError;
use wb_store::db::Conn;

use crate::node_gateway::{Gateway, append_node_event};

/// The start-up grace of this process (ADR-0018 point 2): `from` is database time of the first tick
/// that succeeds, at the start, again after a failed one, and again after a gap of more than a lease.
// ponytail: per process; P0 runs one control plane.
#[derive(Debug, Clone, Copy)]
pub(super) struct Grace {
    pub from: OffsetDateTime,
    pub until: OffsetDateTime,
    /// Database time of the last tick that succeeded.
    pub last: OffsetDateTime,
}

/// Ticks until the stop signal, also in the middle of a tick.
pub async fn run(gw: Arc<Gateway>) {
    let sweeping = async {
        let mut ticks = interval(Duration::from_millis(gw.config.heartbeat_ms));
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut grace = None;
        loop {
            ticks.tick().await;
            tick(&gw, &mut grace).await;
        }
    };
    tokio::select! {
        () = gw.live.stopped() => {}
        () = sweeping => {}
    }
}

/// One tick within the task limit; a failed or unanswered one is logged and forgets the grace.
pub(super) async fn tick(gw: &Gateway, grace: &mut Option<Grace>) {
    let why = match gw.live.within_limit(sweep(gw, grace)).await {
        Some(Ok(())) => return,
        Some(Err(e)) => e.to_string(),
        None => "no answer within the time limit".into(),
    };
    tracing::error!(kind = "node_sweep_failed", error = %why, "sweep failed");
    // The database was away: the nodes get the grace again.
    *grace = None;
}

/// One tick, on one connection.
pub(super) async fn sweep(gw: &Gateway, grace: &mut Option<Grace>) -> Result<(), StoreError> {
    let lease = i64::try_from(gw.config.lease_ms()).unwrap_or(i64::MAX);
    let mut conn = gw.db.client().await?;
    let now = wb_store::nodes::get_database_time(&conn).await?;
    let g = match *grace {
        Some(g) if now - g.last <= time::Duration::milliseconds(lease) => g,
        // Also after a sleep of the machine or a hung database: the nodes could not be heard.
        _ => {
            let after = i64::try_from(gw.config.startup_grace_ms()).unwrap_or(i64::MAX);
            let until = now + time::Duration::milliseconds(after);
            Grace {
                from: now,
                until,
                last: now,
            }
        }
    };
    for node_id in wb_store::nodes::list_nodes_silent(&conn, lease).await? {
        // One node that cannot be written does not keep the others waiting. A lost database
        // also fails the count below, which fails the tick.
        if let Err(e) = mark(&mut conn, node_id, lease, g).await {
            tracing::error!(kind = "node_sweep_failed", node_id = %node_id, error = %e, "node not swept");
        }
    }
    let counts = wb_store::nodes::count_nodes_by_status(&conn).await?;
    gw.metrics.set_nodes(&counts);
    *grace = Some(Grace { last: now, ..g });
    Ok(())
}

/// `unreachable` with its one event, when the node still is silent.
async fn mark(conn: &mut Conn, node_id: Uuid, lease: i64, grace: Grace) -> Result<(), StoreError> {
    let tx = wb_store::db::begin(conn).await?;
    // A held row fails this node only, and the tick goes on with the next.
    // ponytail: 2 s each, so 10 held rows use up the tick. They also widen the gap between ticks,
    // and a gap over a lease restarts the grace: with WB_HEARTBEAT_MS=1000 and
    // WB_LEASE_HEARTBEATS=2 one held row per tick does it, at the defaults it cannot happen. Sweep
    // the rows concurrently if either shows.
    wb_store::db::limit_lock_wait(&tx).await?;
    let Some((organization_id, at)) =
        wb_store::nodes::update_node_unreachable(&tx, node_id, lease, grace.until, grace.from)
            .await?
    else {
        return Ok(());
    };
    let payload = EventPayload::NodeUnavailable(NodeUnavailablePayload {
        reason: NodeUnavailableReason::MissedHeartbeats,
    });
    append_node_event(&tx, node_id, organization_id, &payload, at).await?;
    wb_store::db::commit(tx).await?;
    tracing::warn!(kind = "node_unreachable", node_id = %node_id, "node missed its heartbeats");
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::node_gateway::testing::{TestDb, gateway};

    /// A node whose row another session holds does not use up the tick of the others.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_held_node_row_does_not_keep_the_other_nodes_waiting() {
        let db = TestDb::create().await;
        let gw = gateway(&db).await;
        let (org, caller) = db.org_and_user("viewer", false).await;
        let (held, free) = (Uuid::now_v7(), Uuid::now_v7());
        for (name, node) in [("held", held), ("free", free)] {
            db.run(&format!(
                "INSERT INTO execution_node
                     (id, organization_id, name, kind, owner_user_id, status, enrolled_at)
                 VALUES ('{node}', '{org}', '{name}', 'personal', '{}', 'online',
                         now() - interval '1 hour')",
                caller.user_id
            ))
            .await;
            db.run(&format!(
                "INSERT INTO event_stream (stream_id, kind, organization_id, node_id)
                 VALUES ('{node}', 'node', '{org}', '{node}')"
            ))
            .await;
        }
        let now = wb_store::nodes::get_database_time(&db.sql().await)
            .await
            .expect("time");
        // A grace that is long over.
        let mut grace = Some(Grace {
            from: OffsetDateTime::UNIX_EPOCH,
            until: OffsetDateTime::UNIX_EPOCH,
            last: now,
        });
        let lock = db.sql().await;
        lock.batch_execute(&format!(
            "BEGIN; SELECT 1 FROM execution_node WHERE id = '{held}' FOR UPDATE"
        ))
        .await
        .expect("lock");

        // Above the 2 s of one held row, below `statement_timeout`.
        gw.live.task_limit_ms.store(8000, Ordering::Relaxed);
        tick(&gw, &mut grace).await;
        assert!(grace.is_some(), "the tick ended in time");
        let marked = format!(
            "SELECT count(*) FROM execution_node WHERE id = '{free}' AND status = 'unreachable'"
        );
        assert_eq!(db.count(&marked).await, 1);

        lock.batch_execute("ROLLBACK").await.expect("unlock");
        drop((lock, gw));
        db.drop_database().await;
    }

    /// 9B-05: a tick that gets no answer ends at its limit, and the next one works.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_tick_past_its_limit_ends_and_forgets_the_grace() {
        let db = TestDb::create().await;
        let gw = gateway(&db).await;
        let mut grace = None;
        tick(&gw, &mut grace).await;
        assert!(grace.is_some(), "a good tick");

        gw.live.task_limit_ms.store(500, Ordering::Relaxed);
        let lock = db.sql().await;
        lock.batch_execute("BEGIN; LOCK TABLE execution_node IN ACCESS EXCLUSIVE MODE")
            .await
            .expect("lock");
        tokio::time::timeout(Duration::from_secs(5), tick(&gw, &mut grace))
            .await
            .expect("the tick ended at its limit");
        assert!(grace.is_none());

        lock.batch_execute("ROLLBACK").await.expect("unlock");
        gw.live.task_limit_ms.store(20_000, Ordering::Relaxed);
        tick(&gw, &mut grace).await;
        assert!(grace.is_some(), "the next tick");
        drop((lock, gw));
        db.drop_database().await;
    }
}
