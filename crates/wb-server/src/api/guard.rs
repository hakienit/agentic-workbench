//! The one permission check every handler with a permission label calls (docs/specs/WB-003-tasks.md
//! 2.13). It loads the scope chain from the stored rows, decides with `policy::decide`, maps `Deny`
//! to 403 and `Hidden` to 404, and records a refused state-changing call as a `denied` audit record
//! in its own transaction (the refused one rolled back, so the record must not share it). Since D-2
//! (PM, 2026-12-15) only the first 403 per (actor, attempted action) and 60-second window is
//! recorded; every 403 is counted in `wb_authz_denied_total{action}`.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::json;
use uuid::Uuid;
use wb_domain::entity::{ActorType, AuditOutcome};
use wb_store::audit::NewAudit;

use crate::api::error::ApiError;
use crate::api::routes::Permission;
use crate::api::state::{AppState, Caller, append_alone};
use crate::policy::{self, Decision, ScopeRoles};

pub enum Target {
    /// Installation-wide permission (`user.manage`, `org.create`, `audit.read`, ...): no scope.
    Installation,
    /// The scope of the object, loaded from its stored row (never from the request body).
    Scope(wb_store::projects::ScopeRef),
}

/// Labels that are not permissions: they are never routed through `check` (a handler with one of
/// them has no guard call). `NodeEnrollPersonal` is one of them, decided by the node rule.
fn is_unguarded_label(perm: Permission) -> bool {
    matches!(
        perm,
        Permission::Public
            | Permission::Authenticated
            | Permission::NodeOwner
            | Permission::MetricsBearer
            | Permission::NodeEnrollPersonal
    )
}

/// `policy::decide` plus the one rule it does not model (docs/p0/08 section 2): `policy.edit` at an
/// organization needs the installation-admin flag as well as the role. Only an `Allow` is lowered
/// to `Deny`; `Hidden` stays 404 (no role at the organization).
pub fn final_decision(
    perm: Permission,
    target: &Target,
    is_installation_admin: bool,
    roles: Option<&ScopeRoles>,
) -> Decision {
    let decision = policy::decide(perm, is_installation_admin, roles);
    let at_organization = matches!(
        target,
        Target::Scope(wb_store::projects::ScopeRef::Organization(_))
    );
    if decision == Decision::Allow
        && perm == Permission::PolicyEdit
        && at_organization
        && !is_installation_admin
    {
        Decision::Deny
    } else {
        decision
    }
}

/// Window of the `denied` record per (actor, action) (D-2).
const DENY_WINDOW: Duration = Duration::from_secs(60);
/// Entries of the window map. `ponytail:` users times `WRITE_ACTIONS` is the natural bound; the cap
/// is the hard one. More than 100 000 live pairs evict the oldest (that pair is audited once more).
const MAX_DENY_ENTRIES: usize = 100_000;

