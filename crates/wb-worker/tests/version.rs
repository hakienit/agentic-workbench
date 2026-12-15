//! 3C-08 (WB-003 Q-05): `wb-worker --version` prints `wb-worker <MAJOR.MINOR.PATCH>` and a newline to
//! stdout and exits 0. The version is the shared workspace version (`version.workspace = true`), so
//! the three binaries print the same one. The binary runs with an empty environment: no variable
//! (database URL, port) is needed.

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_wb-worker");
const NAME: &str = "wb-worker";

fn run(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .env_clear()
        .output()
        .unwrap_or_else(|e| panic!("cannot run {BIN}: {e}"))
}

/// `MAJOR.MINOR.PATCH`: three numbers, no leading text.
fn is_semver_triple(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

#[test]
fn t3c08_version_prints_name_and_workspace_version_and_exits_0() {
    let out = run(&["--version"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).expect("stdout is UTF-8");
    assert_eq!(stdout, format!("{NAME} {}\n", env!("CARGO_PKG_VERSION")));
    let printed = stdout.trim_end().rsplit(' ').next().unwrap();
    assert!(
        is_semver_triple(printed),
        "not MAJOR.MINOR.PATCH: {printed:?}"
    );
    assert!(
        out.stderr.is_empty(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn t3c08_the_version_is_the_workspace_version_not_a_copy() {
    let manifest = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))
        .expect("crate manifest");
    assert!(
        manifest
            .lines()
            .any(|l| l.trim() == "version.workspace = true"),
        "crates/{NAME}/Cargo.toml must take its version from the workspace, or the three binaries can differ"
    );
}

#[test]
fn t3c08_no_argument_or_an_unknown_one_prints_usage_and_exits_2() {
    for args in [&[][..], &["--nope"], &["--version", "extra"], &["version"]] {
        let out = run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}: usage goes to stderr");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.starts_with(&format!("usage: {NAME}")),
            "{args:?}: {stderr}"
        );
    }
}
