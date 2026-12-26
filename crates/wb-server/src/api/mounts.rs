//! The mount list (docs/specs/WB-003-tasks.md 2.14): every route the server serves. A route that is
//! not mounted here and not in `planned-routes.txt` fails the unit test below (CI-08).

use crate::api::router::Mount;
use crate::api::{agents, audit, auth, members, nodes, ops, runs, tenancy, workflows};

/// Rows of the route table that are not mounted yet. The list can only shrink: lowering this
/// constant is the only allowed edit (3B-27). After WB-003 part A: 54, part B: 38; after WB-008 part A: 35, part C: 32; after WB-011 11A-T1: 28, 11A-T3: 22.
/// Read by the unit test only.
#[cfg(test)]
pub const MAX_PLANNED: usize = 22;

pub fn all() -> Vec<Mount> {
    let mut mounts = ops::mounts();
    mounts.extend(auth::handlers::mounts());
    mounts.extend(auth::users::mounts());
    mounts.extend(audit::mounts());
    mounts.extend(tenancy::mounts());
    mounts.extend(members::mounts());
    mounts.extend(nodes::mounts());
    mounts.extend(agents::mounts());
    mounts.extend(workflows::mounts());
    mounts.extend(runs::mounts());
    mounts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::router::{check_mounted, planned};
    use crate::api::routes::ROUTES;

    /// 3B-24: the mounted set and the planned set split the route table exactly, with no duplicate.
    #[test]
    fn mounted_and_planned_routes_are_exactly_the_route_table() {
        let mounts = all();
        let mounted: Vec<_> = mounts.iter().map(|m| (m.method, m.path)).collect();
        let planned = planned();
        assert_eq!(check_mounted(&mounted, &planned), Vec::<String>::new());
        assert_eq!(mounted.len() + planned.len(), ROUTES.len());
    }

    /// 3B-27: the list can only shrink.
    #[test]
    fn the_planned_list_does_not_grow() {
        assert!(planned().len() <= MAX_PLANNED);
    }

    /// `all()` builds a router without the panic of a path registered twice (`Router::route` panics
    /// on a duplicate (method, path), `MethodRouter::merge` too).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_mount_list_builds_a_router() {
        let state = crate::api::state::testing::state().await;
        let _ = crate::api::router::build(state, all());
    }
}