type DenyKey = (Uuid, &'static str);

#[derive(Default)]
struct Slots {
    seq: u64,
    /// Key to (position in `order`, start of its window).
    map: HashMap<DenyKey, (u64, Instant)>,
    /// Oldest window first. A window never moves (a repeat inside it changes nothing), so the order
    /// of insertion is the order of expiry and no operation scans the map.
    order: BTreeMap<u64, DenyKey>,
}

impl Slots {
    fn remove(&mut self, key: &DenyKey) {
        if let Some((seq, _)) = self.map.remove(key) {
            self.order.remove(&seq);
        }
    }

    fn pop_front(&mut self) {
        if let Some((_, key)) = self.order.pop_first() {
            self.map.remove(&key);
        }
    }
}

/// In-memory, per process, lost on restart (the first 403 is audited again; accepted, D-2).
pub struct DenyWindow {
    max_entries: usize,
    inner: Mutex<Slots>,
}

impl Default for DenyWindow {
    fn default() -> DenyWindow {
        DenyWindow::with_cap(MAX_DENY_ENTRIES)
    }
}

impl DenyWindow {
    fn with_cap(max_entries: usize) -> DenyWindow {
        DenyWindow {
            max_entries: max_entries.max(1),
            inner: Mutex::new(Slots::default()),
        }
    }

    /// `true`: this is the first 403 of the window and the slot is now taken, so the caller appends
    /// the record. `false`: inside a window, append nothing. The window is fixed from the first 403,
    /// so a steady flood is audited once per window.
    pub(crate) fn reserve(&self, user_id: Uuid, action: &'static str, now: Instant) -> bool {
        let key = (user_id, action);
        let mut slots = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        match slots.map.get(&key) {
            Some((_, start)) if now.saturating_duration_since(*start) < DENY_WINDOW => {
                return false;
            }
            Some(_) => slots.remove(&key),
            None => {}
        }
        // Expired windows leave from the front, then the oldest one if the map is still full.
        while let Some(k) = slots.order.first_key_value().map(|(_, k)| *k) {
            let expired = slots
                .map
                .get(&k)
                .is_some_and(|(_, start)| now.saturating_duration_since(*start) >= DENY_WINDOW);
            if !expired {
                break;
            }
            slots.pop_front();
        }
        if slots.map.len() >= self.max_entries {
            slots.pop_front();
        }
        slots.seq += 1;
        let seq = slots.seq;
        slots.order.insert(seq, key);
        slots.map.insert(key, (seq, now));
        true
    }

    /// Gives the slot back after a failed append, only if it is still the reservation made at
    /// `reserved_at` (it may have expired and been taken again).
    pub(crate) fn release(&self, user_id: Uuid, action: &'static str, reserved_at: Instant) {
        let key = (user_id, action);
        let mut slots = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if slots
            .map
            .get(&key)
            .is_some_and(|(_, at)| *at == reserved_at)
        {
            slots.remove(&key);
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .map
            .len()
    }
}

/// Holds a reserved slot until the append is done; dropping it armed (the append failed, or the
/// handler was cancelled) gives the slot back.
struct Reservation<'a> {
    window: &'a DenyWindow,
    user_id: Uuid,
    action: &'static str,
    at: Instant,
    armed: bool,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.window.release(self.user_id, self.action, self.at);
        }
    }
}

/// `target_type` of the `denied` record for the attempted action (the table of 2.11).
fn target_type(action: &str) -> &'static str {
    match action.split('.').next() {
        Some("user") => "app_user",
        Some("organization") => "organization",
        Some("workspace") => "workspace",
        Some("project") => "project",
        Some("membership") => "membership",
        Some("audit") => "audit_record",
        Some("install") => "installation",
        Some("node") => "execution_node",
        Some("agent_definition") => "agent_definition",
        Some("workflow_definition") => "workflow_definition",
        Some("run") => "workflow_run",
        _ => "unknown",
    }
}

/// Returns the chain on `Allow` for a `Target::Scope` (`None` for `Target::Installation`), so the
/// handler uses the stored organization and workspace ids and never ids from the body.
///
/// `deny_action` is the audit action the caller attempted; handlers pass it on state-changing routes
/// and `None` on reads. A failed append answers 500.
pub async fn check(
    state: &AppState,
    caller: &Caller,
    perm: Permission,
    target: Target,
    deny_action: Option<&'static str>,
) -> Result<Option<wb_store::projects::ScopeChain>, ApiError> {
    if is_unguarded_label(perm) {
        // A programming error, not a caller error: refuse (deny by default) and say so in the log.
        tracing::error!(
            kind = "guard_misuse",
            permission = perm.as_str(),
            "guard::check called with a label that is not a permission"
        );
        return Err(ApiError::internal());
    }
    let chain = match &target {
        Target::Installation => None,
        Target::Scope(scope) => {
            let conn = state.db.client().await?;
            match wb_store::projects::scope_chain(&conn, caller.user_id, *scope).await? {
                Some(chain) => Some(chain),
                None => return Err(ApiError::not_found()),
            }
        }
    };
    let roles = chain.as_ref().map(|c| ScopeRoles {
        org: c.org_role,
        workspace: c.workspace_role,
        project: c.project_role,
    });
    match final_decision(perm, &target, caller.is_installation_admin, roles.as_ref()) {
        Decision::Allow => Ok(chain),
        Decision::Hidden => Err(ApiError::not_found()),
        Decision::Deny => {
            if let Some(action) = deny_action {
                append_denied(state, caller, chain.as_ref(), action).await?;
            }
            Err(ApiError::forbidden())
        }
    }
}

