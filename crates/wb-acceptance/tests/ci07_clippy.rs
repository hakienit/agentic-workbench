//! CI-07: no clock and no randomness in the `wb-workflow` crate (WB-003 Q-05; criterion 3C-03;
//! docs/p0/05 sections 9 and 13, T-17).
//!
//! The rule is a clippy `disallowed-methods` list in `crates/wb-workflow/clippy.toml` (clippy applies
//! it to the whole crate), and a `disallowed-types` list. Two kinds of proof:
//!
//! - `check_config` (pure, over the text of the file; `#` comment lines never count): the
//!   `disallowed-methods` list holds the six paths of B-14 (more entries are fine) (`REQUIRED_STD`, `REQUIRED_EXTERNAL`)
//!   and may hold more; the two `std` paths have no `allow-invalid` (an `std` path always resolves, so
//!   the flag would hide a typo); every `rand::*` and `uuid::*` entry has `allow-invalid = true` (the
//!   crate has no `rand` or `uuid` dependency, so clippy would warn about an entry it cannot resolve,
//!   and `-D warnings` would fail the crate; docs/specs/WB-003-tasks.md section 9 item 13).
//! - A scratch crate under `target/ci07/` (its own workspace, no dependency, so no registry fetch)
//!   with a copy of that file and a `lib.rs` that calls a clock or a randomness source: `cargo clippy
//!   --offline -- -D warnings` must fail and name `src/lib.rs`, the line of the call and the path.
//!   Controls prove the failure comes from the config: the same crate without the call passes, and
//!   with the call but without the config it passes. The scratch run has the colour, the encoded
//!   rustflags, the compiler wrapper and the build target of the caller removed from its environment,
//!   so the text and the result are the same under every runner.
//!
//! A missing `clippy.toml` fails the tests; it never skips them.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The two `std` paths of B-14: no `allow-invalid`.
const REQUIRED_STD: [&str; 2] = ["std::time::SystemTime::now", "std::time::Instant::now"];
/// The four paths of B-14 in crates that `wb-workflow` does not depend on: `allow-invalid = true`.
const REQUIRED_EXTERNAL: [&str; 4] = [
    "rand::random",
    "rand::rng",
    "uuid::Uuid::new_v4",
    "uuid::Uuid::now_v7",
];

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

/// One `{ path = "..", .. }` entry of a list.
#[derive(Debug)]
struct Entry {
    /// The key of the list: `disallowed-methods`, `disallowed-types`, ..
    list: String,
    /// The line of the `path` key.
    line: usize,
    path: String,
    allow_invalid: bool,
}

