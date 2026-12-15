//! CI-02: module rules by source text (WB-003 Q-05; criterion 3C-01; docs/p0/02 section 4, AP-01).
//!
//! RULE TABLE. Source of truth: `docs/p0/02-component-module-boundary.md` section 4 and
//! `docs/specs/WB-003.md` 3C-01. An edit to the constants below needs architect review.
//!
//! - `axum` only under `crates/wb-server/src/api/`.
//! - `tonic` and `wb_proto` in `crates/wb-server/` only under `crates/wb-server/src/node_gateway/`
//!   (`wb-daemon` and `wb-proto` use them by design: the rule is about the server).
//! - `wb_store` in `crates/wb-workflow/` only under `src/native/` and `src/executions/`.
//! - A known `frameworkId` literal only under `crates/wb-worker/src/adapter/`, in a
//!   `crates/<crate>/tests/` directory, or inside the braces of a `#[cfg(test)] mod name { .. }`.
//!   `#[cfg(test)] mod name;` has no body in the file: nothing after it is exempt.
//! - Forms that dodge a text scan are named wherever they appear: `extern crate` of `wb_store`,
//!   `axum`, `tonic` or `wb_proto`; a `#[path = ..]` attribute (also inside `cfg_attr`); an
//!   `include!` (the one exception is `include!(concat!(env!("OUT_DIR"), ..))` in
//!   `crates/wb-proto/src/lib.rs`, the prost output); `pub use axum as ..` and `pub use tonic as ..`
//!   (a re-export under a new name that other files can reach).
//!
//! Scope: every `.rs` file of a crate (`src/`, `build.rs`, `benches/`, `examples/`, ...) except the
//! files under `crates/<crate>/tests/`. The lexer reads a raw identifier `r#axum` as `axum`.
//!
//! `check` is a pure function over (repo-relative path, text) pairs. The live test feeds it every
//! `.rs` file under `crates/`. The mutation tests feed it the live files with one change, in memory:
//! no scratch file is written under `crates/`. Comments never count; for the literal rule strings do.

mod ci_scan;

use ci_scan::{Tok, mask, paths, repo_root, rust_files, tokens, with_text};

/// Literals of `frameworkId` values that are known today (docs/p0/03 section 3: D-05 adds
/// `claude-code`, `codex`, `langgraph`, `crewai` and `openai-agents`; `custom`, `native` and `acp`
/// are ordinary words, not listed).
const KNOWN_FRAMEWORK_IDS: [&str; 5] = [
    "claude-code",
    "codex",
    "langgraph",
    "crewai",
    "openai-agents",
];
/// Crates whose `extern crate` is named (it renames a crate the path rules look for).
const EXTERN_GUARDED: [&str; 4] = ["wb_store", "axum", "tonic", "wb_proto"];
/// Files where `include!(concat!(env!("OUT_DIR"), ..))` is legal: generated prost code.
const INCLUDE_ALLOWED: [&str; 1] = ["crates/wb-proto/src/lib.rs"];

const AXUM_ALLOWED: &str = "crates/wb-server/src/api/";
const GATEWAY_ALLOWED: &str = "crates/wb-server/src/node_gateway/";
const SERVER_CRATE: &str = "crates/wb-server/";
const WORKFLOW_CRATE: &str = "crates/wb-workflow/";
const WORKFLOW_STORE_ALLOWED: [&str; 2] = [
    "crates/wb-workflow/src/native/",
    "crates/wb-workflow/src/executions/",
];
const ADAPTER_ALLOWED: &str = "crates/wb-worker/src/adapter/";

/// A file of a crate that the rules read: `crates/<crate>/<anything>` but not under
/// `crates/<crate>/tests/` (the third segment). `src/tests/` is source.
fn in_scope(path: &str) -> bool {
    let segs: Vec<&str> = path.split('/').collect();
    segs.len() >= 3 && segs[0] == "crates" && segs[2] != "tests"
}