/// `check` for a scoped route: the chain of the stored rows, never an `Option`. `check` returns a
/// chain for every `Target::Scope`; none is a programming error of the guard, answered 500.
pub async fn check_scope(
    state: &AppState,
    caller: &Caller,
    perm: Permission,
    deny_action: Option<&'static str>,
    scope: wb_store::projects::ScopeRef,
) -> Result<wb_store::projects::ScopeChain, ApiError> {
    check(state, caller, perm, Target::Scope(scope), deny_action)
        .await?
        .ok_or_else(|| ApiError::internal_logged("guard returned no scope chain for a scope"))
}

/// The 403 of a write route (D-2): counts it in `wb_authz_denied_total{action}` and appends the
/// `denied` record, in its own transaction, when it is the first of its (actor, action) window.
/// Also used by `projects` for the 403 of the recheck under the organization lock (3B-05). The slot
/// is reserved before the append and given back if it fails, which answers 500 and counts nothing
/// (it is not a 403).
pub(crate) async fn append_denied(
    state: &AppState,
    caller: &Caller,
    chain: Option<&wb_store::projects::ScopeChain>,
    action: &'static str,
) -> Result<(), ApiError> {
    append_denied_at(state, caller, chain, action, None, Instant::now()).await
}

/// `append_denied` for a refused call that names an existing object: the record holds its id
/// (a re-enrollment token names the node).
pub(crate) async fn append_denied_on(
    state: &AppState,
    caller: &Caller,
    chain: Option<&wb_store::projects::ScopeChain>,
    action: &'static str,
    target_id: Option<Uuid>,
) -> Result<(), ApiError> {
    append_denied_at(state, caller, chain, action, target_id, Instant::now()).await
}

