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

mod sandbox_guard;

/// Refuses on anything but a hosted runner or a Linux machine with the option set, before anything is made.
fn guard() {
    let user = Command::new("id").arg("-un").output().expect("id");
    let uid = Command::new("id").arg("-u").output().expect("id");
    let uid_str = String::from_utf8_lossy(&uid.stdout)
        .trim()
        .parse::<u32>()
        .unwrap_or(0);
    let system = Command::new("uname").arg("-s").output().expect("uname");
    let system_str = String::from_utf8_lossy(&system.stdout).trim().to_string();

    let allowed = sandbox_guard::guard_allows(
        |name| std::env::var(name).ok(),
        String::from_utf8_lossy(&user.stdout).trim(),
        &system_str,
        uid_str,
    );
    assert!(
        allowed,
        "refused: this test runs only on a hosted runner or a Linux machine with WB_SANDBOX_CHECK_MACHINE=this-machine-may-be-changed"
    );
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
