//! CI-07: no clock and no randomness in the `wb-workflow` crate (WB-003 Q-05; criterion 3C-03;
//! docs/p0/05 sections 9 and 13, T-17).
//!
//! The rule is a clippy `disallowed-methods` list in `crates/wb-workflow/clippy.toml` (clippy applies
//! it to the whole crate). Two kinds of proof:
//!
//! - `check_config` (pure, over the text of the file): the list names `SystemTime::now` and
//!   `rand::random`, the two calls of 3C-03, and every `rand::*` and `uuid::*` entry has
//!   `allow-invalid = true` (the crate has no `rand` or `uuid` dependency, so clippy would warn about
//!   an entry it cannot resolve, and `-D warnings` would fail the crate; docs/specs/WB-003-tasks.md
//!   section 9 item 13).
//! - A scratch crate under `target/ci07/` (its own workspace, no dependency, so no registry fetch)
//!   with a copy of that file and a `lib.rs` that calls `SystemTime::now()`: `cargo clippy --offline
//!   -- -D warnings` must fail and name `src/lib.rs` and the line of the call. Two controls prove the
//!   failure comes from the config: the same crate without the call passes, and with the call but
//!   without the config it passes.
//!
//! A missing `clippy.toml` fails the tests; it never skips them.

use std::path::{Path, PathBuf};
use std::process::Command;

const REQUIRED: [&str; 2] = ["std::time::SystemTime::now", "rand::random"];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config_path() -> PathBuf {
    root().join("crates/wb-workflow/clippy.toml")
}

fn read_config() -> String {
    std::fs::read_to_string(config_path()).unwrap_or_else(|e| {
        panic!(
            "crates/wb-workflow/clippy.toml cannot be read ({e}): B-14 must add it (3C-03, CI-07)"
        )
    })
}

/// Violations as `clippy.toml:<line>: rule`. Empty = pass.
fn check_config(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    if !text
        .lines()
        .any(|l| l.trim_start().starts_with("disallowed-methods"))
    {
        out.push("clippy.toml:1: no `disallowed-methods` list".to_string());
    }
    for path in REQUIRED {
        if !text.lines().any(|l| l.contains(&format!("\"{path}\""))) {
            out.push(format!("clippy.toml:1: `{path}` is not disallowed"));
        }
    }
    for (i, line) in text.lines().enumerate() {
        let entry = line.contains("path =") && !line.trim_start().starts_with('#');
        let crate_not_in_tree = ["\"rand::", "\"uuid::"].iter().any(|p| line.contains(p));
        if entry && crate_not_in_tree && !line.contains("allow-invalid = true") {
            out.push(format!(
                "clippy.toml:{}: a rand or uuid entry needs `allow-invalid = true` (the crate does not depend on it)",
                i + 1
            ));
        }
    }
    out
}

/// Does clippy's output name a disallowed method at `src/lib.rs:<line>`? `Err` says what is missing.
fn names_call(stderr: &str, line: usize, method: &str) -> Result<(), String> {
    let lines: Vec<&str> = stderr.lines().collect();
    let at = format!("--> src/lib.rs:{line}:");
    let Some(i) = lines.iter().position(|l| l.contains(&at)) else {
        return Err(format!("no `{at}` in clippy's output"));
    };
    // The message is on the lines before the location, in the same diagnostic.
    let head = lines[i.saturating_sub(3)..i].join("\n");
    if head.contains("disallowed method") && head.contains(method) {
        Ok(())
    } else {
        Err(format!(
            "`{at}` is not a `disallowed method {method}` diagnostic"
        ))
    }
}

// ---- scratch crate --------------------------------------------------------------------------

struct Scratch(PathBuf);