async fn append_denied_at(
    state: &AppState,
    caller: &Caller,
    chain: Option<&wb_store::projects::ScopeChain>,
    action: &'static str,
    target_id: Option<Uuid>,
    now: Instant,
) -> Result<(), ApiError> {
    if !state.denied_window.reserve(caller.user_id, action, now) {
        state.metrics.authz_denied(action);
        tracing::info!(
            kind = "authz_denied_suppressed",
            actor_id = %caller.user_id,
            action = action,
            organization_id = %chain.map_or_else(String::new, |c| c.organization_id.to_string()),
            "403 inside the denied-record window: counted, not audited"
        );
        return Ok(());
    }
    let mut slot = Reservation {
        window: &state.denied_window,
        user_id: caller.user_id,
        action,
        at: now,
        armed: true,
    };
    append_alone(
        state,
        &NewAudit {
            organization_id: chain.map(|c| c.organization_id),
            actor_type: ActorType::User,
            actor_id: Some(caller.user_id),
            action,
            target_type: target_type(action),
            target_id: target_id.map(|id| id.to_string()),
            outcome: AuditOutcome::Denied,
            correlation_id: caller.request_id,
            details: json!({}),
            client_ip: caller.client_ip,
        },
    )
    .await?;
    slot.armed = false;
    state.metrics.authz_denied(action);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::state::testing::{error_code, state};
    use crate::metrics::WRITE_ACTIONS;
    use axum::response::IntoResponse;
    use uuid::Uuid;
    use wb_domain::entity::MemberRole;

    fn org() -> Target {
        Target::Scope(wb_store::projects::ScopeRef::Organization(Uuid::nil()))
    }

    fn roles(org: Option<MemberRole>) -> ScopeRoles {
        ScopeRoles {
            org,
            ..ScopeRoles::default()
        }
    }

    fn caller(admin: bool) -> Caller {
        Caller {
            user_id: Uuid::nil(),
            email: "a@example.com".into(),
            display_name: "A".into(),
            is_installation_admin: admin,
            session_id: "0".repeat(64),
            client_ip: None,
            request_id: None,
        }
    }

    #[test]
    fn policy_edit_at_an_organization_needs_the_installation_flag_as_well_as_the_role() {
        let admin_role = roles(Some(MemberRole::Admin));
        let p = Permission::PolicyEdit;
        // role admin without the flag: refused (the rule `decide` does not model)
        assert_eq!(
            final_decision(p, &org(), false, Some(&admin_role)),
            Decision::Deny
        );
        // role admin with the flag: allowed
        assert_eq!(
            final_decision(p, &org(), true, Some(&admin_role)),
            Decision::Allow
        );
        // the flag alone gives nothing at scope level: no role is still 404
        assert_eq!(
            final_decision(p, &org(), true, Some(&roles(None))),
            Decision::Hidden
        );
        assert_eq!(final_decision(p, &org(), true, None), Decision::Hidden);
        // a role that lacks the permission stays Deny with or without the flag
        let viewer = roles(Some(MemberRole::Viewer));
        assert_eq!(
            final_decision(p, &org(), true, Some(&viewer)),
            Decision::Deny
        );
    }

    #[test]
    fn policy_edit_below_the_organization_follows_the_role_table_only() {
        let admin_role = ScopeRoles {
            workspace: Some(MemberRole::Admin),
            ..ScopeRoles::default()
        };
        let ws = Target::Scope(wb_store::projects::ScopeRef::Workspace(Uuid::nil()));
        let prj = Target::Scope(wb_store::projects::ScopeRef::Project(Uuid::nil()));
        for t in [&ws, &prj] {
            assert_eq!(
                final_decision(Permission::PolicyEdit, t, false, Some(&admin_role)),
                Decision::Allow
            );
        }
    }

    #[test]
    fn the_extra_rule_touches_no_other_permission() {
        let admin_role = roles(Some(MemberRole::Admin));
        for p in [
            Permission::OrgManage,
            Permission::MemberManage,
            Permission::ScopeRead,
        ] {
            assert_eq!(
                final_decision(p, &org(), false, Some(&admin_role)),
                Decision::Allow,
                "{p:?}"
            );
        }
        assert_eq!(
            final_decision(Permission::UserManage, &Target::Installation, true, None),
            Decision::Allow
        );
        assert_eq!(
            final_decision(Permission::UserManage, &Target::Installation, false, None),
            Decision::Deny
        );
    }

    #[test]
    fn target_type_follows_the_audit_table() {
        for (action, ty) in [
            ("user.created", "app_user"),
            ("user.password_changed", "app_user"),
            ("organization.created", "organization"),
            ("workspace.created", "workspace"),
            ("project.created", "project"),
            ("membership.set", "membership"),
            ("membership.removed", "membership"),
            ("audit.read", "audit_record"),
            ("node.disabled", "execution_node"),
            ("node.rootful_runtime_accepted", "execution_node"),
            ("agent_definition.created", "agent_definition"),
            ("workflow_definition.created", "workflow_definition"),
            ("run.submitted", "workflow_run"),
            ("install.config_changed", "installation"),
            ("something.else", "unknown"),
        ] {
            assert_eq!(target_type(action), ty, "{action}");
        }
    }

    #[test]
    fn the_labels_that_are_not_permissions_are_the_five_of_the_contract() {
        for p in Permission::ALL {
            let expected = matches!(
                p,
                Permission::Public
                    | Permission::Authenticated
                    | Permission::NodeOwner
                    | Permission::MetricsBearer
                    | Permission::NodeEnrollPersonal
            );
            assert_eq!(is_unguarded_label(*p), expected, "{p:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_label_that_is_not_a_permission_is_refused_with_500() {
        let state = state().await;
        for p in [
            Permission::Public,
            Permission::Authenticated,
            Permission::MetricsBearer,
        ] {
            let err = check(&state, &caller(true), p, Target::Installation, None)
                .await
                .expect_err("refused");
            assert_eq!(err.status.as_u16(), 500, "{p:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn installation_permission_allows_an_admin_and_denies_others_with_403() {
        let state = state().await;
        let ok = check(
            &state,
            &caller(true),
            Permission::UserManage,
            Target::Installation,
            Some("user.created"),
        )
        .await
        .expect("allowed");
        assert!(ok.is_none());
        // Deny without an audit action: 403, no database write.
        let err = check(
            &state,
            &caller(false),
            Permission::AuditRead,
            Target::Installation,
            None,
        )
        .await
        .expect_err("denied");
        let res = err.into_response();
        assert_eq!(res.status().as_u16(), 403);
        assert_eq!(error_code(res).await, "auth.forbidden");
    }

    /// The `denied` record is appended in its own transaction; when the append fails the answer is
    /// 500, not 403 (2.11, 3B-05). The base database has no `audit_record` table, so the append fails.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_denied_append_answers_500() {
        let state = state().await;
        let err = check(
            &state,
            &caller(false),
            Permission::UserManage,
            Target::Installation,
            Some("user.created"),
        )
        .await
        .expect_err("not allowed");
        assert_eq!(err.status.as_u16(), 500);
        assert_eq!(err.code, "internal.error");
    }

    fn secs(base: Instant, n: u64) -> Instant {
        base + Duration::from_secs(n)
    }

    #[test]
    fn write_actions_are_sorted_unique_and_have_a_target_type() {
        let mut sorted = WRITE_ACTIONS;
        sorted.sort_unstable();
        assert_eq!(sorted, WRITE_ACTIONS);
        assert!(WRITE_ACTIONS.windows(2).all(|w| w[0] != w[1]));
        assert!(WRITE_ACTIONS.iter().all(|a| target_type(a) != "unknown"));
    }

    #[test]
    fn the_window_audits_the_first_403_and_not_a_repeat_inside_it() {
        let w = DenyWindow::default();
        let (u, t0) = (Uuid::from_u128(1), Instant::now());
        assert!(w.reserve(u, "project.created", t0));
        assert!(!w.reserve(u, "project.created", secs(t0, 1)));
        // The window is fixed: hits inside it do not extend it.
        assert!(!w.reserve(u, "project.created", secs(t0, 59)));
        assert!(w.reserve(u, "project.created", secs(t0, 60)));
        assert!(!w.reserve(u, "project.created", secs(t0, 61)));
    }

    #[test]
    fn another_action_or_another_actor_is_audited_in_the_same_window() {
        let w = DenyWindow::default();
        let (u, t0) = (Uuid::from_u128(1), Instant::now());
        assert!(w.reserve(u, "project.created", t0));
        assert!(w.reserve(u, "workspace.created", secs(t0, 1)));
        assert!(w.reserve(Uuid::from_u128(2), "project.created", secs(t0, 1)));
        assert!(!w.reserve(u, "workspace.created", secs(t0, 2)));
    }

    #[test]
    fn a_released_slot_audits_the_next_attempt() {
        let w = DenyWindow::default();
        let (u, t0) = (Uuid::from_u128(1), Instant::now());
        assert!(w.reserve(u, "user.created", t0));
        w.release(u, "user.created", t0);
        assert_eq!(w.len(), 0);
        assert!(w.reserve(u, "user.created", secs(t0, 1)));
        // A late release of an older reservation does not take a newer slot away.
        w.release(u, "user.created", t0);
        assert!(!w.reserve(u, "user.created", secs(t0, 2)));
    }

    #[test]
    fn concurrent_reservations_of_one_key_at_one_instant_give_exactly_one_slot() {
        const THREADS: usize = 32;
        let w = DenyWindow::default();
        let (u, t0) = (Uuid::from_u128(1), Instant::now());
        let barrier = std::sync::Barrier::new(THREADS);
        let wins = std::thread::scope(|s| {
            let handles: Vec<_> = (0..THREADS)
                .map(|_| {
                    s.spawn(|| {
                        barrier.wait();
                        w.reserve(u, "user.created", t0)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .filter(|won| *won)
                .count()
        });
        assert_eq!(wins, 1);
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn dropping_an_armed_reservation_releases_the_slot() {
        let w = DenyWindow::default();
        let (u, t0) = (Uuid::from_u128(1), Instant::now());
        assert!(w.reserve(u, "user.created", t0));
        let slot = Reservation {
            window: &w,
            user_id: u,
            action: "user.created",
            at: t0,
            armed: true,
        };
        assert_eq!(w.len(), 1);
        drop(slot);
        assert_eq!(w.len(), 0);
        assert!(w.reserve(u, "user.created", secs(t0, 1)));
    }

    #[test]
    fn dropping_a_disarmed_reservation_keeps_the_slot() {
        let w = DenyWindow::default();
        let (u, t0) = (Uuid::from_u128(1), Instant::now());
        assert!(w.reserve(u, "user.created", t0));
        drop(Reservation {
            window: &w,
            user_id: u,
            action: "user.created",
            at: t0,
            armed: false,
        });
        assert_eq!(w.len(), 1);
        assert!(!w.reserve(u, "user.created", secs(t0, 1)));
    }

    #[test]
    fn the_map_stays_bounded_under_many_actors() {
        let w = DenyWindow::with_cap(50);
        let t0 = Instant::now();
        // Many actors in one window: the cap holds, the oldest are evicted.
        for i in 0..1_000u128 {
            assert!(w.reserve(Uuid::from_u128(i), "user.created", t0));
            assert!(w.len() <= 50);
        }
        assert_eq!(w.len(), 50);
        // The newest are kept (still inside the window), the oldest were evicted.
        assert!(!w.reserve(Uuid::from_u128(999), "user.created", secs(t0, 1)));
        assert!(w.reserve(Uuid::from_u128(0), "user.created", secs(t0, 1)));
        // Expired windows are purged on the next reservation, not only at the cap.
        assert!(w.reserve(Uuid::from_u128(5_000), "user.created", secs(t0, 120)));
        assert_eq!(w.len(), 1);
    }

    /// With the real wiring: a failed append releases the slot, so the next attempt is not hidden
    /// (the base database has no `audit_record`, every append fails) and nothing is counted.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_append_releases_the_slot_and_counts_no_403() {
        let state = state().await;
        let c = caller(false);
        let t0 = Instant::now();
        for _ in 0..2 {
            let err = append_denied_at(&state, &c, None, "user.created", None, t0)
                .await
                .expect_err("the append fails");
            assert_eq!(err.status.as_u16(), 500);
        }
        assert_eq!(state.denied_window.len(), 0);
        assert!(
            state
                .metrics
                .render()
                .contains("wb_authz_denied_total{action=\"user.created\"} 0\n")
        );
    }

    /// Inside a window the guard still answers 403, appends nothing (so no database error) and
    /// counts the 403.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_repeat_inside_the_window_answers_without_an_append_and_counts() {
        let state = state().await;
        let c = caller(false);
        // Another request took the slot (its append is not ours to run here).
        assert!(
            state
                .denied_window
                .reserve(c.user_id, "user.created", Instant::now())
        );
        for _ in 0..3 {
            let err = check(
                &state,
                &c,
                Permission::UserManage,
                Target::Installation,
                Some("user.created"),
            )
            .await
            .expect_err("denied");
            assert_eq!(err.status.as_u16(), 403);
        }
        assert!(
            state
                .metrics
                .render()
                .contains("wb_authz_denied_total{action=\"user.created\"} 3\n")
        );
    }

    /// A store error while loading the scope is a 500, never an allow.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_store_error_while_loading_the_scope_answers_500() {
        let state = state().await;
        let err = check(
            &state,
            &caller(true),
            Permission::ScopeRead,
            Target::Scope(wb_store::projects::ScopeRef::Project(Uuid::nil())),
            None,
        )
        .await
        .expect_err("store error");
        assert_eq!(err.status.as_u16(), 500);
    }
}
