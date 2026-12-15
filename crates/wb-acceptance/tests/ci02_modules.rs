//! CI-02: module rules by source text (WB-003 Q-05; criterion 3C-01; docs/p0/02 section 4, AP-01).
//!
//! RULE TABLE. Source of truth: `docs/p0/02-component-module-boundary.md` section 4 and
//! `docs/specs/WB-003.md` 3C-01. An edit to the constants below needs architect review.
//!
//! - `axum` only under `crates/wb-server/src/api/`.
//! - `tonic` and `wb_proto` in `crates/wb-server/src/` only under `crates/wb-server/src/node_gateway/`
//!   (`wb-daemon` and `wb-proto` use them by design: the rule is about the server).
//! - `wb_store` in `crates/wb-workflow/src/` only under `src/native/` and `src/executions/`.
//! - A known `frameworkId` literal only under `crates/wb-worker/src/adapter/`, in a `tests/`
//!   directory, or after a `#[cfg(test)] mod` line (the test module at the end of a file).
//!
//! `check` is a pure function over (repo-relative path, text) pairs. The live test feeds it every
//! `.rs` file under `crates/`. The mutation tests feed it the live files with one change, in memory:
//! no scratch file is written under `crates/`. Comments never count; for the literal rule strings do.

mod ci_scan;

use ci_scan::{Tok, mask, paths, repo_root, rust_files, tokens};

/// Literals of `frameworkId` values that are known today (docs/p0/03 section 3: D-05 adds
/// `claude-code` and `codex`; `custom`, `native` and `acp` are ordinary words, not listed).
const KNOWN_FRAMEWORK_IDS: [&str; 2] = ["claude-code", "codex"];

const AXUM_ALLOWED: &str = "crates/wb-server/src/api/";
const GATEWAY_ALLOWED: &str = "crates/wb-server/src/node_gateway/";
const SERVER_SRC: &str = "crates/wb-server/src/";
const WORKFLOW_SRC: &str = "crates/wb-workflow/src/";
const WORKFLOW_STORE_ALLOWED: [&str; 2] = [
    "crates/wb-workflow/src/native/",
    "crates/wb-workflow/src/executions/",
];
const ADAPTER_ALLOWED: &str = "crates/wb-worker/src/adapter/";

fn is_src(path: &str) -> bool {
    path.starts_with("crates/") && path.contains("/src/") && !path.contains("/tests/")
}

/// The text of `masked` before the first `#[cfg(test)]` that opens a module (empty attribute lines
/// may sit between), so the literal rule skips the test module at the end of a file.
fn before_test_module(masked: &str) -> String {
    let lines: Vec<&str> = masked.lines().collect();
    for (i, l) in lines.iter().enumerate() {
        if l.trim() != "#[cfg(test)]" {
            continue;
        }
        let next = lines[i + 1..]
            .iter()
            .map(|l| l.trim())
            .find(|l| !l.is_empty() && !l.starts_with("#["));
        if next.is_some_and(|l| l.starts_with("mod ") || l.starts_with("pub mod ")) {
            return lines[..i].join("\n");
        }
    }
    masked.to_string()
}

/// Violations as `path:line: rule`. Empty = pass.
fn check(files: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    for (path, text) in files.iter().filter(|(p, _)| is_src(p)) {
        let toks: Vec<Tok> = tokens(&mask(text, false));
        for t in &toks {
            let rule = match t.text.as_str() {
                "axum" if !path.starts_with(AXUM_ALLOWED) => {
                    Some("`axum` outside crates/wb-server/src/api/")
                }
                "tonic" | "wb_proto"
                    if path.starts_with(SERVER_SRC) && !path.starts_with(GATEWAY_ALLOWED) =>
                {
                    Some("`tonic` or `wb_proto` in wb-server outside src/node_gateway/")
                }
                "wb_store"
                    if path.starts_with(WORKFLOW_SRC)
                        && !WORKFLOW_STORE_ALLOWED.iter().any(|a| path.starts_with(a)) =>
                {
                    Some("`wb_store` in wb-workflow outside src/native/ and src/executions/")
                }
                _ => None,
            };
            if let Some(rule) = rule {
                out.push(format!("{path}:{}: {rule}", t.line));
            }
        }
        if !path.starts_with(ADAPTER_ALLOWED) {
            let body = before_test_module(&mask(text, true));
            for (n, line) in body.lines().enumerate() {
                for id in KNOWN_FRAMEWORK_IDS {
                    if line.contains(&format!("\"{id}\"")) {
                        out.push(format!(
                            "{path}:{}: frameworkId literal \"{id}\" outside crates/wb-worker/src/adapter/ and test code",
                            n + 1
                        ));
                    }
                }
            }
        }
    }
    out
}

