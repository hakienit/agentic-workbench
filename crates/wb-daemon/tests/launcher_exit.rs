//! Every failure of the launcher mode ends with 71 (docs/specs/WB-010-tasks-c.md section 1.2), also
//! one of the descriptor guard before it. Only macOS can make the guard fail from outside; the code
//! of a panic is tested in `main.rs`.
#![cfg(target_os = "macos")]

use std::process::Command;

/// A sandbox that hides the list of descriptors, which the guard reads.
const HIDDEN: &str = r#"(version 1)(allow default)(deny file-read* (literal "/dev/fd"))"#;

#[test]
fn a_guard_that_fails_ends_the_launcher_with_71_and_every_other_command_with_1() {
    for (mode, code, line) in [
        // The line of a failed step of the launcher (section 1.2).
        ("sandbox-launcher", 71, "sandbox: descriptors errno "),
        ("--version", 1, "inherited descriptors"),
    ] {
        let out = Command::new("/usr/bin/sandbox-exec")
            .args(["-p", HIDDEN, env!("CARGO_BIN_EXE_wb-daemon"), mode])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(code), "{mode}: {said}");
        assert!(said.contains(line), "{mode}: {said}");
    }
}
