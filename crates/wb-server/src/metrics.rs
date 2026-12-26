//! Prometheus text metrics, hand-written (docs/specs/WB-003-tasks.md 2.16, section 9 item 7).
//!
//! Three counter families at M1: `wb_http_requests_total{route,method,status}`,
//! `wb_auth_logins_total{outcome}` and `wb_authz_denied_total{action}` (D-2). M2 adds the node
//! channel: two counters and the gauges `wb_grpc_streams_active` and `wb_nodes{status}`.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicU64, Ordering};

use wb_domain::entity::NodeStatus;

/// Login outcomes (docs/specs/WB-003-tasks.md 2.11), in the order of the `Metrics::logins` slots.
const LOGIN_OUTCOMES: [&str; 5] = [
    "ok",
    "bad_password",
    "unknown_email",
    "disabled",
    "throttled",
];

/// The attempted actions of the write routes (the table of 2.11): the only values `deny_action`
/// takes, and the label set of `wb_authz_denied_total`. A handler that passes another action is a
/// programming error: its 403 is still recorded, but no series counts it.
pub(crate) const WRITE_ACTIONS: [&str; 16] = [
    "agent_definition.created",
    "membership.removed",
    "membership.set",
    "node.activated",
    "node.disabled",
    "node.enabled",
    "node.rootful_runtime_accepted",
    "node.token_created",
    "organization.created",
    "project.created",
    "run.submitted",
    "user.created",
    "user.disabled",
    "user.password_reset",
    "workflow_definition.created",
    "workspace.created",
];

/// The label values of `wb_nodes`, all four always present.
const NODE_STATUSES: [NodeStatus; 4] = [
    NodeStatus::Disabled,
    NodeStatus::Online,
    NodeStatus::Pending,
    NodeStatus::Unreachable,
];

/// The methods that get their own label value; every other one is `OTHER`, so a client cannot grow
/// the label set.
const KNOWN_METHODS: [&str; 7] = ["GET", "HEAD", "POST", "PUT", "DELETE", "PATCH", "OPTIONS"];

#[derive(Default)]
pub struct Metrics {
    http: Mutex<BTreeMap<(String, &'static str, u16), u64>>,
    logins: [AtomicU64; 5],
    /// In the order of `WRITE_ACTIONS`.
    authz_denied: [AtomicU64; WRITE_ACTIONS.len()],
    node_enroll_throttled: AtomicU64,
    node_connections_refused: AtomicU64,
    streams_active: AtomicU64,
    /// In the order of `NODE_STATUSES`.
    nodes: [AtomicU64; 4],
}

impl Metrics {
    pub fn new() -> Metrics {
        Metrics::default()
    }

    /// `route` is a registered template or `<unmatched>` (the caller bounds it; never the raw path).
    pub fn http_request(&self, route: &str, method: &str, status: u16) {
        let method = KNOWN_METHODS
            .iter()
            .find(|m| **m == method)
            .copied()
            .unwrap_or("OTHER");
        let mut map = self.http.lock().unwrap_or_else(PoisonError::into_inner);
        *map.entry((route.to_owned(), method, status)).or_insert(0) += 1;
    }

    /// An outcome outside `LOGIN_OUTCOMES` is ignored: the label set stays fixed.
    pub fn login(&self, outcome: &'static str) {
        if let Some(i) = LOGIN_OUTCOMES.iter().position(|o| *o == outcome) {
            self.logins[i].fetch_add(1, Ordering::Relaxed);
        }
    }

    /// A 403 on a write route (audited or not). An action outside `WRITE_ACTIONS` is ignored: the
    /// label set stays fixed.
    pub fn authz_denied(&self, action: &str) {
        if let Some(i) = WRITE_ACTIONS.iter().position(|a| *a == action) {
            self.authz_denied[i].fetch_add(1, Ordering::Relaxed);
        }
    }

    /// An `Enroll` call refused by the per-address limit.
    pub fn node_enroll_throttled(&self) {
        self.node_enroll_throttled.fetch_add(1, Ordering::Relaxed);
    }

    /// A connection closed at accept because the node listener is at its cap.
    pub fn node_connection_refused(&self) {
        self.node_connections_refused
            .fetch_add(1, Ordering::Relaxed);
    }

    /// A node session after its `Welcome`; `stream_closed` takes it back.
    pub fn stream_opened(&self) {
        self.streams_active.fetch_add(1, Ordering::Relaxed);
    }