/// `masked` (strings kept) with the body of every `#[cfg(test)] mod name { .. }` blanked, from the
/// attribute to the closing brace. The braces are counted on the text without string and char
/// contents, so a `}` in a string does not end the module early. `mod name;` has no body: nothing
/// is blanked. Newlines stay, so line numbers are unchanged.
fn without_test_modules(src: &str) -> String {
    if !src.contains("#[cfg(test)]") {
        return mask(src, true);
    }
    let code: Vec<char> = mask(src, false).chars().collect();
    let mut kept: Vec<char> = mask(src, true).chars().collect();
    assert_eq!(code.len(), kept.len(), "the two masks must stay aligned");
    let starts: Vec<usize> = std::iter::once(0)
        .chain(
            code.iter()
                .enumerate()
                .filter(|(_, c)| **c == '\n')
                .map(|(i, _)| i + 1),
        )
        .collect();
    let line = |n: usize| -> String {
        let end = starts.get(n + 1).map_or(code.len(), |e| e - 1);
        code[starts[n]..end].iter().collect()
    };
    let mut n = 0;
    while n < starts.len() {
        if line(n).trim() != "#[cfg(test)]" {
            n += 1;
            continue;
        }
        // The item after the attribute (more attribute lines and empty lines may sit between).
        let item = (n + 1..starts.len()).find(|&k| {
            let t = line(k);
            let t = t.trim();
            !t.is_empty() && !t.starts_with("#[")
        });
        let Some(m) = item else { break };
        let head = line(m);
        let head = head.trim_start();
        if !(head.starts_with("mod ") || head.starts_with("pub mod ")) {
            n = m;
            continue;
        }
        // `{` before `;`: a module with a body. Otherwise a file module, nothing to blank.
        let from = starts[m];
        let Some(open) = (from..code.len()).find(|&k| code[k] == '{' || code[k] == ';') else {
            break;
        };
        if code[open] == ';' {
            n = m;
            continue;
        }
        let mut depth = 0;
        let mut close = code.len() - 1;
        for (k, ch) in code.iter().enumerate().skip(open) {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        close = k;
                        break;
                    }
                }
                _ => {}
            }
        }
        for ch in &mut kept[starts[n]..=close] {
            if *ch != '\n' {
                *ch = ' ';
            }
        }
        n = starts.partition_point(|s| *s <= close);
    }
    kept.into_iter().collect()
}

/// The index of the `]` that closes the `[` at `toks[open]`.
fn bracket_end(toks: &[Tok], open: usize) -> usize {
    let mut depth = 0;
    for (k, t) in toks.iter().enumerate().skip(open) {
        match t.text.as_str() {
            "[" => depth += 1,
            "]" => {
                depth -= 1;
                if depth == 0 {
                    return k;
                }
            }
            _ => {}
        }
    }
    toks.len() - 1
}