/// `text` without its `#` comments (outside a string), newlines kept.
fn without_comments(text: &str) -> String {
    text.lines()
        .map(|l| {
            let mut in_str = false;
            let end = l
                .char_indices()
                .find(|(_, c)| {
                    if *c == '"' {
                        in_str = !in_str;
                    }
                    *c == '#' && !in_str
                })
                .map_or(l.len(), |(i, _)| i);
            &l[..end]
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The entries of every list of the file, by the braces: an entry may sit on several lines.
fn entries(text: &str) -> Vec<Entry> {
    let clean = without_comments(text);
    let (mut out, mut list) = (Vec::new(), String::new());
    let (mut depth, mut start, mut line_of_start) = (0, 0, 1);
    for (i, ch) in clean.char_indices() {
        match ch {
            '{' => {
                if depth == 0 {
                    start = i;
                    line_of_start = clean[..i].matches('\n').count() + 1;
                }
                depth += 1;
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    let body = &clean[start..=i];
                    let squeezed = body.replace([' ', '\n', '\t'], "");
                    let Some(at) = squeezed.find("path=\"") else {
                        continue;
                    };
                    let path: String = squeezed[at + 6..]
                        .chars()
                        .take_while(|c| *c != '"')
                        .collect();
                    let key_at = body.find("path").unwrap_or(0);
                    out.push(Entry {
                        list: list.clone(),
                        line: line_of_start + body[..key_at].matches('\n').count(),
                        path,
                        allow_invalid: squeezed.contains("allow-invalid=true"),
                    });
                }
            }
            _ => {}
        }
        // The key of a list: the last `name = [` before the entries.
        if ch == '[' && depth == 0 {
            let head = clean[..i].trim_end();
            if let Some(head) = head.strip_suffix('=') {
                list = head
                    .trim()
                    .rsplit(['\n', ' '])
                    .next()
                    .unwrap_or("")
                    .to_string();
            }
        }
    }
    out
}

/// Violations as `clippy.toml:<line>: rule`. Empty = pass.
fn check_config(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let entries = entries(text);
    if !without_comments(text)
        .lines()
        .any(|l| l.trim_start().starts_with("disallowed-methods"))
    {
        out.push("clippy.toml:1: no `disallowed-methods` list".to_string());
    }
    for path in REQUIRED_STD.iter().chain(&REQUIRED_EXTERNAL) {
        let found = entries
            .iter()
            .find(|e| e.list == "disallowed-methods" && e.path == *path);
        match found {
            None => out.push(format!("clippy.toml:1: `{path}` is not disallowed")),
            Some(e) if REQUIRED_STD.contains(path) && e.allow_invalid => out.push(format!(
                "clippy.toml:{}: `{path}` has `allow-invalid = true`: an std path always resolves, the flag would hide a typo",
                e.line
            )),
            Some(_) => {}
        }
    }
    for e in &entries {
        let crate_not_in_tree = e.path.starts_with("rand::") || e.path.starts_with("uuid::");
        if crate_not_in_tree && !e.allow_invalid {
            out.push(format!(
                "clippy.toml:{}: a rand or uuid entry needs `allow-invalid = true` (the crate does not depend on it)",
                e.line
            ));
        }
    }
    out
}

/// Does clippy's output name a disallowed `what` (a method or a type path) at `src/lib.rs:<line>`?
/// Any diagnostic at that line counts: a line may hold a method and a type diagnostic. `Err` says
/// what is missing.
fn names_call(stderr: &str, line: usize, what: &str) -> Result<(), String> {
    let lines: Vec<&str> = stderr.lines().collect();
    let at = format!("--> src/lib.rs:{line}:");
    let hits: Vec<usize> = (0..lines.len())
        .filter(|&i| lines[i].contains(&at))
        .collect();
    if hits.is_empty() {
        return Err(format!("no `{at}` in clippy's output"));
    }
    // The message is on the lines before the location, in the same diagnostic.
    let named = hits.iter().any(|&i| {
        let head = lines[i.saturating_sub(3)..i].join("\n");
        head.contains("disallowed") && head.contains(what)
    });
    if named {
        Ok(())
    } else {
        Err(format!(
            "`{at}` is not a `disallowed ... {what}` diagnostic"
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
            .env("CARGO_TERM_COLOR", "never")
            .env_remove("CLIPPY_CONF_DIR")
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("RUSTC_WRAPPER")
            .env_remove("RUSTC_WORKSPACE_WRAPPER")
            .env_remove("CARGO_BUILD_TARGET")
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
fn ci07_t3c03_the_repository_config_holds_the_six_paths_of_b14() {
    // Extra entries (types, `time::`, `thread::sleep`, ..) are accepted; the six are required.
    let es = entries(&read_config());
    for path in REQUIRED_STD.iter().chain(&REQUIRED_EXTERNAL) {
        let e = es
            .iter()
            .find(|e| e.list == "disallowed-methods" && e.path == *path)
            .unwrap_or_else(|| panic!("`{path}` is not in the `disallowed-methods` list: {es:?}"));
        assert_eq!(
            e.allow_invalid,
            REQUIRED_EXTERNAL.contains(path),
            "{path}: `allow-invalid = true` only for the crates `wb-workflow` does not use"
        );
    }
}

#[test]
fn ci07_t3c03_a_config_without_the_calls_is_named() {
    let good = read_config();
    for path in REQUIRED_STD.iter().chain(&REQUIRED_EXTERNAL) {
        // Drop each required entry in turn: rename its path, so the entry stays well formed.
        let quoted = format!("\"{path}\"");
        let cut = good.replace(&quoted, &format!("\"{path}_other\""));
        assert_ne!(cut, good, "{path} is not in the config");
        let v = check_config(&cut);
        assert!(
            v.iter()
                .any(|m| m.contains(&format!("`{path}` is not disallowed"))),
            "{path}: {v:?}"
        );
        // A `#` comment line inside the list that holds the entry is no entry.
        let commented = cut.replacen(
            "disallowed-methods = [",
            &format!("disallowed-methods = [\n    # {{ path = {quoted}, reason = \"x\" }},"),
            1,
        );
        assert_ne!(
            commented, cut,
            "no `disallowed-methods = [` line in the config"
        );
        assert!(
            check_config(&commented)
                .iter()
                .any(|m| m.contains(&format!("`{path}` is not disallowed"))),
            "{path}: a comment line counted as the entry"
        );
        // The entry in a list that is not `disallowed-methods` is no entry either.
        let moved = format!("disallowed-types = [{{ path = {quoted}, reason = \"x\" }}]\n{cut}");
        assert!(
            check_config(&moved)
                .iter()
                .any(|m| m.contains(&format!("`{path}` is not disallowed"))),
            "{path}: an entry of another list counted"
        );
    }
    assert!(
        check_config("")
            .iter()
            .any(|m| m.contains("no `disallowed-methods`"))
    );
    assert!(
        check_config("# disallowed-methods = []\n")
            .iter()
            .any(|m| m.contains("no `disallowed-methods`")),
        "a comment line counted as the list"
    );
}

#[test]
fn ci07_t3c03_allow_invalid_is_for_the_external_paths_only() {
    let good = read_config();
    // A `rand::` or `uuid::` entry without `allow-invalid` fails `-D warnings` in a crate without them.
    let strict = good.replace(", allow-invalid = true", "");
    assert_ne!(strict, good, "the config has no `allow-invalid = true`");
    let v = check_config(&strict);
    let flagged: Vec<&String> = v.iter().filter(|m| m.contains("allow-invalid")).collect();
    assert!(flagged.len() >= REQUIRED_EXTERNAL.len(), "{v:?}");
    for m in flagged {
        let line: usize = m
            .strip_prefix("clippy.toml:")
            .and_then(|r| r.split(':').next())
            .and_then(|n| n.parse().ok())
            .expect("a line number");
        assert!(
            strict
                .lines()
                .nth(line - 1)
                .is_some_and(|l| l.contains("rand::") || l.contains("uuid::")),
            "{m}: line {line} holds no rand or uuid path"
        );
    }
    // An `std` path with `allow-invalid` would hide a typo.
    for path in REQUIRED_STD {
        let marked = good.replace(
            &format!("\"{path}\""),
            &format!("\"{path}\", allow-invalid = true"),
        );
        assert_ne!(marked, good);
        let v = check_config(&marked);
        assert!(
            v.iter()
                .any(|m| m.contains(path) && m.contains("has `allow-invalid = true`")),
            "{path}: {v:?}"
        );
    }
    // The entries are read across lines, with the key after the reason.
    let spread = "disallowed-methods = [\n    {\n        reason = \"x\",\n        path = \"rand::random\",\n    },\n]\n";
    let es = entries(spread);
    assert_eq!(es.len(), 1, "{es:?}");
    assert_eq!((es[0].line, es[0].allow_invalid), (4, false));
    assert!(
        check_config(spread)
            .iter()
            .any(|m| m.starts_with("clippy.toml:4:"))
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

/// The scratch crate with the repository config and `lib` must fail `clippy -D warnings`, naming
/// `what` (a word of the path as `clippy.toml` spells it) at `src/lib.rs:<line>`. Clippy echoes the
/// spelling of the config entry, so a test names the type or the method, not the whole path.
fn assert_refused(name: &str, lib: &str, line: usize, what: &str) {
    let scratch = Scratch::new(name, lib, Some(&read_config()));
    let (ok, stderr) = scratch.clippy();
    assert!(
        !ok,
        "clippy -D warnings passed this call, so the config does not refuse it (B-14 must add an entry):\n{lib}\nclippy said:\n{stderr}"
    );
    if let Err(why) = names_call(&stderr, line, what) {
        panic!("{why}; clippy said:\n{stderr}");
    }
}

#[test]
fn ci07_t3c03_unix_epoch_through_system_time_is_refused() {
    // The type `SystemTime` is on the disallowed-types list.
    assert_refused(
        "epoch_type",
        "pub fn age() -> std::time::Duration {\n    std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap()\n}\n",
        2,
        "std::time::SystemTime",
    );
}

#[test]
fn ci07_t3c03_the_free_unix_epoch_constant_is_refused() {
    // `std::time::UNIX_EPOCH` is a constant: no type appears in the source, so only a
    // `disallowed-methods` entry for `elapsed` (or `duration_since`) can refuse it.
    assert_refused(
        "epoch_const",
        "pub fn age() -> std::time::Duration {\n    std::time::UNIX_EPOCH.elapsed().unwrap()\n}\n",
        2,
        "std::time",
    );
}

#[test]
fn ci07_t3c03_hash_map_new_is_refused() {
    // `HashMap::new()` seeds `RandomState` from the operating system: not replayable (docs/p0/05).
    assert_refused(
        "hash_map",
        "pub fn n() -> usize {\n    let m: std::collections::HashMap<u8, u8> = std::collections::HashMap::new();\n    m.len()\n}\n",
        2,
        "HashMap",
    );
}

#[test]
fn ci07_t3c03_hash_set_new_is_refused() {
    assert_refused(
        "hash_set",
        "pub fn n() -> usize {\n    let m: std::collections::HashSet<u8> = std::collections::HashSet::new();\n    m.len()\n}\n",
        2,
        "HashSet",
    );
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
