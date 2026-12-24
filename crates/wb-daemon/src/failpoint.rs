//! Test-only switches (docs/specs/WB-008-tasks.md 2.2). This file is the only one that reads a
//! `WB_TEST_*` variable or `WB_FAILPOINTS`, and only with the feature `failpoints`: without it the
//! functions are constants and the names are not in the binary.

use std::ffi::OsString;
use std::time::Duration;

use uuid::Uuid;
use wb_proto::pb;

use crate::spool;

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

/// `WB_TEST_SPOOL_CAP_BYTES` replaces the cap of the spool.
pub fn spool_cap(env: Env) -> u64 {
    #[cfg(feature = "failpoints")]
    if let Some(bytes) = env("WB_TEST_SPOOL_CAP_BYTES").and_then(|v| v.to_str()?.parse().ok()) {
        return bytes;
    }
    let _ = env;
    spool::CAP
}

/// `WB_TEST_EMIT_EVENTS=<n>[:<payload bytes>]`: `n` invented `EXECUTION_FAILED` events of this
/// node, for the own stream, and the line to print once they are in the spool. The server files
/// them as not dispatched.
pub fn test_events(env: Env, node_id: Uuid) -> Option<(Vec<pb::PlatformEvent>, String)> {
    #[cfg(feature = "failpoints")]
    if let Some(value) = env("WB_TEST_EMIT_EVENTS").and_then(|v| v.into_string().ok()) {
        let (count, bytes) = value.split_once(':').unwrap_or((&value, "16"));
        let (count, bytes) = (count.parse::<usize>().ok()?, bytes.parse().ok()?);
        let events = (0..count).map(|_| invented(node_id, bytes)).collect();
        return Some((events, format!("{count} test events are in the spool")));
    }
    let _ = (env, node_id);
    None
}

#[cfg(feature = "failpoints")]
fn invented(node_id: Uuid, bytes: usize) -> pb::PlatformEvent {
    let id = || Some(Uuid::now_v7().to_string());
    let run = id();
    let error = pb::ErrorInfo {
        code: "worker.orphaned".to_owned(),
        message: "x".repeat(bytes),
    };
    let mut event = pb::PlatformEvent {
        event_id: Uuid::now_v7().to_string(),
        event_type: pb::EventType::ExecutionFailed.into(),
        schema_version: 1,
        organization_id: Uuid::now_v7().to_string(),
        workspace_id: id(),
        project_id: id(),
        // The correlation id of an event of a run is the run.
        correlation_id: run.clone().unwrap_or_default(),
        workflow_run_id: run,
        task_id: id(),
        execution_id: id(),
        node_id: Some(node_id.to_string()),
        fence: Some(1),
        source: Some(pb::EventSource {
            r#type: "daemon".to_owned(),
            id: node_id.to_string(),
        }),
        payload: Some(pb::platform_event::Payload::ExecutionFailed(
            pb::ExecutionFailedPayload {
                error: Some(error),
                ..Default::default()
            },
        )),
        ..Default::default()
    };
    let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
    event.occurred_at.get_or_insert_default().seconds = now.as_secs().cast_signed();
    event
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
        let all = |_: &str| Some(OsString::from("3:10"));
        assert_eq!(spool_cap(&all), spool::CAP);
        assert!(test_events(&all, Uuid::nil()).is_none());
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
        let text = |value: &'static str| move |_: &str| Some(OsString::from(value));
        assert_eq!(spool_cap(&text("7")), 7);
        assert_eq!(spool_cap(&|_| None), spool::CAP);
        let count = |value| test_events(&text(value), Uuid::nil()).map(|e| e.0.len());
        assert_eq!(
            (count("3"), count("2:5"), count("x"), count("1:x")),
            (Some(3), Some(2), None, None)
        );
        assert!(test_events(&|_| None, Uuid::nil()).is_none());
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
            ("spool.rs", include_str!("spool.rs")),
            ("state.rs", include_str!("state.rs")),
        ] {
            for name in names {
                assert!(!source.contains(name), "{file}: {name}");
            }
        }
    }
}