/// Violations as `path:line: rule`. Empty = pass.
fn check(files: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    for (path, text) in files.iter().filter(|(p, _)| in_scope(p)) {
        let toks: Vec<Tok> = tokens(&mask(text, false));
        let word = |k: usize| toks.get(k).map_or("", |t| t.text.as_str());
        // The lines where `include!(concat!(env!("OUT_DIR"` stands, on the text with strings kept.
        let kept: Vec<Tok> = tokens(&mask(text, true));
        let out_dir_lines: Vec<usize> = (0..kept.len())
            .filter(|&k| {
                [
                    "include", "!", "(", "concat", "!", "(", "env", "!", "(", "\"", "OUT_DIR",
                ]
                .iter()
                .enumerate()
                .all(|(j, w)| kept.get(k + j).is_some_and(|t| t.text == *w))
            })
            .map(|k| kept[k].line)
            .collect();
        for (k, t) in toks.iter().enumerate() {
            let rule = match t.text.as_str() {
                "axum" if !path.starts_with(AXUM_ALLOWED) => {
                    Some("`axum` outside crates/wb-server/src/api/")
                }
                "tonic" | "wb_proto"
                    if path.starts_with(SERVER_CRATE) && !path.starts_with(GATEWAY_ALLOWED) =>
                {
                    Some("`tonic` or `wb_proto` in wb-server outside src/node_gateway/")
                }
                "wb_store"
                    if path.starts_with(WORKFLOW_CRATE)
                        && !WORKFLOW_STORE_ALLOWED.iter().any(|a| path.starts_with(a)) =>
                {
                    Some("`wb_store` in wb-workflow outside src/native/ and src/executions/")
                }
                // Forms that dodge the rules above.
                "extern" if word(k + 1) == "crate" && EXTERN_GUARDED.contains(&word(k + 2)) => {
                    Some("`extern crate` of a guarded crate renames it past the path rules")
                }
                // `#[path = ..]` or `#[cfg_attr(.., path = ..)]`; `#[utoipa::path(..)]` is no hit.
                "#" if word(k + 1) == "[" => {
                    let end = bracket_end(&toks, k + 1);
                    let hit = match word(k + 2) {
                        "path" => word(k + 3) == "=",
                        "cfg_attr" => (k + 3..end).any(|j| word(j) == "path" && word(j + 1) == "="),
                        _ => false,
                    };
                    hit.then_some("`#[path]` attribute pulls a file into another module")
                }
                // The prost output is the one legal `include!`, and only with the literal `OUT_DIR`
                // (read on the text with the strings kept: `out_dir_lines`).
                "include"
                    if word(k + 1) == "!"
                        && !(INCLUDE_ALLOWED.contains(&path.as_str())
                            && out_dir_lines.contains(&t.line)) =>
                {
                    Some("`include!` pulls a file into another module")
                }
                // `pub use axum as web;`, `pub use axum::{self as web};`, `pub use {axum as web};`
                "use" if word(k.wrapping_sub(1)) == "pub" || word(k.wrapping_sub(1)) == ")" => {
                    let end = (k..toks.len())
                        .find(|&j| word(j) == ";")
                        .unwrap_or(toks.len());
                    let first = if word(k + 1) == "::" { k + 2 } else { k + 1 };
                    // `name as x`, or `name::{.., self as x}` with the `self` directly in that group.
                    let renames = |name: &str| {
                        let direct_self = || {
                            let mut depth = 0;
                            (first + 1..end).any(|j| {
                                match word(j) {
                                    "{" => depth += 1,
                                    "}" => depth -= 1,
                                    _ => {}
                                }
                                depth == 1 && word(j) == "self" && word(j + 1) == "as"
                            })
                        };
                        (k..end).any(|j| word(j) == name && word(j + 1) == "as")
                            || (word(first) == name
                                && word(first + 1) == "::"
                                && word(first + 2) == "{"
                                && direct_self())
                    };
                    (renames("axum") || renames("tonic"))
                        .then_some("re-export of `axum` or `tonic` under a new name")
                }
                _ => None,
            };
            if let Some(rule) = rule {
                out.push(format!("{path}:{}: {rule}", t.line));
            }
        }
        if !path.starts_with(ADAPTER_ALLOWED) {
            let body = without_test_modules(text);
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
    // Every known id is named, not only the first two.
    for id in ["langgraph", "crewai", "openai-agents"] {
        assert_names(
            &files,
            "crates/wb-server/src/projects.rs",
            &format!("const F: &str = \"{id}\";"),
            1,
            &format!("\"{id}\""),
        );
    }
    // The ordinary words are not ids.
    for word in ["custom", "native", "acp"] {
        let ok = with_text(
            &files,
            "crates/wb-server/src/projects.rs",
            &format!("const F: &str = \"{word}\";"),
        );
        assert_eq!(added(&files, &ok), Vec::<String>::new(), "{word}");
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

// ---- review round: lexer, bypass forms, scope ---------------------------------------------------

/// A new violation of the mutation that starts with `path:line:` and holds `needle` (other new
/// violations may exist: `extern crate axum` also holds the `axum` token).
fn assert_has(files: &[(String, String)], path: &str, text: &str, line: usize, needle: &str) {
    let new = added(files, &with_text(files, path, text));
    let want = format!("{path}:{line}:");
    assert!(
        new.iter()
            .any(|v| v.starts_with(&want) && v.contains(needle)),
        "mutation of {path} with `{text}`: wanted a violation starting `{want}` with `{needle}`, got {new:?}"
    );
}

#[test]
fn ci02_lexer_a_quote_char_literal_never_hides_the_code_after_it() {
    let files = live();
    // `'\''` closes at the third char after the backslash, not at the escaped quote: a lexer that
    // closes early reads `','` as a char and the next `"` as a string that eats the line below.
    for lit in ["'\\''", "'\\\\'", "'\\n'", "'\\u{1F600}'", "'\\x41'"] {
        let text = format!("const Q: [char; 2] = [{lit},'\"'];\nfn f() {{ let _ = axum::X; }}");
        assert_names(
            &files,
            "crates/wb-store/src/db.rs",
            &text,
            2,
            "`axum` outside",
        );
    }
    // Both masks agree.
    for keep in [false, true] {
        let m = mask("let q = ['\\'','\"']; axum", keep);
        assert!(m.ends_with("axum"), "keep={keep}: {m:?}");
    }
}

#[test]
fn ci02_lexer_a_raw_identifier_is_the_identifier() {
    let files = live();
    assert_names(
        &files,
        "crates/wb-store/src/db.rs",
        "use r#axum::Router;",
        1,
        "`axum` outside",
    );
    assert_names(
        &files,
        "crates/wb-server/src/projects.rs",
        "fn f() {\n    let _ = r#wb_proto::X;\n}",
        2,
        "`tonic` or `wb_proto`",
    );
    assert_names(
        &files,
        "crates/wb-workflow/src/lib.rs",
        "use r#wb_store::Db;",
        1,
        "`wb_store` in wb-workflow",
    );
    // Inside a path the raw form must not cut the path in two (CI-03 reads `a::r#b::c` as one).
    let toks = tokens(&mask("wb_store::r#auth::r#insert_user(x)", false));
    assert_eq!(paths(&toks)[0].1, ["wb_store", "auth", "insert_user"]);
    // A raw string is still a string.
    let ok = with_text(
        &files,
        "crates/wb-store/src/db.rs",
        "const A: &str = r#\"axum\"#;\nconst B: &str = r##\"r#axum\"##;",
    );
    assert_eq!(added(&files, &ok), Vec::<String>::new());
}

#[test]
fn ci02_extern_crate_of_a_guarded_crate_is_named_everywhere() {
    let files = live();
    for krate in ["wb_store", "axum", "tonic", "wb_proto"] {
        for path in [
            "crates/wb-server/src/api/router.rs",
            "crates/wb-server/src/node_gateway/mod.rs",
            "crates/wb-workflow/src/native/mod.rs",
            "crates/wb-daemon/src/main.rs",
        ] {
            assert_has(
                &files,
                path,
                &format!("extern crate {krate} as alias;"),
                1,
                "`extern crate",
            );
        }
    }
    // Another crate is no business of this rule.
    let ok = with_text(
        &files,
        "crates/wb-server/src/projects.rs",
        "extern crate alloc;\nextern crate std as stdx;",
    );
    assert_eq!(added(&files, &ok), Vec::<String>::new());
}

#[test]
fn ci02_path_attribute_and_include_macro_are_named_in_crate_sources() {
    let files = live();
    for path in [
        "crates/wb-server/src/projects.rs",
        "crates/wb-server/src/api/mod.rs",
        "crates/wb-workflow/src/lib.rs",
        "crates/wb-daemon/src/main.rs",
    ] {
        assert_has(
            &files,
            path,
            "#[path = \"../../wb-store/src/auth.rs\"]\nmod sneaky;",
            1,
            "`#[path]`",
        );
        assert_has(
            &files,
            path,
            "#[cfg_attr(unix, path = \"x.rs\")]\nmod sneaky;",
            1,
            "`#[path]`",
        );
        assert_has(
            &files,
            path,
            "include!(\"../other/mod.rs\");",
            1,
            "`include!`",
        );
    }
    // `include_str!` and `include_bytes!` bring no code. A `path` that is no attribute is fine.
    let ok = with_text(
        &files,
        "crates/wb-server/src/projects.rs",
        "const A: &str = include_str!(\"x.sql\");\nconst B: &[u8] = include_bytes!(\"x.bin\");\nfn f(path: &str) -> bool { path == \"x\" }",
    );
    assert_eq!(added(&files, &ok), Vec::<String>::new());
    // The one real use: generated code in `OUT_DIR` (crates/wb-proto/src/lib.rs, prost output).
    let ok = with_text(
        &files,
        "crates/wb-proto/src/lib.rs",
        "pub mod v1 {\n    include!(concat!(env!(\"OUT_DIR\"), \"/x.rs\"));\n}",
    );
    assert_eq!(added(&files, &ok), Vec::<String>::new());
    // ... but not anywhere else, and not another argument in that file.
    assert_has(
        &files,
        "crates/wb-daemon/src/main.rs",
        "include!(concat!(env!(\"OUT_DIR\"), \"/x.rs\"));",
        1,
        "`include!`",
    );
    assert_has(
        &files,
        "crates/wb-proto/src/lib.rs",
        "include!(\"../../wb-server/src/x.rs\");",
        1,
        "`include!`",
    );
    // In the allowed file, only the `OUT_DIR` literal is allowed: another environment variable
    // (a path in the source tree) is named, and so is `OUT_DIR` in a string next to another include.
    assert_has(
        &files,
        "crates/wb-proto/src/lib.rs",
        "include!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../wb-server/src/x.rs\"));",
        1,
        "`include!`",
    );
    assert_has(
        &files,
        "crates/wb-proto/src/lib.rs",
        "include!(concat!(env!(\"HOME\"), \"/x.rs\")); // env!(\"OUT_DIR\")",
        1,
        "`include!`",
    );
}

#[test]
fn ci02_re_export_of_axum_or_tonic_under_an_alias_is_named() {
    let files = live();
    for (path, text) in [
        ("crates/wb-server/src/api/mod.rs", "pub use axum as web;"),
        (
            "crates/wb-server/src/api/mod.rs",
            "pub(crate) use ::axum as web;",
        ),
        (
            "crates/wb-server/src/node_gateway/mod.rs",
            "pub use tonic as rpc;",
        ),
        (
            "crates/wb-server/src/api/mod.rs",
            "pub use axum::{self as web};",
        ),
        (
            "crates/wb-server/src/api/mod.rs",
            "pub use {axum as web, tower::Layer};",
        ),
        (
            "crates/wb-server/src/node_gateway/mod.rs",
            "pub use tonic::{self as rpc, Status};",
        ),
        (
            "crates/wb-server/src/api/mod.rs",
            "pub use ::axum::{Router, self as web};",
        ),
    ] {
        assert_has(&files, path, text, 1, "re-export");
    }
    // Inside the module, a private alias or a plain `use` is the module's own business.
    for (path, text) in [
        ("crates/wb-server/src/api/mod.rs", "use axum as web;"),
        (
            "crates/wb-server/src/api/mod.rs",
            "pub use axum::{Router as R, routing};\npub use axum::extract::{self as ex};",
        ),
        (
            "crates/wb-server/src/node_gateway/mod.rs",
            "use tonic::Status;",
        ),
    ] {
        let ok = with_text(&files, path, text);
        assert_eq!(added(&files, &ok), Vec::<String>::new(), "{path}");
    }
}

#[test]
fn ci02_scope_is_the_whole_crate_but_its_tests_directory() {
    let files = live();
    // `src/tests/` is source: a path with a `tests` segment deeper than the crate level is scanned.
    assert_names(
        &files,
        "crates/wb-server/src/tests/helpers.rs",
        "use axum::Router;",
        1,
        "`axum` outside",
    );
    assert_names(
        &files,
        "crates/wb-server/src/api/tests/x.rs",
        "const F: &str = \"codex\";",
        1,
        "\"codex\"",
    );
    // build.rs, benches/ and examples/ are scanned.
    for path in [
        "crates/wb-server/build.rs",
        "crates/wb-server/benches/b.rs",
        "crates/wb-server/examples/e.rs",
    ] {
        assert_names(&files, path, "use axum::Router;", 1, "`axum` outside");
    }
    assert_names(
        &files,
        "crates/wb-workflow/benches/b.rs",
        "use wb_store::Db;",
        1,
        "`wb_store` in wb-workflow",
    );
    assert_names(
        &files,
        "crates/wb-server/examples/e.rs",
        "use wb_proto::Foo;",
        1,
        "`tonic` or `wb_proto`",
    );
    // Only `crates/<crate>/tests/` is exempt.
    for path in [
        "crates/wb-server/tests/x.rs",
        "crates/wb-workflow/tests/deep/x.rs",
        "crates/wb-acceptance/tests/y.rs",
    ] {
        let ok = with_text(
            &files,
            path,
            "use axum::Router;\nuse wb_store::Db;\nconst F: &str = \"codex\";",
        );
        assert_eq!(added(&files, &ok), Vec::<String>::new(), "{path}");
    }
}

#[test]
fn ci02_cfg_test_exempts_only_the_braces_of_that_module() {
    let files = live();
    let path = "crates/wb-server/src/policy.rs";
    // Code after a closed test module counts again; so does a string with a brace in the module.
    assert_names(
        &files,
        path,
        "#[cfg(test)]\nmod t {\n    const A: &str = \"}\";\n    fn x() {}\n}\nconst F: &str = \"codex\";",
        6,
        "\"codex\"",
    );
    assert_names(
        &files,
        path,
        "#[cfg(test)]\npub mod t {\n    mod inner { const A: char = '}'; }\n}\nconst F: &str = \"codex\";",
        5,
        "\"codex\"",
    );
    // `mod t;` (a file) has no body in this file: nothing after it is exempt.
    assert_names(
        &files,
        path,
        "#[cfg(test)]\nmod t;\nconst F: &str = \"claude-code\";",
        3,
        "\"claude-code\"",
    );
    assert_names(
        &files,
        path,
        "#[cfg(test)]\n#[allow(dead_code)]\nmod t;\nconst F: &str = \"claude-code\";",
        4,
        "\"claude-code\"",
    );
    // Inside the body, with nested braces and a brace in a string: legal.
    let ok = with_text(
        &files,
        path,
        "#[cfg(test)]\nmod t {\n    fn f() { if true { let _ = \"{\"; } }\n    const F: &str = \"codex\";\n    const G: &str = \"claude-code\";\n}",
    );
    assert_eq!(added(&files, &ok), Vec::<String>::new());
    // A module whose attribute is not `#[cfg(test)]` is no test module.
    assert_names(
        &files,
        path,
        "#[cfg(feature = \"x\")]\nmod t {\n    const F: &str = \"codex\";\n}",
        3,
        "\"codex\"",
    );
}

#[test]
fn ci02_walk_skips_only_the_cargo_output_directory_of_a_crate() {
    let root = repo_root().join("target/ci02/walk");
    let _ = std::fs::remove_dir_all(&root);
    for f in [
        "crates/x/src/target/a.rs",
        "crates/x/src/lib.rs",
        "crates/x/build.rs",
        "crates/x/benches/b.rs",
        "crates/x/examples/e.rs",
        "crates/x/target/skipped.rs",
        "crates/x/target/debug/skipped_too.rs",
    ] {
        let p = root.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "// x\n").unwrap();
    }
    let seen: Vec<String> = rust_files(&root).into_iter().map(|(p, _)| p).collect();
    for want in [
        "crates/x/src/target/a.rs",
        "crates/x/src/lib.rs",
        "crates/x/build.rs",
        "crates/x/benches/b.rs",
        "crates/x/examples/e.rs",
    ] {
        assert!(
            seen.iter().any(|p| p == want),
            "{want} not scanned: {seen:?}"
        );
    }
    assert!(
        !seen.iter().any(|p| p.starts_with("crates/x/target/")),
        "the cargo output directory is scanned: {seen:?}"
    );
    // The real tree: build.rs of a crate is read.
    let live_seen: Vec<String> = live().into_iter().map(|(p, _)| p).collect();
    assert!(live_seen.iter().any(|p| p == "crates/wb-proto/build.rs"));
}