impl Scratch {
    /// A crate with the given `lib.rs`, and the config when `config` is `Some`.
    fn new(name: &str, lib: &str, config: Option<&str>) -> Scratch {
        let dir = root().join("target/ci07").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).expect("scratch dir");
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"ci07-scratch\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[workspace]\n",
        )
        .unwrap();
        std::fs::write(dir.join("src/lib.rs"), lib).unwrap();
        if let Some(text) = config {
            std::fs::write(dir.join("clippy.toml"), text).unwrap();
        }
        Scratch(dir)
    }

    /// `cargo clippy --offline -- -D warnings`: (success, stderr).
    fn clippy(&self) -> (bool, String) {
        let out = Command::new(env!("CARGO"))
            .args(["clippy", "--offline", "--", "-D", "warnings"])
            .current_dir(&self.0)
            .env("CARGO_TARGET_DIR", self.0.join("target"))
            .env_remove("CLIPPY_CONF_DIR")
            .env_remove("RUSTFLAGS")
            .output()
            .expect("spawn cargo clippy");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

const CLOCK_LIB: &str =
    "pub fn now() -> std::time::SystemTime {\n    std::time::SystemTime::now()\n}\n";
const CLEAN_LIB: &str = "pub fn one() -> u32 {\n    1\n}\n";

// ---- 3C-03 ----------------------------------------------------------------------------------

#[test]
fn ci07_t3c03_the_repository_config_lists_the_clock_and_randomness_calls() {
    let text = read_config();
    let v = check_config(&text);
    assert!(v.is_empty(), "CI-07 config violations:\n{}", v.join("\n"));
}

#[test]
fn ci07_t3c03_a_config_without_the_calls_is_named() {
    let good = read_config();
    // Drop each required entry in turn.
    for path in REQUIRED {
        let cut: String = good
            .lines()
            .filter(|l| !l.contains(&format!("\"{path}\"")))
            .collect::<Vec<_>>()
            .join("\n");
        let v = check_config(&cut);
        assert!(
            v.iter()
                .any(|m| m.contains(&format!("`{path}` is not disallowed"))),
            "{path}: {v:?}"
        );
    }
    assert!(
        check_config("")
            .iter()
            .any(|m| m.contains("no `disallowed-methods`"))
    );
    // A `rand::` entry without `allow-invalid` fails `-D warnings` in a crate without `rand`.
    let strict = good.replace(", allow-invalid = true", "");
    let v = check_config(&strict);
    assert!(v.iter().any(|m| m.contains("allow-invalid")), "{v:?}");
    let line: usize = v[0]
        .strip_prefix("clippy.toml:")
        .and_then(|r| r.split(':').next())
        .and_then(|n| n.parse().ok())
        .expect("a line number");
    assert!(
        strict
            .lines()
            .nth(line - 1)
            .is_some_and(|l| l.contains("rand::") || l.contains("uuid::"))
    );
}

#[test]
fn ci07_t3c03_clippy_output_check_names_line_and_method() {
    let real = "error: use of a disallowed method `std::time::SystemTime::now`\n \
                --> src/lib.rs:2:5\n  |\n2 |     std::time::SystemTime::now()\n";
    assert_eq!(names_call(real, 2, "std::time::SystemTime::now"), Ok(()));
    assert!(
        names_call(real, 3, "std::time::SystemTime::now").is_err(),
        "wrong line"
    );
    assert!(names_call(real, 2, "rand::random").is_err(), "wrong method");
    assert!(
        names_call(
            "error: unused variable\n --> src/lib.rs:2:5\n",
            2,
            "SystemTime::now"
        )
        .is_err()
    );
    assert!(names_call("", 2, "x").is_err());
}

#[test]
fn ci07_t3c03_systemtime_now_in_a_crate_with_the_config_fails_clippy_on_that_line() {
    let scratch = Scratch::new("with_call", CLOCK_LIB, Some(&read_config()));
    let (ok, stderr) = scratch.clippy();
    assert!(
        !ok,
        "clippy -D warnings passed a SystemTime::now() call:\n{stderr}"
    );
    if let Err(why) = names_call(&stderr, 2, "std::time::SystemTime::now") {
        panic!("{why}; clippy said:\n{stderr}");
    }
}

#[test]
fn ci07_t3c03_instant_now_is_refused_too() {
    let lib = "pub fn t() -> std::time::Instant {\n    std::time::Instant::now()\n}\n";
    let scratch = Scratch::new("instant", lib, Some(&read_config()));
    let (ok, stderr) = scratch.clippy();
    assert!(
        !ok,
        "clippy -D warnings passed an Instant::now() call:\n{stderr}"
    );
    if let Err(why) = names_call(&stderr, 2, "std::time::Instant::now") {
        panic!("{why}; clippy said:\n{stderr}");
    }
}

#[test]
fn ci07_t3c03_control_the_same_crate_without_the_call_passes() {
    let scratch = Scratch::new("clean", CLEAN_LIB, Some(&read_config()));
    let (ok, stderr) = scratch.clippy();
    assert!(
        ok,
        "the repository config alone must not fail a clean crate (an unresolved `rand` entry?):\n{stderr}"
    );
}

#[test]
fn ci07_t3c03_control_the_call_without_the_config_passes() {
    let scratch = Scratch::new("no_config", CLOCK_LIB, None);
    let (ok, stderr) = scratch.clippy();
    assert!(
        ok,
        "without the config the call is legal, so the failure above is the config's:\n{stderr}"
    );
}
