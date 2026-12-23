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

/// One tick; a failed one is logged and forgets the grace.
pub(super) async fn tick(gw: &Gateway, grace: &mut Option<Grace>) {
    if let Err(e) = sweep(gw, grace).await {
        tracing::error!(kind = "node_sweep_failed", error = %e, "sweep failed");
        // The database was away: the nodes get the grace again.
        *grace = None;
    }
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
