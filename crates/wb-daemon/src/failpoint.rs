//! Test-only switches (docs/specs/WB-008-tasks.md 2.2). This file is the only one that reads a
//! `WB_TEST_*` variable or `WB_FAILPOINTS`, and only with the feature `failpoints`: without it the
//! functions are constants and the names are not in the binary.

use std::ffi::OsString;
use std::time::Duration;

#[cfg(all(feature = "failpoints", not(debug_assertions)))]
compile_error!("the failpoints feature is for debug and test builds only");

pub type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;

/// The version that `run` reports.
pub fn daemon_version(env: Env) -> String {
    #[cfg(feature = "failpoints")]
    if let Some(version) = env("WB_TEST_DAEMON_VERSION").and_then(|v| v.into_string().ok()) {
        return version;
    }
    let _ = env;
    env!("CARGO_PKG_VERSION").to_owned()
}

/// `daemon.renew_discard` in `WB_FAILPOINTS`: every renewed certificate is dropped before anything
/// is written, and this line is printed.
pub fn renew_discard(env: Env) -> Option<&'static str> {
    #[cfg(feature = "failpoints")]
    if env("WB_FAILPOINTS")
        .and_then(|v| v.into_string().ok())
        .is_some_and(|v| v.split(',').any(|name| name == "daemon.renew_discard"))
    {
        return Some("the new certificate was discarded (failpoint)");
    }
    let _ = env;
    None
}

/// Interval and timeout of the HTTP/2 keepalive (ADR-0002).
pub fn keepalive(env: Env) -> (Duration, Duration) {
    #[cfg(feature = "failpoints")]
    if let Some(ms) = env("WB_TEST_KEEPALIVE_MS")
        .and_then(|v| v.to_str()?.parse().ok())
        .filter(|ms| *ms > 0)
    {
        return (Duration::from_millis(ms), Duration::from_millis(ms));
    }
    let _ = env;
    (Duration::from_secs(60), Duration::from_secs(20))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(name: &str) -> Option<OsString> {
        Some(OsString::from(if name.ends_with("MS") {
            "250"
        } else {
            "0.0.9"
        }))
    }

    #[test]
    #[cfg(not(feature = "failpoints"))]
    fn a_default_build_ignores_the_environment() {
        assert_eq!(daemon_version(&set), env!("CARGO_PKG_VERSION"));
        assert_eq!(keepalive(&set).0, Duration::from_secs(60));
        let names = |_: &str| Some(OsString::from("daemon.renew_discard"));
        assert_eq!(renew_discard(&names), None);
    }

    #[test]
    #[cfg(feature = "failpoints")]
    fn a_failpoints_build_takes_the_two_variables() {
        assert_eq!(daemon_version(&set), "0.0.9");
        let quarter = Duration::from_millis(250);
        assert_eq!(keepalive(&set), (quarter, quarter));
        assert_eq!(keepalive(&|_| None).0, Duration::from_secs(60));
        let list = |names: &'static str| move |_: &str| Some(OsString::from(names));
        assert!(renew_discard(&list("x,daemon.renew_discard")).is_some());
        assert_eq!(renew_discard(&list("daemon.renew_discard2")), None);
        assert_eq!(renew_discard(&|_| None), None);
    }

    #[test]
    fn no_other_file_names_a_test_variable() {
        let names = [concat!("WB_", "TEST_"), concat!("WB_", "FAILPOINTS")];
        for (file, source) in [
            ("main.rs", include_str!("main.rs")),
            ("enroll.rs", include_str!("enroll.rs")),
            ("identity.rs", include_str!("identity.rs")),
            ("renew.rs", include_str!("renew.rs")),
            ("session.rs", include_str!("session.rs")),
            ("state.rs", include_str!("state.rs")),
        ] {
            for name in names {
                assert!(!source.contains(name), "{file}: {name}");
            }
        }
    }
}
