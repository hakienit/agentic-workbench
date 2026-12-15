//! Prometheus text metrics, hand-written (docs/specs/WB-003-tasks.md 2.16, section 9 item 7).
//!
//! Two counter families at M1: `wb_http_requests_total{route,method,status}` and
//! `wb_auth_logins_total{outcome}`.

#![cfg_attr(
    not(test),
    expect(dead_code, reason = "used by B-08 (serve) and B-09 (login handler)")
)]

use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicU64, Ordering};

/// Login outcomes (docs/specs/WB-003-tasks.md 2.11), in the order of the `Metrics::logins` slots.
const LOGIN_OUTCOMES: [&str; 5] = [
    "ok",
    "bad_password",
    "unknown_email",
    "disabled",
    "throttled",
];

/// The methods that get their own label value; every other one is `OTHER`, so a client cannot grow
/// the label set.
const KNOWN_METHODS: [&str; 7] = ["GET", "HEAD", "POST", "PUT", "DELETE", "PATCH", "OPTIONS"];

#[derive(Default)]
pub struct Metrics {
    http: Mutex<BTreeMap<(String, &'static str, u16), u64>>,
    logins: [AtomicU64; 5],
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

    const HTTP_HEAD: &str = "\
# HELP wb_http_requests_total HTTP requests by route template, method and status.
# TYPE wb_http_requests_total counter
";

    #[test]
    fn a_fresh_registry_lists_the_families_and_all_five_login_outcomes_at_zero() {
        assert_eq!(
            Metrics::new().render(),
            format!("{HTTP_HEAD}{EMPTY_LOGINS}")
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
        assert_eq!(m.render(), expected);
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
            "{HTTP_HEAD}wb_http_requests_total{{route=\"a\\\\b\\\"c\\nd\",method=\"GET\",status=\"200\"}} 1\n{}",
            EMPTY_LOGINS
        );
        assert_eq!(m.render(), expected);
        assert_eq!(escape("plain/{id}"), "plain/{id}");
    }

    #[test]
    fn an_unknown_login_outcome_is_ignored() {
        let m = Metrics::new();
        m.login("made_up");
        assert_eq!(m.render(), format!("{HTTP_HEAD}{EMPTY_LOGINS}"));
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
                    }
                });
            }
        });
        let text = m.render();
        assert!(text.contains("status=\"200\"} 2000\n"), "{text}");
        assert!(text.contains("outcome=\"ok\"} 2000\n"), "{text}");
    }
}