    pub fn stream_closed(&self) {
        self.streams_active.fetch_sub(1, Ordering::Relaxed);
    }

    /// The nodes by status, as the last sweep saw them; a status without a row is 0.
    pub fn set_nodes(&self, counts: &[(NodeStatus, i64)]) {
        for (status, slot) in NODE_STATUSES.iter().zip(&self.nodes) {
            let n = counts.iter().find(|(s, _)| s == status).map_or(0, |c| c.1);
            slot.store(n.unsigned_abs(), Ordering::Relaxed);
        }
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str(
            "# HELP wb_http_requests_total HTTP requests by route template, method and status.\n",
        );
        out.push_str("# TYPE wb_http_requests_total counter\n");
        {
            let map = self.http.lock().unwrap_or_else(PoisonError::into_inner);
            for ((route, method, status), n) in map.iter() {
                let _ = writeln!(
                    out,
                    "wb_http_requests_total{{route=\"{}\",method=\"{method}\",status=\"{status}\"}} {n}",
                    escape(route)
                );
            }
        }
        out.push_str("# HELP wb_auth_logins_total Login attempts by outcome.\n");
        out.push_str("# TYPE wb_auth_logins_total counter\n");
        let mut sorted: Vec<(&str, u64)> = LOGIN_OUTCOMES
            .iter()
            .zip(&self.logins)
            .map(|(o, n)| (*o, n.load(Ordering::Relaxed)))
            .collect();
        sorted.sort_unstable_by_key(|(o, _)| *o);
        for (outcome, n) in sorted {
            let _ = writeln!(out, "wb_auth_logins_total{{outcome=\"{outcome}\"}} {n}");
        }
        out.push_str(
            "# HELP wb_authz_denied_total Refused (403) write requests by attempted action.\n",
        );
        out.push_str("# TYPE wb_authz_denied_total counter\n");
        // `WRITE_ACTIONS` is sorted, so the series are too.
        for (action, n) in WRITE_ACTIONS.iter().zip(&self.authz_denied) {
            let n = n.load(Ordering::Relaxed);
            let _ = writeln!(out, "wb_authz_denied_total{{action=\"{action}\"}} {n}");
        }
        for (name, help, n) in [
            (
                "wb_node_enroll_throttled_total",
                "Enroll calls refused by the per-address limit.",
                &self.node_enroll_throttled,
            ),
            (
                "wb_node_connections_refused_total",
                "Node listener connections closed at accept because of the cap.",
                &self.node_connections_refused,
            ),
        ] {
            let n = n.load(Ordering::Relaxed);
            let _ = writeln!(
                out,
                "# HELP {name} {help}\n# TYPE {name} counter\n{name} {n}"
            );
        }
        out.push_str("# HELP wb_grpc_streams_active Open node sessions.\n");
        out.push_str("# TYPE wb_grpc_streams_active gauge\n");
        let streams = self.streams_active.load(Ordering::Relaxed);
        let _ = writeln!(out, "wb_grpc_streams_active {streams}");
        out.push_str("# HELP wb_nodes Execution nodes by status.\n# TYPE wb_nodes gauge\n");
        for (status, n) in NODE_STATUSES.iter().zip(&self.nodes) {
            let n = n.load(Ordering::Relaxed);
            let _ = writeln!(out, "wb_nodes{{status=\"{}\"}} {n}", status.as_str());
        }
        out
    }
}

/// Label value escaping of the text format: `\`, `"` and newline.
fn escape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY_LOGINS: &str = "\
# HELP wb_auth_logins_total Login attempts by outcome.
# TYPE wb_auth_logins_total counter
wb_auth_logins_total{outcome=\"bad_password\"} 0
wb_auth_logins_total{outcome=\"disabled\"} 0
wb_auth_logins_total{outcome=\"ok\"} 0
wb_auth_logins_total{outcome=\"throttled\"} 0
wb_auth_logins_total{outcome=\"unknown_email\"} 0
";

    const EMPTY_DENIED: &str = "\
# HELP wb_authz_denied_total Refused (403) write requests by attempted action.
# TYPE wb_authz_denied_total counter
wb_authz_denied_total{action=\"agent_definition.created\"} 0
wb_authz_denied_total{action=\"membership.removed\"} 0
wb_authz_denied_total{action=\"membership.set\"} 0
wb_authz_denied_total{action=\"node.activated\"} 0
wb_authz_denied_total{action=\"node.disabled\"} 0
wb_authz_denied_total{action=\"node.enabled\"} 0
wb_authz_denied_total{action=\"node.rootful_runtime_accepted\"} 0
wb_authz_denied_total{action=\"node.token_created\"} 0
wb_authz_denied_total{action=\"organization.created\"} 0
wb_authz_denied_total{action=\"project.created\"} 0
wb_authz_denied_total{action=\"run.submitted\"} 0
wb_authz_denied_total{action=\"user.created\"} 0
wb_authz_denied_total{action=\"user.disabled\"} 0
wb_authz_denied_total{action=\"user.password_reset\"} 0
wb_authz_denied_total{action=\"workflow_definition.created\"} 0
wb_authz_denied_total{action=\"workspace.created\"} 0
# HELP wb_node_enroll_throttled_total Enroll calls refused by the per-address limit.
# TYPE wb_node_enroll_throttled_total counter
wb_node_enroll_throttled_total 0
# HELP wb_node_connections_refused_total Node listener connections closed at accept because of the cap.
# TYPE wb_node_connections_refused_total counter
wb_node_connections_refused_total 0
# HELP wb_grpc_streams_active Open node sessions.
# TYPE wb_grpc_streams_active gauge
wb_grpc_streams_active 0
# HELP wb_nodes Execution nodes by status.
# TYPE wb_nodes gauge
wb_nodes{status=\"disabled\"} 0
wb_nodes{status=\"online\"} 0
wb_nodes{status=\"pending\"} 0
wb_nodes{status=\"unreachable\"} 0
";

    const HTTP_HEAD: &str = "\
# HELP wb_http_requests_total HTTP requests by route template, method and status.
# TYPE wb_http_requests_total counter
";

    #[test]
    fn a_fresh_registry_lists_the_families_and_all_five_login_outcomes_at_zero() {
        assert_eq!(
            Metrics::new().render(),
            format!("{HTTP_HEAD}{EMPTY_LOGINS}{EMPTY_DENIED}")
        );
    }

    #[test]
    fn render_is_byte_exact_for_a_fixed_set_of_counts() {
        let m = Metrics::new();
        for _ in 0..3 {
            m.http_request("/api/v1/projects/{projectId}", "GET", 200);
        }
        m.http_request("/api/v1/projects/{projectId}", "GET", 404);
        m.http_request("/api/v1/auth/login", "POST", 401);
        m.http_request("<unmatched>", "GET", 404);
        m.http_request("/api/v1/auth/login", "POST", 200);
        for o in [
            "ok",
            "ok",
            "bad_password",
            "throttled",
            "unknown_email",
            "disabled",
            "ok",
        ] {
            m.login(o);
        }
        let expected = "\
# HELP wb_http_requests_total HTTP requests by route template, method and status.
# TYPE wb_http_requests_total counter
wb_http_requests_total{route=\"/api/v1/auth/login\",method=\"POST\",status=\"200\"} 1
wb_http_requests_total{route=\"/api/v1/auth/login\",method=\"POST\",status=\"401\"} 1
wb_http_requests_total{route=\"/api/v1/projects/{projectId}\",method=\"GET\",status=\"200\"} 3
wb_http_requests_total{route=\"/api/v1/projects/{projectId}\",method=\"GET\",status=\"404\"} 1
wb_http_requests_total{route=\"<unmatched>\",method=\"GET\",status=\"404\"} 1
# HELP wb_auth_logins_total Login attempts by outcome.
# TYPE wb_auth_logins_total counter
wb_auth_logins_total{outcome=\"bad_password\"} 1
wb_auth_logins_total{outcome=\"disabled\"} 1
wb_auth_logins_total{outcome=\"ok\"} 3
wb_auth_logins_total{outcome=\"throttled\"} 1
wb_auth_logins_total{outcome=\"unknown_email\"} 1
";
        assert_eq!(m.render(), format!("{expected}{EMPTY_DENIED}"));
    }

    #[test]
    fn a_method_outside_the_known_set_is_counted_as_other() {
        let m = Metrics::new();
        for method in ["GET", "HEAD", "POST", "PUT", "DELETE", "PATCH", "OPTIONS"] {
            m.http_request("/r", method, 200);
        }
        for method in [
            "TRACE",
            "CONNECT",
            "PROPFIND",
            "get",
            "X-Random-1",
            "X-Random-2",
            "",
        ] {
            m.http_request("/r", method, 200);
        }
        let text = m.render();
        assert!(
            text.contains("route=\"/r\",method=\"OTHER\",status=\"200\"} 7\n"),
            "{text}"
        );
        let series = text
            .lines()
            .filter(|l| l.starts_with("wb_http_requests_total{"))
            .count();
        assert_eq!(series, 8, "seven known methods and one OTHER:\n{text}");
        assert!(!text.contains("PROPFIND") && !text.contains("X-Random"));
    }

    #[test]
    fn label_values_are_escaped() {
        let m = Metrics::new();
        m.http_request("a\\b\"c\nd", "GET", 200);
        let expected = format!(
            "{HTTP_HEAD}wb_http_requests_total{{route=\"a\\\\b\\\"c\\nd\",method=\"GET\",status=\"200\"}} 1\n{}{}",
            EMPTY_LOGINS, EMPTY_DENIED
        );
        assert_eq!(m.render(), expected);
        assert_eq!(escape("plain/{id}"), "plain/{id}");
    }

    #[test]
    fn an_unknown_login_outcome_is_ignored() {
        let m = Metrics::new();
        m.login("made_up");
        assert_eq!(
            m.render(),
            format!("{HTTP_HEAD}{EMPTY_LOGINS}{EMPTY_DENIED}")
        );
    }

    #[test]
    fn authz_denied_counts_per_action_and_ignores_an_unknown_one() {
        let m = Metrics::new();
        for a in [
            "project.created",
            "project.created",
            "membership.set",
            "made.up",
            "",
        ] {
            m.authz_denied(a);
        }
        let text = m.render();
        assert!(text.contains("wb_authz_denied_total{action=\"project.created\"} 2\n"));
        assert!(text.contains("wb_authz_denied_total{action=\"membership.set\"} 1\n"));
        assert!(text.contains("wb_authz_denied_total{action=\"user.created\"} 0\n"));
        // Every 403 of `setNodeRootfulRuntime` carries this name, whatever was asked (WB-012 3.4).
        m.authz_denied("node.rootful_runtime_accepted");
        assert!(
            m.render()
                .contains("wb_authz_denied_total{action=\"node.rootful_runtime_accepted\"} 1\n")
        );
        // The 403 of `createAgentDefinition` is counted under the action the guard receives.
        m.authz_denied("agent_definition.created");
        assert!(
            m.render()
                .contains("wb_authz_denied_total{action=\"agent_definition.created\"} 1\n")
        );
        let text = m.render();
        let series = text
            .lines()
            .filter(|l| l.starts_with("wb_authz_denied_total{"))
            .count();
        assert_eq!(series, 16, "the label set is fixed:\n{text}");
        assert!(!text.contains("made.up"));
    }

    #[test]
    fn counters_survive_concurrent_increments() {
        let m = Metrics::new();
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for _ in 0..250 {
                        m.http_request("/r", "GET", 200);
                        m.login("ok");
                        m.authz_denied("user.created");
                    }
                });
            }
        });
        let text = m.render();
        assert!(text.contains("status=\"200\"} 2000\n"), "{text}");
        assert!(text.contains("outcome=\"ok\"} 2000\n"), "{text}");
        assert!(text.contains("action=\"user.created\"} 2000\n"), "{text}");
    }

    #[test]
    fn the_node_gauges_follow_the_sessions_and_the_last_sweep() {
        let m = Metrics::new();
        m.stream_opened();
        m.stream_opened();
        m.stream_closed();
        m.set_nodes(&[(NodeStatus::Online, 3), (NodeStatus::Pending, 1)]);
        m.set_nodes(&[(NodeStatus::Unreachable, 2)]);
        let text = m.render();
        assert!(text.contains("\nwb_grpc_streams_active 1\n"), "{text}");
        assert!(
            text.contains(
                "wb_nodes{status=\"online\"} 0\nwb_nodes{status=\"pending\"} 0\nwb_nodes{status=\"unreachable\"} 2\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn the_node_counters_count() {
        let m = Metrics::new();
        m.node_enroll_throttled();
        m.node_connection_refused();
        m.node_connection_refused();
        let text = m.render();
        assert!(
            text.contains("\nwb_node_enroll_throttled_total 1\n"),
            "{text}"
        );
        assert!(
            text.contains("\nwb_node_connections_refused_total 2\n"),
            "{text}"
        );
    }
}