// ---- helpers --------------------------------------------------------------------------------

fn live() -> Vec<(String, String)> {
    rust_files(&repo_root())
}

/// A copy of `files` with `text` put before the first line of `path` (a new file when absent), so
/// the new text is outside any test module at the end of the file and its line `n` is line `n`.
fn with_text(files: &[(String, String)], path: &str, text: &str) -> Vec<(String, String)> {
    let mut out = files.to_vec();
    match out.iter_mut().find(|(p, _)| p == path) {
        Some((_, t)) => *t = format!("{text}\n{t}"),
        None => out.push((path.to_string(), text.to_string())),
    }
    out
}

/// Violations of the mutated tree that the live tree does not have.
fn added(files: &[(String, String)], mutated: &[(String, String)]) -> Vec<String> {
    let before = check(files);
    check(mutated)
        .into_iter()
        .filter(|v| !before.contains(v))
        .collect()
}

/// The one new violation of `mutated`, which must start with `path:line:` and hold `needle`.
fn assert_names(
    files: &[(String, String)],
    path: &str,
    text: &str,
    line_of_text: usize,
    needle: &str,
) {
    let mutated = with_text(files, path, text);
    let new = added(files, &mutated);
    let want = format!("{path}:{}:", line_of_text);
    assert!(
        new.len() == 1 && new[0].starts_with(&want) && new[0].contains(needle),
        "mutation of {path}: wanted one violation starting `{want}` with `{needle}`, got {new:?}"
    );
}

// ---- 3C-01 ----------------------------------------------------------------------------------

#[test]
fn ci02_t3c01_unmodified_tree_has_no_violation() {
    let files = live();
    assert!(
        files
            .iter()
            .any(|(p, _)| p == "crates/wb-server/src/api/mod.rs")
            && files
                .iter()
                .any(|(p, _)| p == "crates/wb-workflow/src/lib.rs"),
        "the scan did not read the server and workflow sources"
    );
    let v = check(&files);
    assert!(v.is_empty(), "CI-02 violations:\n{}", v.join("\n"));
}

#[test]
fn ci02_t3c01_axum_outside_api_is_named() {
    let files = live();
    for path in [
        "crates/wb-server/src/config.rs",
        "crates/wb-server/src/projects.rs",
        "crates/wb-server/src/main.rs",
        "crates/wb-store/src/db.rs",
        "crates/wb-workflow/src/lib.rs",
    ] {
        assert_names(&files, path, "use axum::Router;", 1, "`axum` outside");
    }
    // Under api/ it is legal, in any file.
    let ok = with_text(
        &files,
        "crates/wb-server/src/api/ops.rs",
        "use axum::Router;",
    );
    assert_eq!(added(&files, &ok), Vec::<String>::new());
    // A path use in code (not a `use` line) is found too.
    assert_names(
        &files,
        "crates/wb-server/src/policy.rs",
        "\nfn f() {\n    let _ = axum::http::StatusCode::OK;\n}",
        3,
        "`axum` outside",
    );
}

#[test]
fn ci02_t3c01_tonic_and_wb_proto_in_the_server_only_under_node_gateway() {
    let files = live();
    for text in [
        "use tonic::Status;",
        "use wb_proto::Foo;",
        "fn f(_: wb_proto::Foo) {}",
    ] {
        for path in [
            "crates/wb-server/src/api/router.rs",
            "crates/wb-server/src/projects.rs",
        ] {
            assert_names(&files, path, text, 1, "`tonic` or `wb_proto`");
        }
    }
    let ok = with_text(
        &files,
        "crates/wb-server/src/node_gateway/mod.rs",
        "use tonic::Status;\nuse wb_proto::Foo;",
    );
    assert_eq!(added(&files, &ok), Vec::<String>::new());
    // The daemon and the proto crate use both by design.
    let ok = with_text(&files, "crates/wb-daemon/src/main.rs", "use tonic::Status;");
    assert_eq!(added(&files, &ok), Vec::<String>::new());
}

