//! The probe of the `process` profile passes inside the real sandbox, with the installed daemon,
//! worker and AppArmor file (WB-010 tasks, part C, section 1.5). It runs only through
//! `scripts/sandbox-check.sh probe_passes` on a hosted runner.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::process::Command;

/// `wb-daemon` is a program without a library, so the test compiles the module of the daemon and
/// calls the `probe` that the daemon calls.
#[path = "../src/sandbox/mod.rs"]
#[allow(dead_code, unused_imports, reason = "the test calls `probe` alone")]
mod sandbox;

/// Refuses on anything but a hosted runner, before anything is made.
fn guard() {
    let user = Command::new("id").arg("-un").output().expect("id");
    let hosted = std::env::var("WB_SERVICE_TESTS").is_ok_and(|v| v == "1")
        && std::env::var("RUNNER_ENVIRONMENT").is_ok_and(|v| v == "github-hosted")
        && String::from_utf8_lossy(&user.stdout).trim() == "runner";
    assert!(hosted, "refused: this test runs only on a hosted runner");
}

#[test]
#[ignore = "[L]: needs the installed daemon, worker and AppArmor file; scripts/sandbox-check.sh"]
fn probe_passes() {
    guard();
    let daemon = PathBuf::from(std::env::var_os("WB_DAEMON_BIN").expect("WB_DAEMON_BIN"));
    let data = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("probe-{}", std::process::id()));

    let proven = sandbox::probe(&daemon, &data, None, sandbox::Faults::default())
        .unwrap_or_else(|refused| panic!("{}: {}", refused.reason, refused.item));

    assert!(proven.landlock_abi >= 3, "{proven:?}");
    let left = std::fs::read_dir(data.join("work")).expect("work").count();
    assert_eq!(left, 0, "the probe removes its workspace");
    std::fs::remove_dir_all(&data).expect("the data directory");
}