#[test]
fn ci02_t3c01_wb_store_in_the_workflow_only_under_native_and_executions() {
    let files = live();
    for path in [
        "crates/wb-workflow/src/lib.rs",
        "crates/wb-workflow/src/orchestrator.rs",
        "crates/wb-workflow/src/other/mod.rs",
    ] {
        assert_names(
            &files,
            path,
            "use wb_store::Db;",
            1,
            "`wb_store` in wb-workflow",
        );
    }
    for path in [
        "crates/wb-workflow/src/native/mod.rs",
        "crates/wb-workflow/src/executions/state.rs",
    ] {
        let ok = with_text(&files, path, "use wb_store::Db;");
        assert_eq!(added(&files, &ok), Vec::<String>::new(), "{path}");
    }
    // The server may use the store.
    let ok = with_text(
        &files,
        "crates/wb-server/src/config.rs",
        "use wb_store::Db;",
    );
    assert_eq!(added(&files, &ok), Vec::<String>::new());
}

#[test]
fn ci02_t3c01_framework_id_literal_only_in_the_adapter_and_in_test_code() {
    let files = live();
    for (path, text) in [
        (
            "crates/wb-server/src/projects.rs",
            "const F: &str = \"claude-code\";",
        ),
        ("crates/wb-worker/src/main.rs", "const F: &str = \"codex\";"),
        (
            "crates/wb-workflow/src/lib.rs",
            "fn f(s: &str) -> bool { s == r#\"codex\"# }",
        ),
        (
            "crates/wb-domain/src/ids.rs",
            "const F: &str = \"claude-code\";",
        ),
    ] {
        let id = if text.contains("codex") {
            "codex"
        } else {
            "claude-code"
        };
        assert_names(&files, path, text, 1, &format!("\"{id}\""));
    }
    // Allowed: the adapter directory, a tests/ directory (not scanned), a test module at the end.
    for (path, text) in [
        (
            "crates/wb-worker/src/adapter/mod.rs",
            "const F: &str = \"claude-code\";",
        ),
        (
            "crates/wb-server/src/projects.rs",
            "#[cfg(test)]\nmod more_tests {\n    const F: &str = \"claude-code\";\n}",
        ),
        ("crates/wb-server/tests/x.rs", "const F: &str = \"codex\";"),
    ] {
        let ok = with_text(&files, path, text);
        assert_eq!(added(&files, &ok), Vec::<String>::new(), "{path}");
    }
    // A `#[cfg(test)]` on a single item is not a test module: the code after it still counts.
    assert_names(
        &files,
        "crates/wb-server/src/policy.rs",
        "#[cfg(test)]\nuse std::fmt::Debug;\nconst F: &str = \"codex\";",
        3,
        "\"codex\"",
    );
}

#[test]
fn ci02_comments_and_other_strings_never_count() {
    let files = live();
    let noise = "// use axum::Router; wb_store tonic \"claude-code\"\n\
                 /* use axum::Router; /* nested */ tonic::X \"codex\" */\n\
                 /// doc: wb_proto::Foo\n\
                 const A: &str = \"use axum::Router; wb_proto tonic wb_store\";\n\
                 const B: &str = r#\"axum \"quoted\" tonic\"#;\n\
                 const C: char = '\"';\n\
                 fn lifetimes<'a>(x: &'a str) -> &'a str { x }\n";
    for path in [
        "crates/wb-server/src/projects.rs",
        "crates/wb-workflow/src/lib.rs",
        "crates/wb-store/src/db.rs",
    ] {
        let ok = with_text(&files, path, noise);
        assert_eq!(added(&files, &ok), Vec::<String>::new(), "{path}");
    }
    // The lexer does not swallow code after a char literal with a quote or a lifetime.
    assert_names(
        &files,
        "crates/wb-store/src/db.rs",
        "const C: char = '\"';\nfn f<'a>(x: &'a str) { let _ = axum::X; }",
        2,
        "`axum` outside",
    );
}

#[test]
fn ci02_lexer_keeps_line_numbers() {
    let src = "a\n/* x\n y */\nb \"s\n t\" c\n// d\ne";
    for keep in [false, true] {
        let masked = mask(src, keep);
        assert_eq!(masked.lines().count(), src.lines().count());
        let toks = tokens(&masked);
        let line_of = |name: &str| toks.iter().find(|t| t.text == name).map(|t| t.line);
        assert_eq!(line_of("a"), Some(1));
        assert_eq!(line_of("b"), Some(4));
        assert_eq!(line_of("c"), Some(5));
        assert_eq!(line_of("e"), Some(7));
    }
    let toks = tokens(&mask("use a::b ::\n c;", false));
    assert_eq!(paths(&toks)[1].1, ["a", "b", "c"]);
}
