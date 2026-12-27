//! CI-03: single writer per table group, by source text (WB-003 Q-05; criterion 3C-02; docs/p0/07
//! section 4, docs/specs/WB-003-tasks.md 2.5 naming rule).
//!
//! RULE TABLE. An edit to the constants below needs architect review.
//!
//! - A `wb-store` function that writes starts with `insert_`, `update_`, `upsert_`, `delete_`,
//!   `revoke_`, `set_`, `touch_` or `lock_`. A reader starts with `get_`, `list_`, `count_`,
//!   `latest_` or is `scope_chain`, `schema_status`, `append`. Every `pub fn` (indented, `pub(..)`,
//!   `const`, `async`, `unsafe`, `extern`) of every file of every module that `crates/wb-store/src/lib.rs`
//!   lists with `pub mod` (but `db`, `migrate`, `failpoint`) must be one of the two, or be on
//!   `PURE_FNS` (no database access): a function with another prefix is named, so a new writer cannot
//!   hide behind a new prefix. `auth` and `projects` must have a writer (else the scan proves nothing).
//! - `wb_store::auth::<writer>` is named only under `crates/wb-server/src/api/auth/`.
//! - `wb_store::projects::<writer>` (tenancy tables; includes `lock_organization`,
//!   `lock_user_for_update`, `lock_user_key_share`) only in `crates/wb-server/src/projects.rs`.
//! - `wb_store::nodes::<writer>` and `wb_store::events::<writer>` (WB-008 part A, node tables and
//!   event tables; docs/specs/WB-008-tasks.md 2.9, T-13) only under `crates/wb-server/src/node_gateway/`.
//! - `wb_store::break_glass::<writer>` (WB-009 2.8) only in `crates/wb-server/src/break_glass.rs`.
//!   Both modules must exist and have a writer, as `auth` and `projects` must.
//! - Any other module of `wb_store` (but `db`, `migrate`, `failpoint`) has no allowed caller of a
//!   writer. `audit::append` may be called from anywhere (it is a reader name by rule). A call of a
//!   function with no prefix of either kind is named, from every file.
//! - The last segment decides, so an associated function (`wb_store::auth::UserRow::insert(`) is
//!   classified like a function.
//! - A path with two segments, `wb_store::<name>`, is legal for a module, a type, or a name on
//!   `ROOT_ITEMS` (the real root re-exports): a re-export of a writer at the root is named.
//! - `use wb_store::auth`, `use wb_store::projects` (a module with a writer), an item of them, a
//!   group that holds them, a glob `use wb_store::*` and a rename `use wb_store as x` are forbidden in
//!   `src/` of every crate but `wb-store`, and anywhere in `crates/wb-server/` (EM decision, the
//!   architect records it), so the text rule above sees every call. The call itself is named too by
//!   its short name: `auth::insert_user(` and a bare `insert_user(` (a name of a writer, not
//!   defined in the same file), whatever brought it in (`use super::auth;` in a file of the server).
//! - A macro that builds the path (`wb_store::auth::$f()`) is named: the call cannot be read.
//! - `extern crate wb_store` is named outside `wb-store`.
//! - `lib.rs` of `wb-store` (and any file outside that module) never `pub use`s an item of a writer
//!   module: callers would then name it without the module.
//! - Inside `wb-store`, a module never calls a writer of another module.
//!
//! The rule applies to every `.rs` file under `crates/` outside `crates/wb-store/` (its own tests
//! call its writers). A writer is any path `wb_store::<module>::<name>`, called or not (passing the
//! function as a value is a call site too). `check` is a pure function over (repo-relative path,
//! text) pairs; mutations are made in memory.

mod ci_scan;

use ci_scan::{Tok, mask, paths, repo_root, rust_files, tokens, with_text};
use std::collections::BTreeSet;

const WRITER_PREFIXES: [&str; 8] = [
    "insert_", "update_", "upsert_", "delete_", "revoke_", "set_", "touch_", "lock_",
];
const READER_PREFIXES: [&str; 4] = ["get_", "list_", "count_", "latest_"];
const READER_NAMES: [&str; 3] = ["scope_chain", "schema_status", "append"];

/// Modules of `wb-store` that write no table: any name is fine.
const INFRA_MODULES: [&str; 3] = ["db", "migrate", "failpoint"];
/// Modules that must exist and have a writer, with their file.
const WRITER_MODULES: [(&str, &str); 8] = [
    ("auth", "crates/wb-store/src/auth.rs"),
    ("projects", "crates/wb-store/src/projects.rs"),
    ("nodes", "crates/wb-store/src/nodes.rs"),
    ("events", "crates/wb-store/src/events.rs"),
    ("break_glass", "crates/wb-store/src/break_glass.rs"),
    ("agents", "crates/wb-store/src/agents.rs"),
    ("workflow", "crates/wb-store/src/workflow.rs"),
    ("executions", "crates/wb-store/src/executions.rs"),
];
/// Pure functions (no database access) whose name has no prefix of the rule: (module, name).
/// `canonical_json` builds the bytes of an audit row; `for_test` builds a value in tests.
const PURE_FNS: [(&str, &str); 2] = [("audit", "canonical_json"), ("projects", "for_test")];
/// The lowercase names that `lib.rs` of `wb-store` re-exports at the root (`wb_store::<name>`).
const ROOT_ITEMS: [&str; 3] = ["embedded", "migrate", "migrate_with"];
const STORE_SRC: &str = "crates/wb-store/src/";
const STORE_LIB: &str = "crates/wb-store/src/lib.rs";
const AUTH_CALLERS: &str = "crates/wb-server/src/api/auth/";
const PROJECTS_CALLER: &str = "crates/wb-server/src/projects.rs";
/// WB-011-tasks 2.8: the agent registry is the only caller of the writers of `agents`.
const AGENTS_CALLER: &str = "crates/wb-server/src/agent_registry.rs";
/// WB-011-tasks 2.8: the native backend writes definitions, runs and tasks; `executions` writes
/// executions and their snapshots.
const NATIVE_CALLERS: &str = "crates/wb-workflow/src/native/";
const EXECUTION_CALLERS: &str = "crates/wb-workflow/src/executions/";
/// The writers of `events` for the stream of a run, which the native backend also calls.
const RUN_EVENT_WRITERS: [&str; 3] = [
    "insert_run_stream",
    "update_stream_last_seq_by",
    "insert_run_events",
];
/// WB-009 2.8: the one command that changes a stored event or audit record.
const BREAK_GLASS_CALLER: &str = "crates/wb-server/src/break_glass.rs";
/// WB-008 2.9: the node gateway is the only caller of the writers of `nodes` and `events`.
const NODE_CALLERS: &str = "crates/wb-server/src/node_gateway/";
/// The D-1 row locks (2.5): writers of the `projects` group by the `lock_` rule.
const D1_LOCKS: [&str; 2] = ["lock_user_for_update", "lock_user_key_share"];

#[derive(Debug, PartialEq, Eq)]
enum Kind {
    Writer,
    Reader,
    Unknown,
}

fn classify(name: &str) -> Kind {
    if WRITER_PREFIXES.iter().any(|p| name.starts_with(p)) {
        Kind::Writer
    } else if READER_NAMES.contains(&name) || READER_PREFIXES.iter().any(|p| name.starts_with(p)) {
        Kind::Reader
    } else {
        Kind::Unknown
    }
}

fn lower(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_lowercase())
}

fn is_pure(module: &str, name: &str) -> bool {
    PURE_FNS.contains(&(module, name))
}

/// `wb_store::<module>` writers may be named from `path` only if this says so.
fn may_write(module: &str, name: &str, path: &str) -> bool {
    match module {
        "auth" => path.starts_with(AUTH_CALLERS),
        "projects" => path == PROJECTS_CALLER,
        "agents" => path == AGENTS_CALLER,
        "break_glass" => path == BREAK_GLASS_CALLER,
        "workflow" => path.starts_with(NATIVE_CALLERS),
        "executions" => path.starts_with(EXECUTION_CALLERS),
        "nodes" => path.starts_with(NODE_CALLERS),
        "events" => {
            path.starts_with(NODE_CALLERS)
                || (RUN_EVENT_WRITERS.contains(&name) && path.starts_with(NATIVE_CALLERS))
        }
        _ => false,
    }
}

/// The names of every `pub fn` of a file at any depth, with their lines: `pub fn`, an indented one
/// in an `impl`, `pub(crate)`, `pub(in path)`, and the `const`, `async`, `unsafe`, `extern "C"`
/// forms in any order.
fn pub_fns(text: &str) -> Vec<(usize, String)> {
    let toks = tokens(&mask(text, false));
    let word = |k: usize| toks.get(k).map_or("", |t| t.text.as_str());
    let mut out = Vec::new();
    for k in 0..toks.len() {
        if word(k) != "pub" {
            continue;
        }
        let mut j = k + 1;
        if word(j) == "(" {
            while j < toks.len() && word(j) != ")" {
                j += 1;
            }
            j += 1;
        }
        while matches!(
            word(j),
            "const" | "async" | "unsafe" | "extern" | "default" | "\""
        ) {
            j += 1;
        }
        if word(j) == "fn" && word(j + 1).starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        {
            out.push((toks[j + 1].line, word(j + 1).to_string()));
        }
    }
    out
}

/// The modules `pub mod name;` of the text of `lib.rs`.
fn pub_mods(lib: &str) -> Vec<String> {
    let toks = tokens(&mask(lib, false));
    let word = |k: usize| toks.get(k).map_or("", |t| t.text.as_str());
    (0..toks.len())
        .filter(|&k| word(k) == "pub" && word(k + 1) == "mod" && word(k + 3) == ";")
        .map(|k| word(k + 2).to_string())
        .collect()
}

/// The files of the store module `module`: `src/<module>.rs` and everything under `src/<module>/`.
fn module_files<'a>(files: &'a [(String, String)], module: &str) -> Vec<&'a (String, String)> {
    let one = format!("{STORE_SRC}{module}.rs");
    let dir = format!("{STORE_SRC}{module}/");
    files
        .iter()
        .filter(|(p, _)| *p == one || p.starts_with(&dir))
        .collect()
}

/// The paths a `use` item brings in, as segment lists: `use a::{b, c::{self, d}}` gives `a::b`,
/// `a::c`, `a::c::d`. A glob ends in `*`; an `as` alias is dropped.
fn expand(t: &[&str], i: &mut usize, prefix: Vec<String>, out: &mut Vec<Vec<String>>) {
    let mut path = prefix;
    loop {
        match t.get(*i).copied().unwrap_or(";") {
            "{" => {
                *i += 1;
                while t.get(*i).is_some_and(|x| *x != "}") {
                    let before = *i;
                    expand(t, i, path.clone(), out);
                    if t.get(*i) == Some(&",") {
                        *i += 1;
                    }
                    if *i == before {
                        *i += 1; // never loop on a token this parser does not know
                    }
                }
                *i += 1;
                return;
            }
            "*" => {
                path.push("*".into());
                *i += 1;
                out.push(path);
                return;
            }
            "::" => *i += 1,
            x if x
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_') =>
            {
                if x != "self" {
                    path.push(x.to_string());
                }
                *i += 1;
                if t.get(*i) == Some(&"as") {
                    *i += 2;
                }
                if t.get(*i) != Some(&"::") {
                    out.push(path);
                    return;
                }
            }
            _ => return,
        }
    }
}

/// Every `use` item of the tokens: (line, is it `pub use`, the paths it brings in).
fn use_items(toks: &[Tok]) -> Vec<(usize, bool, Vec<Vec<String>>)> {
    let words: Vec<&str> = toks.iter().map(|t| t.text.as_str()).collect();
    let mut out = Vec::new();
    for (k, w) in words.iter().enumerate() {
        if *w != "use" {
            continue;
        }
        let public = k > 0 && matches!(words[k - 1], "pub" | ")");
        let end = words[k..]
            .iter()
            .position(|x| *x == ";")
            .map_or(words.len(), |e| k + e);
        let mut i = k + 1;
        let mut found = Vec::new();
        expand(&words[..end], &mut i, Vec::new(), &mut found);
        out.push((toks[k].line, public, found));
    }
    out
}

/// Violations as `path:line: rule`. Empty = pass.
fn check(files: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();

    // 1. The modules of the store, and every function of each of them.
    let lib = files.iter().find(|(p, _)| p == STORE_LIB);
    let all_mods: Vec<String> = lib.map(|(_, t)| pub_mods(t)).unwrap_or_default();
    if lib.is_none() {
        out.push(format!(
            "{STORE_LIB}:1: file not found: cannot list the modules of wb-store"
        ));
    }
    let mut mods: Vec<String> = all_mods
        .iter()
        .filter(|m| !INFRA_MODULES.contains(&m.as_str()))
        .cloned()
        .collect();
    for (m, _) in WRITER_MODULES {
        if !mods.iter().any(|x| x == m) {
            mods.push(m.to_string());
        }
    }
    // Per module: the names of its functions that are a writer or have no prefix of the rule.
    let mut risky: Vec<(String, BTreeSet<String>)> = Vec::new();
    for m in &mods {
        let mf = module_files(files, m);
        let canonical = format!("{STORE_SRC}{m}.rs");
        if mf.is_empty() {
            out.push(format!(
                "{canonical}:1: file not found: cannot classify the writers of `{m}`"
            ));
            continue;
        }
        let mut writers = 0;
        let mut names = BTreeSet::new();
        for (file, text) in mf {
            for (line, name) in pub_fns(text) {
                match classify(&name) {
                    _ if is_pure(m, &name) => {}
                    Kind::Writer => {
                        writers += 1;
                        names.insert(name);
                    }
                    Kind::Reader => {}
                    Kind::Unknown => {
                        out.push(format!(
                            "{file}:{line}: `{name}` has no writer prefix and is no listed reader: name it with a writer prefix (insert_, update_, upsert_, delete_, revoke_, set_, touch_, lock_) or a reader prefix (get_, list_, count_, latest_)"
                        ));
                        names.insert(name);
                    }
                }
            }
        }
        if writers == 0 && WRITER_MODULES.iter().any(|(w, _)| *w == m.as_str()) {
            out.push(format!(
                "{canonical}:1: no writer found: the scan would pass without proof"
            ));
        }
        risky.push((m.clone(), names));
    }
    let risky_in = |module: &str, name: &str| {
        risky
            .iter()
            .any(|(m, names)| m == module && names.contains(name))
    };
    let risky_any = |name: &str| risky.iter().any(|(_, names)| names.contains(name));
    // The modules a `use` may not name: those with a writer, and the two that must have one.
    let banned: Vec<&str> = risky
        .iter()
        .filter(|(m, names)| {
            !names.is_empty() || WRITER_MODULES.iter().any(|(w, _)| *w == m.as_str())
        })
        .map(|(m, _)| m.as_str())
        .collect();

    for (path, text) in files {
        let toks: Vec<Tok> = tokens(&mask(text, false));
        let word = |k: usize| toks.get(k).map_or("", |t| t.text.as_str());
        let in_store = path.starts_with("crates/wb-store/");
        let parts: Vec<&str> = path.split('/').collect();
        let in_crate_src = parts.len() >= 4 && parts[0] == "crates" && parts[2] == "src";

        if !in_store {
            // 2. Every reference to a function of another crate's view of the store.
            for (line, segs) in paths(&toks) {
                if segs[0] == "wb_store" {
                    match segs.len() {
                        1 => {}
                        2 => {
                            let n = segs[1].as_str();
                            if lower(n)
                                && !all_mods.iter().any(|m| m == n)
                                && !ROOT_ITEMS.contains(&n)
                            {
                                out.push(format!(
                                    "{path}:{line}: wb_store::{n} is a root item that is no module and not on ROOT_ITEMS: a re-exported writer?"
                                ));
                            }
                        }
                        _ => {
                            let (module, name) = (segs[1].as_str(), segs[segs.len() - 1].as_str());
                            let shown = segs[2..].join("::");
                            if INFRA_MODULES.contains(&module)
                                || !lower(name)
                                || is_pure(module, name)
                            {
                                continue; // infrastructure, or a type, a constant, a variant
                            }
                            match classify(name) {
                                Kind::Writer if !may_write(module, name, path) => out.push(format!(
                                    "{path}:{line}: writer wb_store::{module}::{shown} named outside its module ({})",
                                    match module {
                                        "auth" => AUTH_CALLERS,
                                        "projects" => PROJECTS_CALLER,
                                "break_glass" => BREAK_GLASS_CALLER,
                                        "agents" => AGENTS_CALLER,
                                        "workflow" => NATIVE_CALLERS,
                                        "executions" => EXECUTION_CALLERS,
                                        "nodes" | "events" => NODE_CALLERS,
                                        _ => "no module may call it",
                                    }
                                )),
                                Kind::Unknown if mods.iter().any(|m| m == module) => out.push(format!(
                                    "{path}:{line}: wb_store::{module}::{shown} has no writer or reader prefix: CI-03 cannot tell if it writes"
                                )),
                                _ => {}
                            }
                        }
                    }
                } else {
                    // `use super::auth;` then `auth::insert_user()`, `super::auth::insert_user()`,
                    // `$k::auth::insert_user()`: the last two segments of a path that does not start
                    // with `wb_store` are the module and the name of a writer. (`use ::wb_store::..`
                    // reads as the path `use::wb_store::..`: the keyword is not a segment.)
                    let tail = if segs[0] == "use" {
                        &segs[1..]
                    } else {
                        &segs[..]
                    };
                    if tail.len() >= 2
                        && tail[0] != "wb_store"
                        && risky_in(&tail[tail.len() - 2], &tail[tail.len() - 1])
                    {
                        let (m, n) = (&tail[tail.len() - 2], &tail[tail.len() - 1]);
                        out.push(format!(
                            "{path}:{line}: {m}::{n} is a wb-store writer (or has no prefix of the rule) named by a short path: name wb_store::{m}::{n} in full"
                        ));
                    }
                }
            }
            // A bare `insert_user(` (a `use wb_store::auth::{insert_user}` brought it in).
            for (k, t) in toks.iter().enumerate() {
                if risky_any(&t.text)
                    && word(k + 1) == "("
                    && !matches!(word(k.wrapping_sub(1)), "::" | "." | "fn")
                    && !(0..toks.len()).any(|j| word(j) == "fn" && word(j + 1) == t.text)
                {
                    out.push(format!(
                        "{path}:{}: `{}(` is a wb-store writer (or has no prefix of the rule) called by its bare name: name wb_store::<module>::{} in full",
                        t.line, t.text, t.text
                    ));
                }
            }
            // A macro that builds the path: `wb_store::auth::$f()` or `wb_store::$m::f()`.
            for (k, t) in toks.iter().enumerate() {
                let by_macro = word(k + 1) == "::"
                    && (word(k + 2) == "$"
                        || (mods.iter().any(|m| m == word(k + 2))
                            && word(k + 3) == "::"
                            && word(k + 4) == "$"));
                if t.text == "wb_store" && by_macro {
                    out.push(format!(
                        "{path}:{}: wb_store path built by a macro (`$`): CI-03 cannot read which function it calls",
                        t.line
                    ));
                }
                if t.text == "extern" && word(k + 1) == "crate" && word(k + 2) == "wb_store" {
                    out.push(format!(
                        "{path}:{}: `extern crate wb_store` renames the store past the path rules",
                        t.line
                    ));
                }
            }
        }

        // 3. Inside wb-store: no call from one module into the writers of another, and no
        // `pub use` of an item of a module with a writer outside that module.
        if path.starts_with(STORE_SRC) {
            for (line, segs) in paths(&toks) {
                if segs.len() < 3 || !matches!(segs[0].as_str(), "crate" | "super") {
                    continue;
                }
                let name = segs[segs.len() - 1].as_str();
                for m in &mods {
                    if segs[1] == *m
                        && !module_files(files, m).iter().any(|(p, _)| p == path)
                        && classify(name) != Kind::Reader
                        && lower(name)
                        && !is_pure(m, name)
                    {
                        out.push(format!(
                            "{path}:{line}: wb-store writer {m}::{} named from another module",
                            segs[2..].join("::")
                        ));
                    }
                }
            }
            for (line, public, found) in use_items(&toks) {
                if !public {
                    continue;
                }
                for p in &found {
                    let rest: Vec<&String> = p
                        .iter()
                        .skip_while(|s| matches!(s.as_str(), "crate" | "self" | "super"))
                        .collect();
                    let Some(first) = rest.first() else { continue };
                    if banned.contains(&first.as_str())
                        && !module_files(files, first).iter().any(|(f, _)| f == path)
                    {
                        out.push(format!(
                            "{path}:{line}: `pub use` of `{}` re-exports an item of the writer module `{first}`: callers would name it without the module",
                            p.join("::")
                        ));
                    }
                }
            }
        }

        // 4. No `use` of the writer modules: in `src/` of every crate but wb-store, and in all of
        // wb-server.
        if !in_store && (in_crate_src || path.starts_with("crates/wb-server/")) {
            for (line, _, found) in use_items(&toks) {
                // One message per `use` item: the first path that breaks the rule.
                let bad = found.iter().find(|p| {
                    p.first().is_some_and(|s| s == "wb_store")
                        && (p.len() == 1 || p[1] == "*" || banned.contains(&p[1].as_str()))
                });
                if let Some(p) = bad {
                    out.push(format!(
                        "{path}:{line}: `use {}` of wb_store: name the full path at each call (2.5)",
                        p.join("::")
                    ));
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

/// Violations that `mutated` has and `files` has not. Every rule but the classification looks at
/// one file (the store rules read `crates/wb-store/src/`, so those files are always in), so only the changed files and the store sources are checked: the whole
/// tree is checked once, by the live test.
fn added(files: &[(String, String)], mutated: &[(String, String)]) -> Vec<String> {
    let changed: Vec<&str> = mutated
        .iter()
        .filter(|(p, t)| {
            files
                .iter()
                .find(|(q, _)| q == p)
                .is_none_or(|(_, u)| u != t)
        })
        .map(|(p, _)| p.as_str())
        .collect();
    let subset = |all: &[(String, String)]| -> Vec<(String, String)> {
        all.iter()
            .filter(|(p, _)| changed.contains(&p.as_str()) || p.starts_with(STORE_SRC))
            .cloned()
            .collect()
    };
    let before = check(&subset(files));
    check(&subset(mutated))
        .into_iter()
        .filter(|v| !before.contains(v))
        .collect()
}

/// The mutation adds exactly one violation: at `path:line`, holding `needle`.
fn assert_named(files: &[(String, String)], path: &str, text: &str, line: usize, needle: &str) {
    let new = added(files, &with_text(files, path, text));
    let want = format!("{path}:{line}:");
    assert!(
        new.len() == 1 && new[0].starts_with(&want) && new[0].contains(needle),
        "mutation of {path} with `{text}`: wanted one violation starting `{want}` with `{needle}`, got {new:?}"
    );
}

fn assert_legal(files: &[(String, String)], path: &str, text: &str) {
    let new = added(files, &with_text(files, path, text));
    assert!(
        new.is_empty(),
        "{path} with `{text}` must be legal, got {new:?}"
    );
}

fn writers_of(files: &[(String, String)], file: &str) -> Vec<String> {
    let (_, text) = files.iter().find(|(p, _)| p == file).expect(file);
    pub_fns(text)
        .into_iter()
        .map(|(_, n)| n)
        .filter(|n| classify(n) == Kind::Writer)
        .collect()
}

// ---- 3C-02 ----------------------------------------------------------------------------------

#[test]
fn ci03_t3c02_unmodified_tree_has_no_violation() {
    let files = live();
    let v = check(&files);
    assert!(v.is_empty(), "CI-03 violations:\n{}", v.join("\n"));
}

#[test]
fn ci03_t3c02_the_scan_sees_the_writers_it_guards() {
    let files = live();
    let auth = writers_of(&files, "crates/wb-store/src/auth.rs");
    let projects = writers_of(&files, "crates/wb-store/src/projects.rs");
    for w in [
        "insert_user",
        "set_user_status",
        "insert_session",
        "revoke_user_sessions",
        "touch_session",
    ] {
        assert!(
            auth.iter().any(|n| n == w),
            "auth writer {w} not found in {auth:?}"
        );
    }
    for w in [
        "insert_organization",
        "insert_workspace",
        "insert_project",
        "upsert_membership",
        "delete_membership",
        "lock_organization",
    ] {
        assert!(
            projects.iter().any(|n| n == w),
            "projects writer {w} not found in {projects:?}"
        );
    }
    // D-1 (2.5): the two row locks are writers of the projects group by the `lock_` rule.
    for w in D1_LOCKS {
        assert!(
            projects.iter().any(|n| n == w),
            "D-1 lock {w} not found in {projects:?}"
        );
    }
    let agents = writers_of(&files, "crates/wb-store/src/agents.rs");
    assert!(
        agents.iter().any(|n| n == "insert_agent_definition"),
        "agents writer not found in {agents:?}"
    );
    for (file, names) in [
        (
            "crates/wb-store/src/workflow.rs",
            &[
                "insert_workflow_run",
                "lock_workflow_run",
                "lock_run_submitter",
            ][..],
        ),
        (
            "crates/wb-store/src/executions.rs",
            &["insert_agent_executions"][..],
        ),
        ("crates/wb-store/src/events.rs", &RUN_EVENT_WRITERS[..]),
    ] {
        let found = writers_of(&files, file);
        for w in names {
            assert!(found.iter().any(|n| n == w), "{w} not found in {found:?}");
        }
    }
    // The real callers are inside the allowed files, so the guard passes for a reason.
    let hits = |dir: &str, module: &str| {
        files
            .iter()
            .filter(|(p, _)| p.starts_with(dir))
            .any(|(_, t)| t.contains(&format!("wb_store::{module}::")))
    };
    assert!(hits(AUTH_CALLERS, "auth") && hits(PROJECTS_CALLER, "projects"));
    assert!(hits(AGENTS_CALLER, "agents"));
    assert!(hits(NATIVE_CALLERS, "workflow") && hits(NATIVE_CALLERS, "events"));
    assert!(hits(EXECUTION_CALLERS, "executions"));
}

#[test]
fn ci03_t3c02_auth_writer_called_from_another_file_is_named() {
    let files = live();
    for path in [
        "crates/wb-server/src/projects.rs",
        "crates/wb-server/src/api/tenancy.rs",
        "crates/wb-server/src/api/members.rs",
        "crates/wb-server/src/api/guard.rs",
        "crates/wb-server/src/main.rs",
        "crates/wb-server/src/api/session_like.rs", // a new file next to api/, not under api/auth/
        "crates/wb-workflow/src/lib.rs",
        "crates/wb-acceptance/tests/b_tenancy.rs",
    ] {
        assert_named(
            &files,
            path,
            "fn f() { wb_store::auth::insert_user(); }",
            1,
            "wb_store::auth::insert_user",
        );
    }
    for name in [
        "set_user_status",
        "revoke_user_sessions",
        "insert_session",
        "touch_session",
        "set_password_hash",
    ] {
        assert_named(
            &files,
            "crates/wb-server/src/api/tenancy.rs",
            &format!("const _: () = {{ let _ = wb_store::auth::{name}; }};"),
            1,
            &format!("wb_store::auth::{name}"),
        );
    }
    // Legal: under api/auth/ (existing file and a new one), and the readers anywhere.
    assert_legal(
        &files,
        "crates/wb-server/src/api/auth/users.rs",
        "fn f() { wb_store::auth::insert_user(); }",
    );
    assert_legal(
        &files,
        "crates/wb-server/src/api/auth/new_file.rs",
        "fn f() { wb_store::auth::revoke_session(); }",
    );
    assert_legal(
        &files,
        "crates/wb-server/src/projects.rs",
        "fn f() { wb_store::auth::get_user(); wb_store::auth::list_users(); }",
    );
}

#[test]
fn ci03_t3c02_tenancy_writer_called_from_another_file_is_named() {
    let files = live();
    for name in [
        "insert_organization",
        "insert_workspace",
        "insert_project",
        "upsert_membership",
        "delete_membership",
        "lock_organization",
        "lock_user_for_update",
        "lock_user_key_share",
    ] {
        for path in [
            "crates/wb-server/src/api/tenancy.rs",
            "crates/wb-server/src/api/members.rs",
            "crates/wb-server/src/api/auth/users.rs",
            "crates/wb-server/src/api/auth/handlers.rs",
            "crates/wb-server/src/main.rs",
        ] {
            assert_named(
                &files,
                path,
                &format!("fn f() {{ wb_store::projects::{name}(); }}"),
                1,
                &format!("wb_store::projects::{name}"),
            );
        }
        assert_legal(
            &files,
            PROJECTS_CALLER,
            &format!("fn f() {{ wb_store::projects::{name}(); }}"),
        );
    }
    // A call spread over lines is still one path.
    assert_named(
        &files,
        "crates/wb-server/src/api/tenancy.rs",
        "fn f() {\n    wb_store\n        ::projects\n        ::insert_project(\n    );\n}",
        2,
        "insert_project",
    );
    // Readers of the group are free.
    assert_legal(
        &files,
        "crates/wb-server/src/api/tenancy.rs",
        "fn f() { wb_store::projects::get_project(); wb_store::projects::scope_chain(); wb_store::projects::count_org_admins(); }",
    );
}

#[test]
fn ci03_t3c02_an_unlisted_writer_prefix_is_named() {
    let files = live();
    // The definition: a new function in the store with a prefix the rule does not know.
    for (file, name) in [
        ("crates/wb-store/src/auth.rs", "purge_sessions"),
        ("crates/wb-store/src/projects.rs", "remove_member"),
        ("crates/wb-store/src/projects.rs", "grant_role"),
    ] {
        assert_named(
            &files,
            file,
            &format!("pub async fn {name}(tx: &Tx<'_>) {{}}"),
            1,
            &format!("`{name}` has no writer prefix"),
        );
    }
    // The call, from any file, even from the file that may call writers.
    assert_named(
        &files,
        PROJECTS_CALLER,
        "fn f() { wb_store::projects::remove_member(); }",
        1,
        "no writer or reader prefix",
    );
    assert_named(
        &files,
        "crates/wb-server/src/api/auth/users.rs",
        "fn f() { wb_store::auth::purge_sessions(); }",
        1,
        "no writer or reader prefix",
    );
    // A new writer prefix that the rule lists is fine to define.
    let ok = with_text(
        &files,
        "crates/wb-store/src/auth.rs",
        "pub async fn revoke_all(tx: &Tx<'_>) {}",
    );
    assert_eq!(added(&files, &ok), Vec::<String>::new());
}

#[test]
fn ci03_t3c02_other_modules_have_no_allowed_writer_caller() {
    let files = live();
    // A table group that does not exist in M1: no caller is allowed yet.
    assert_named(
        &files,
        "crates/wb-server/src/projects.rs",
        "fn f() { wb_store::reports::update_run(); }",
        1,
        "no module may call it",
    );
    assert_named(
        &files,
        "crates/wb-server/src/api/ops.rs",
        "fn f() { wb_store::audit::insert_extra(); }",
        1,
        "no module may call it",
    );
    // `audit::append` from any module, and the infrastructure modules, are fine.
    assert_legal(
        &files,
        "crates/wb-server/src/api/ops.rs",
        "fn f() { wb_store::audit::append(); wb_store::db::begin(); wb_store::db::commit(); wb_store::migrate::schema_status(); wb_store::failpoint::armed(\"x\"); wb_store::migrate(); }",
    );
}

#[test]
fn ci03_t3c02_use_of_the_writer_modules_in_the_server_is_named() {
    let files = live();
    for (text, shown) in [
        ("use wb_store::projects;", "wb_store::projects"),
        ("use wb_store::auth;", "wb_store::auth"),
        ("use wb_store::auth::UserRow;", "wb_store::auth::UserRow"),
        (
            "use wb_store::projects::{ScopeChain, ScopeRef};",
            "wb_store::projects::ScopeChain",
        ),
        (
            "pub use wb_store::projects::ScopeChain;",
            "wb_store::projects::ScopeChain",
        ),
        ("use wb_store::{Db, auth};", "wb_store::auth"),
        (
            "use wb_store::{auth::{self, UserRow}, Db};",
            "wb_store::auth",
        ),
        (
            "use wb_store::{\n    Db,\n    projects as p,\n};",
            "wb_store::projects",
        ),
        ("use wb_store::*;", "wb_store::*"),
        ("use wb_store as store;", "`use wb_store`"),
        (
            "use ::wb_store::auth::insert_user;",
            "wb_store::auth::insert_user",
        ),
    ] {
        for path in [
            "crates/wb-server/src/api/tenancy.rs",
            "crates/wb-server/src/api/auth/users.rs",
            "crates/wb-server/src/projects.rs",
            "crates/wb-server/tests/openapi.rs",
        ] {
            assert_named(&files, path, text, 1, shown);
        }
    }
    // Legal: the other items, in a group, in the server; and `use wb_store::projects` elsewhere is
    // the store's own business (its tests), not a server rule.
    for text in [
        "use wb_store::{Db, StoreError};",
        "use wb_store::audit::NewAudit;",
        "use wb_store::audit::{AuditRow, NewAudit};",
        "use wb_store::migrate::SchemaStatus;",
        "use wb_store::db::{begin, commit};",
        "use wb_store::StoreError;",
    ] {
        assert_legal(&files, "crates/wb-server/src/api/ops.rs", text);
    }
    assert_legal(
        &files,
        "crates/wb-store/tests/store_auth.rs",
        "use wb_store::auth;",
    );
    assert_legal(
        &files,
        "crates/wb-acceptance/tests/x.rs",
        "use wb_store::projects::ScopeRef;",
    );
    // Type paths are not calls: aliases stay legal.
    assert_legal(
        &files,
        "crates/wb-server/src/api/members.rs",
        "type X = wb_store::projects::MembershipRow;\ntype Y = wb_store::auth::UserRow;",
    );
}

#[test]
fn ci03_t3c02_comments_and_strings_never_count() {
    let files = live();
    assert_legal(
        &files,
        "crates/wb-server/src/api/tenancy.rs",
        "// wb_store::auth::insert_user( and use wb_store::projects;\n\
         /* wb_store::projects::insert_project() */\n\
         /// `wb_store::projects::lock_organization(`\n\
         const A: &str = \"wb_store::auth::insert_user( use wb_store::auth;\";\n\
         const B: &str = r#\"wb_store::projects::upsert_membership\"#;",
    );
}

#[test]
fn ci03_t3c02_store_modules_do_not_call_each_others_writers() {
    let files = live();
    assert_named(
        &files,
        "crates/wb-store/src/projects.rs",
        "fn f() { crate::auth::insert_user(); }",
        1,
        "wb-store writer auth::insert_user",
    );
    assert_named(
        &files,
        "crates/wb-store/src/auth.rs",
        "fn f() { super::projects::lock_organization(); }",
        1,
        "wb-store writer projects::lock_organization",
    );
    assert_named(
        &files,
        "crates/wb-store/src/audit.rs",
        "fn f() { crate::projects::insert_project(); }",
        1,
        "wb-store writer projects::insert_project",
    );
    // Its own module and the readers are fine.
    assert_legal(
        &files,
        "crates/wb-store/src/auth.rs",
        "fn f() { crate::auth::insert_user(); crate::projects::scope_chain(); }",
    );
}

#[test]
fn ci03_t3c02_a_scan_that_finds_no_writer_fails_closed() {
    // lib.rs and the eight writer modules are all missing.
    let v = check(&[]);
    assert_eq!(v.len(), 9, "{v:?}");
    assert!(v.iter().all(|m| m.contains("file not found")), "{v:?}");
    for (_, file) in WRITER_MODULES {
        assert!(v.iter().any(|m| m.starts_with(file)), "{file}: {v:?}");
    }
    let mut empty = vec![(
        STORE_LIB.to_string(),
        "pub mod auth;\npub mod projects;\npub mod nodes;\npub mod events;\npub mod break_glass;\npub mod agents;\npub mod workflow;\npub mod executions;"
            .to_string(),
    )];
    for (_, file) in WRITER_MODULES {
        empty.push((file.to_string(), "pub fn get_x() {}".to_string()));
    }
    let v = check(&empty);
    assert_eq!(v.len(), 8, "{v:?}");
    assert!(v.iter().all(|m| m.contains("no writer found")), "{v:?}");
    for (_, file) in WRITER_MODULES {
        assert!(v.iter().any(|m| m.starts_with(file)), "{file}: {v:?}");
    }
}

#[test]
fn ci03_t3c02_agents_writer_called_from_another_file_is_named() {
    let files = live();
    for path in [
        "crates/wb-server/src/api/agents.rs",
        "crates/wb-server/src/projects.rs",
        "crates/wb-workflow/src/lib.rs",
    ] {
        assert_named(
            &files,
            path,
            "fn f() { wb_store::agents::insert_agent_definition(); }",
            1,
            "wb_store::agents::insert_agent_definition",
        );
    }
}

#[test]
fn ci03_t3c02_run_and_execution_writers_called_from_another_file_are_named() {
    let files = live();
    let native = "crates/wb-workflow/src/native/mod.rs";
    let executions = "crates/wb-workflow/src/executions/mod.rs";
    let elsewhere = "crates/wb-server/src/api/runs.rs";
    for (path, call) in [
        (elsewhere, "workflow::update_workflow_run_state"),
        (elsewhere, "workflow::lock_workflow_run"),
        (executions, "workflow::insert_workflow_run"),
        (native, "executions::insert_agent_executions"),
        (elsewhere, "executions::insert_execution_policy_snapshots"),
        (elsewhere, "events::insert_run_events"),
        (executions, "events::insert_run_stream"),
        // The native backend writes the stream of a run only.
        (native, "events::insert_node_stream"),
        (native, "events::insert_platform_event"),
    ] {
        let name = format!("wb_store::{call}");
        assert_named(&files, path, &format!("fn f() {{ {name}(); }}"), 1, &name);
    }
}

#[test]
fn ci03_t9c_only_the_break_glass_command_names_the_break_glass_writers() {
    let files = live();
    for name in ["set_event_tombstone", "set_audit_tombstone"] {
        let call = format!("fn f() {{ wb_store::break_glass::{name}(); }}");
        for path in [
            "crates/wb-server/src/main.rs",
            "crates/wb-server/src/api/auth/users.rs",
            "crates/wb-server/src/node_gateway/ingest.rs",
            "crates/wb-server/src/break_glass_other.rs",
        ] {
            assert_named(&files, path, &call, 1, name);
        }
        assert_legal(&files, BREAK_GLASS_CALLER, &call);
    }
}

// ---- review round: scope, classification, bypass forms ---------------------------------------

/// Every `(line, needle)` is named by a violation the mutation adds (other violations may exist:
/// `use wb_store::auth;` and the call after it are two).
fn assert_all(files: &[(String, String)], path: &str, text: &str, wants: &[(usize, &str)]) {
    let new = added(files, &with_text(files, path, text));
    for (line, needle) in wants {
        let want = format!("{path}:{line}:");
        assert!(
            new.iter()
                .any(|v| v.starts_with(&want) && v.contains(needle)),
            "mutation of {path} with `{text}`: wanted `{want}` with `{needle}`, got {new:?}"
        );
    }
}

/// The mutation adds exactly the violations `wants` names, and no other.
fn assert_exactly(files: &[(String, String)], path: &str, text: &str, wants: &[(usize, &str)]) {
    assert_all(files, path, text, wants);
    let new = added(files, &with_text(files, path, text));
    assert_eq!(
        new.len(),
        wants.len(),
        "mutation of {path} with `{text}`: {new:?}"
    );
}

/// Source files of the crates other than `wb-server` and `wb-store`.
const OTHER_CRATE_SRC: [&str; 6] = [
    "crates/wb-daemon/src/main.rs",
    "crates/wb-worker/src/main.rs",
    "crates/wb-workflow/src/native/mod.rs",
    "crates/wb-domain/src/lib.rs",
    "crates/wb-proto/src/lib.rs",
    "crates/wb-fake-agent/src/main.rs",
];

#[test]
fn ci03_the_use_ban_and_the_call_rule_cover_every_crate_src_outside_the_store() {
    let files = live();
    for path in OTHER_CRATE_SRC {
        for (text, shown) in [
            ("use wb_store::auth;", "wb_store::auth"),
            (
                "use wb_store::projects::ScopeRef;",
                "wb_store::projects::ScopeRef",
            ),
            ("use wb_store::{Db, projects as p};", "wb_store::projects"),
            ("use wb_store::*;", "wb_store::*"),
            ("use wb_store as store;", "`use wb_store`"),
        ] {
            assert_named(&files, path, text, 1, shown);
        }
        // The full path is named at the call for a writer, in the crates that may not call it.
        assert_named(
            &files,
            path,
            "fn f() { wb_store::auth::insert_user(); }",
            1,
            "wb_store::auth::insert_user",
        );
        // Not banned: the other modules and items.
        assert_legal(&files, path, "use wb_store::{Db, StoreError};");
        assert_legal(&files, path, "use wb_store::audit::NewAudit;");
    }
    // The tests of a crate other than the server are not `src/`: the old rule stays.
    for path in [
        "crates/wb-daemon/tests/x.rs",
        "crates/wb-workflow/tests/x.rs",
    ] {
        assert_legal(
            &files,
            path,
            "use wb_store::auth;\nuse wb_store::projects::ScopeRef;",
        );
    }
    // And everything of the server, as before.
    assert_named(
        &files,
        "crates/wb-server/tests/openapi.rs",
        "use wb_store::auth;",
        1,
        "wb_store::auth",
    );
    assert_named(
        &files,
        "crates/wb-server/build.rs",
        "use wb_store::projects;",
        1,
        "wb_store::projects",
    );
}

#[test]
fn ci03_a_short_name_call_is_named_whatever_brought_it_in() {
    let files = live();
    for path in [
        "crates/wb-server/src/api/tenancy.rs",
        "crates/wb-server/src/api/auth/users.rs", // the allowed caller names the full path too
        "crates/wb-server/src/projects.rs",
        "crates/wb-daemon/src/main.rs",
        "crates/wb-workflow/src/native/mod.rs",
    ] {
        assert_all(
            &files,
            path,
            "use wb_store::auth;\nfn f() { auth::insert_user(); }",
            &[(1, "wb_store::auth"), (2, "auth::insert_user")],
        );
        assert_all(
            &files,
            path,
            "use wb_store::auth::{insert_user};\nfn f() { insert_user(); }",
            &[(1, "wb_store::auth::insert_user"), (2, "`insert_user(`")],
        );
        // A longer path with the module and the name last, and a macro variable as its start.
        assert_exactly(
            &files,
            path,
            "fn f() { super::auth::insert_user(); }",
            &[(1, "auth::insert_user")],
        );
        assert_exactly(
            &files,
            path,
            "macro_rules! m { ($k:ident) => { $k::projects::insert_project() }; }",
            &[(1, "projects::insert_project")],
        );
        // `use super::auth;` names no store path: the call alone is named.
        assert_exactly(
            &files,
            path,
            "use super::auth;\nfn f() { auth::insert_user(); }",
            &[(2, "auth::insert_user")],
        );
        assert_exactly(
            &files,
            path,
            "use super::projects;\nfn f() { projects::lock_organization(); }",
            &[(2, "projects::lock_organization")],
        );
        assert_exactly(
            &files,
            path,
            "use crate::store_reexport::{update_last_login_if_password};\nfn f() { update_last_login_if_password(); }",
            &[(2, "`update_last_login_if_password(`")],
        );
        // Passed as a value after `use wb_store::projects::*` is a glob: the use is named.
        assert_named(
            &files,
            path,
            "use wb_store::projects::*;",
            1,
            "wb_store::projects::*",
        );
    }
    // `use wb_store::projects as p;` is the use ban's: the alias is not followed.
    assert_named(
        &files,
        "crates/wb-server/src/api/tenancy.rs",
        "use wb_store::projects as p;\nfn f() { p::insert_project(); }",
        1,
        "wb_store::projects",
    );
    // Legal: the server's own modules named `auth` and `projects`, readers, methods, and a function
    // of the same name that the file defines itself.
    for path in [
        "crates/wb-server/src/api/tenancy.rs",
        "crates/wb-daemon/src/main.rs",
    ] {
        assert_legal(
            &files,
            path,
            "fn f() { auth::session::issue(); auth::get_user(); projects::check_user_disable(); x.insert_user(); y::insert_user(); }",
        );
        assert_legal(
            &files,
            path,
            "fn insert_user() {}\nfn g() { insert_user(); }",
        );
    }
    // A string and a comment are not a call.
    assert_legal(
        &files,
        "crates/wb-daemon/src/main.rs",
        "// auth::insert_user() and insert_user(\nconst A: &str = \"auth::insert_user( insert_user(\";",
    );
}

#[test]
fn ci03_every_pub_fn_of_every_store_module_is_classified() {
    let files = live();
    let forms = [
        "pub fn purge() {}",
        "    pub fn purge(&self) {}",
        "pub(super) fn purge() {}",
        "pub(crate) fn purge() {}",
        "pub(in crate::x) fn purge() {}",
        "pub const fn purge() {}",
        "pub unsafe fn purge() {}",
        "pub async unsafe fn purge() {}",
        "pub const unsafe fn purge() {}",
        "pub extern \"C\" fn purge() {}",
        "impl T {\n    pub(crate) async fn purge() {}\n}",
    ];
    for file in [
        "crates/wb-store/src/auth.rs",
        "crates/wb-store/src/projects.rs",
        "crates/wb-store/src/audit.rs", // listed by lib.rs, not auth or projects
    ] {
        for form in forms {
            assert_named(
                &files,
                file,
                form,
                if form.starts_with("impl") { 2 } else { 1 },
                "`purge` has no writer prefix",
            );
        }
    }
    // The infrastructure modules take any name, and private functions and the text of a string or
    // a comment are not a `pub fn`.
    for file in [
        "crates/wb-store/src/db.rs",
        "crates/wb-store/src/migrate.rs",
        "crates/wb-store/src/failpoint.rs",
    ] {
        assert_legal(
            &files,
            file,
            "pub fn purge() {}\npub(crate) const fn zap() {}",
        );
    }
    assert_legal(
        &files,
        "crates/wb-store/src/audit.rs",
        "fn purge() {}\npub struct Purge;\n// pub fn purge() {}\nconst A: &str = \"pub fn purge() {}\";",
    );
    // Prefixes of the rule are fine to define, in any of the three.
    assert_legal(
        &files,
        "crates/wb-store/src/audit.rs",
        "pub(crate) async fn insert_audit_extra() {}\npub const fn get_x() {}",
    );
    // The pure functions are listed: a second, unlisted pure function is named.
    assert_named(
        &files,
        "crates/wb-store/src/audit.rs",
        "pub fn hash_row() {}",
        1,
        "`hash_row` has no writer prefix",
    );
    assert_named(
        &files,
        "crates/wb-store/src/auth.rs",
        "pub fn canonical_json() {}",
        1,
        "`canonical_json` has no writer prefix",
    );
}

#[test]
fn ci03_a_new_store_module_is_classified_from_lib_rs() {
    let files = live();
    let lib = "crates/wb-store/src/lib.rs";
    // `pub mod reports;` in lib.rs: its file is read, in the flat form and in the folder form.
    for (file, other) in [
        ("crates/wb-store/src/reports.rs", None),
        ("crates/wb-store/src/reports/mod.rs", None),
        (
            "crates/wb-store/src/reports/runs.rs",
            Some(("crates/wb-store/src/reports/mod.rs", "pub mod runs;")),
        ),
    ] {
        let mut mutated = with_text(&files, lib, "pub mod reports;");
        if let Some((f, t)) = other {
            mutated = with_text(&mutated, f, t);
        }
        mutated = with_text(&mutated, file, "pub async fn run_all() {}");
        let new = added(&files, &mutated);
        assert!(
            new.iter().any(|v| v.starts_with(&format!("{file}:1:"))
                && v.contains("`run_all` has no writer prefix")),
            "{file}: {new:?}"
        );
    }
    // A module that is listed and has no file is named, not skipped.
    let new = added(&files, &with_text(&files, lib, "pub mod ghost;"));
    assert!(
        new.iter().any(|v| v.contains("ghost.rs:1: file not found")),
        "{new:?}"
    );
    // A writer of the new module has no allowed caller; the same module, not listed, is no business.
    let with_mod = with_text(&files, lib, "pub mod reports;");
    let with_mod = with_text(
        &with_mod,
        "crates/wb-store/src/reports.rs",
        "pub async fn update_run() {}",
    );
    let new = added(
        &with_mod,
        &with_text(
            &with_mod,
            "crates/wb-server/src/projects.rs",
            "fn f() { wb_store::reports::update_run(); wb_store::reports::purge_run(); }",
        ),
    );
    assert!(
        new.iter().any(|v| v.contains("no module may call it")),
        "{new:?}"
    );
    assert!(
        new.iter().any(|v| v.contains("no writer or reader prefix")),
        "{new:?}"
    );
    // Only a `pub mod name;` line lists a module: a comment or a private `mod` does not.
    let ok = with_text(&files, lib, "// pub mod ghost;\nmod ghost2;");
    assert_eq!(added(&files, &ok), Vec::<String>::new());
}

#[test]
fn ci03_a_root_re_export_of_a_writer_is_named_and_the_root_items_are_the_real_ones() {
    let files = live();
    let lib = "crates/wb-store/src/lib.rs";
    for text in [
        "pub use auth::insert_user;",
        "pub use auth::{UserRow, insert_user as add_user};",
        "pub use crate::projects::*;",
        "pub use self::projects::insert_project;",
        "pub(crate) use projects::{ScopeRef};",
        "pub use ::auth::get_user;",
    ] {
        assert_all(&files, lib, text, &[(1, "`pub use` of")]);
    }
    // Other modules' items may be re-exported, and a private `use` is private.
    assert_legal(
        &files,
        lib,
        "pub use db::{Db, StoreError};\npub use audit::NewAudit;\nuse auth::UserRow;",
    );
    // From another file of the store, except the module's own file.
    assert_all(
        &files,
        "crates/wb-store/src/audit.rs",
        "pub use crate::auth::insert_user;",
        &[(1, "`pub use` of")],
    );
    assert_legal(
        &files,
        "crates/wb-store/src/auth.rs",
        "pub use self::inner::insert_x;",
    );
    // The caller of a re-exported writer: a lowercase root item that is no module and not listed.
    assert_named(
        &files,
        "crates/wb-daemon/src/main.rs",
        "fn f() { wb_store::insert_user(); }",
        1,
        "wb_store::insert_user is a root item",
    );
    assert_legal(
        &files,
        "crates/wb-server/src/main.rs",
        "fn f() { wb_store::migrate(); wb_store::embedded(); wb_store::migrate_with(); let _ = wb_store::Db::connect; wb_store::db::begin(); }",
    );
    // ROOT_ITEMS is what lib.rs re-exports in lowercase today, and nothing else.
    let (_, text) = files.iter().find(|(p, _)| p == lib).expect("lib.rs");
    let toks = tokens(&mask(text, false));
    let mut leaves: Vec<String> = use_items(&toks)
        .into_iter()
        .filter(|(_, public, _)| *public)
        .flat_map(|(_, _, found)| found)
        .filter_map(|p| p.last().cloned())
        .filter(|n| lower(n))
        .collect();
    leaves.sort();
    leaves.dedup();
    assert_eq!(
        leaves, ROOT_ITEMS,
        "ROOT_ITEMS is the lowercase `pub use` of lib.rs"
    );
}

#[test]
fn ci03_associated_functions_are_classified_like_functions() {
    let files = live();
    // No prefix of the rule: named from every file, the allowed callers included.
    for path in [
        "crates/wb-server/src/api/auth/users.rs",
        PROJECTS_CALLER,
        "crates/wb-server/src/api/tenancy.rs",
        "crates/wb-daemon/src/main.rs",
    ] {
        assert_named(
            &files,
            path,
            "fn f() { wb_store::auth::UserRow::insert(); }",
            1,
            "wb_store::auth::UserRow::insert has no writer or reader prefix",
        );
        assert_named(
            &files,
            path,
            "fn f() { wb_store::projects::MembershipRow::apply(); }",
            1,
            "wb_store::projects::MembershipRow::apply has no writer or reader prefix",
        );
    }
    // A writer prefix: only from its allowed caller.
    assert_named(
        &files,
        "crates/wb-server/src/api/tenancy.rs",
        "fn f() { wb_store::auth::UserRow::insert_row(); }",
        1,
        "writer wb_store::auth::UserRow::insert_row",
    );
    assert_legal(
        &files,
        "crates/wb-server/src/api/auth/users.rs",
        "fn f() { wb_store::auth::UserRow::insert_row(); }",
    );
    // Readers, the pure functions, variants, and the infrastructure types are free.
    assert_legal(
        &files,
        "crates/wb-server/src/api/tenancy.rs",
        "fn f() { wb_store::auth::UserRow::get_by_x(); wb_store::projects::ScopeChain::for_test(); wb_store::audit::canonical_json(); let _ = wb_store::projects::ScopeRef::Organization(x); wb_store::db::Db::connect(); wb_store::migrate::MigrateReport::new(); }",
    );
    // An unlisted function of `audit` (a store module listed by lib.rs) is named.
    assert_named(
        &files,
        "crates/wb-server/src/api/ops.rs",
        "fn f() { wb_store::audit::purge_audit(); }",
        1,
        "no writer or reader prefix",
    );
}

#[test]
fn ci03_a_path_built_by_a_macro_is_named() {
    let files = live();
    for (text, line) in [
        (
            "macro_rules! call {\n    ($f:ident) => { wb_store::auth::$f() };\n}",
            2,
        ),
        (
            "macro_rules! call { ($f:ident) => { wb_store::projects::$f() }; }",
            1,
        ),
        (
            "macro_rules! call { ($m:ident) => { wb_store::$m::insert_user() }; }",
            1,
        ),
        (
            "macro_rules! call {\n    ($f:ident) => {\n        wb_store\n            :: auth\n            :: $f()\n    };\n}",
            3,
        ),
    ] {
        for path in [
            "crates/wb-server/src/api/auth/users.rs", // even the allowed caller
            "crates/wb-server/src/api/tenancy.rs",
            "crates/wb-daemon/src/main.rs",
        ] {
            assert_all(&files, path, text, &[(line, "built by a macro")]);
        }
    }
    // Infrastructure modules and the store's own `$crate` are not this rule's business.
    assert_legal(
        &files,
        "crates/wb-server/src/api/ops.rs",
        "macro_rules! m { ($f:ident) => { wb_store::db::$f() }; }",
    );
    assert_legal(
        &files,
        "crates/wb-server/src/api/ops.rs",
        "macro_rules! m { ($f:ident) => { $crate::auth::$f() }; }",
    );
}

#[test]
fn ci03_extern_crate_and_raw_identifiers_do_not_hide_the_store() {
    let files = live();
    for path in [
        "crates/wb-server/src/api/tenancy.rs",
        "crates/wb-server/tests/x.rs",
        "crates/wb-daemon/src/main.rs",
        "crates/wb-acceptance/tests/x.rs",
    ] {
        assert_all(
            &files,
            path,
            "extern crate wb_store as store;",
            &[(1, "`extern crate wb_store`")],
        );
    }
    assert_legal(
        &files,
        "crates/wb-store/tests/x.rs",
        "extern crate wb_store as store;",
    );
    assert_legal(
        &files,
        "crates/wb-daemon/src/main.rs",
        "extern crate alloc;",
    );
    // `r#auth` is `auth`.
    assert_named(
        &files,
        "crates/wb-server/src/api/tenancy.rs",
        "fn f() { wb_store::r#auth::r#insert_user(); }",
        1,
        "wb_store::auth::insert_user",
    );
    assert_named(
        &files,
        "crates/wb-daemon/src/main.rs",
        "use wb_store::r#projects;",
        1,
        "wb_store::projects",
    );
}

// ---- WB-008 part A (A-03): the node tables, T-13 -----------------------------------------------

const NODES_FILE: &str = "crates/wb-store/src/nodes.rs";
const EVENTS_FILE: &str = "crates/wb-store/src/events.rs";
const NODE_MODULES: [&str; 2] = ["nodes", "events"];
const NODE_CALLER_MSG: &str = "named outside its module (crates/wb-server/src/node_gateway/)";

#[test]
fn ci03_wb008_the_scan_sees_the_writers_of_nodes_and_events() {
    let files = live();
    for file in [NODES_FILE, EVENTS_FILE] {
        assert!(
            !writers_of(&files, file).is_empty(),
            "{file} has no writer: the scan would pass without proof"
        );
    }
}

#[test]
fn ci03_wb008_node_and_event_writers_called_outside_the_gateway_are_named() {
    let files = live();
    for module in NODE_MODULES {
        for name in [
            "insert_x", "update_x", "upsert_x", "delete_x", "set_x", "lock_x",
        ] {
            for path in [
                "crates/wb-server/src/api/nodes.rs", // the handlers: no SQL
                "crates/wb-server/src/api/serve.rs",
                "crates/wb-server/src/api/auth/users.rs",
                "crates/wb-server/src/projects.rs",
                "crates/wb-server/src/main.rs",
                "crates/wb-server/src/node_gateway.rs", // a file next to the folder
                "crates/wb-server/src/api/node_gateway/x.rs", // a folder of the same name elsewhere
                "crates/wb-server/src/node_gateway_x/y.rs", // same prefix, other folder
                "crates/wb-server/tests/x.rs",
                "crates/wb-daemon/src/main.rs",
                "crates/wb-acceptance/tests/x.rs",
            ] {
                assert_named(
                    &files,
                    path,
                    &format!("fn f() {{ wb_store::{module}::{name}(); }}"),
                    1,
                    &format!("writer wb_store::{module}::{name} {NODE_CALLER_MSG}"),
                );
            }
            for path in [
                "crates/wb-server/src/node_gateway/mod.rs",
                "crates/wb-server/src/node_gateway/enroll.rs",
                "crates/wb-server/src/node_gateway/ingest.rs",
                "crates/wb-server/src/node_gateway/new_file.rs",
                "crates/wb-server/src/node_gateway/sub/deep.rs",
            ] {
                assert_legal(
                    &files,
                    path,
                    &format!("fn f() {{ wb_store::{module}::{name}(); }}"),
                );
            }
        }
    }
    // One file of the gateway may write both groups in one transaction; the readers are free.
    assert_legal(
        &files,
        "crates/wb-server/src/node_gateway/session.rs",
        "fn f() { wb_store::nodes::update_x(); wb_store::events::insert_y(); }",
    );
    assert_legal(
        &files,
        "crates/wb-server/src/api/nodes.rs",
        "fn f() { wb_store::nodes::get_node(); wb_store::nodes::list_nodes(); wb_store::events::count_x(); wb_store::events::latest_x(); }",
    );
    // The gateway is no caller of the other groups: it holds no leave to write accounts or tenancy.
    assert_named(
        &files,
        "crates/wb-server/src/node_gateway/enroll.rs",
        "fn f() { wb_store::auth::insert_user(); }",
        1,
        "wb_store::auth::insert_user",
    );
    assert_named(
        &files,
        "crates/wb-server/src/node_gateway/enroll.rs",
        "fn f() { wb_store::projects::insert_project(); }",
        1,
        "wb_store::projects::insert_project",
    );
    // A multi-line path is still one path.
    assert_named(
        &files,
        "crates/wb-server/src/api/nodes.rs",
        "fn f() {\n    wb_store\n        ::nodes\n        ::insert_x(\n    );\n}",
        2,
        "insert_x",
    );
}

#[test]
fn ci03_wb008_a_node_module_function_with_no_prefix_is_named() {
    let files = live();
    for file in [NODES_FILE, EVENTS_FILE] {
        for form in [
            "pub async fn purge() {}",
            "pub(crate) fn purge() {}",
            "impl T {\n    pub async fn purge() {}\n}",
        ] {
            assert_named(
                &files,
                file,
                form,
                if form.starts_with("impl") { 2 } else { 1 },
                "`purge` has no writer prefix",
            );
        }
        // Prefixes of the rule are fine to define; private functions are no business.
        assert_legal(
            &files,
            file,
            "pub async fn revoke_x() {}\npub async fn get_x() {}\nfn purge() {}",
        );
    }
    // The call, even from the gateway, even for a reader-looking name that is not a reader.
    for module in NODE_MODULES {
        assert_named(
            &files,
            "crates/wb-server/src/node_gateway/enroll.rs",
            &format!("fn f() {{ wb_store::{module}::purge(); }}"),
            1,
            "no writer or reader prefix",
        );
    }
}

#[test]
fn ci03_wb008_use_of_the_node_modules_in_the_server_is_named() {
    let files = live();
    let writer = |file| {
        writers_of(&files, file)
            .into_iter()
            .next()
            .expect("a writer")
    };
    for (text, shown) in [
        ("use wb_store::nodes;", "wb_store::nodes"),
        ("use wb_store::events;", "wb_store::events"),
        ("use wb_store::nodes::NodeRow;", "wb_store::nodes::NodeRow"),
        ("use wb_store::{Db, events};", "wb_store::events"),
        (
            "use wb_store::{\n    Db,\n    nodes as n,\n};",
            "wb_store::nodes",
        ),
        (
            "pub use wb_store::events::EventRow;",
            "wb_store::events::EventRow",
        ),
    ] {
        // The allowed caller names the full path too, like `api/auth/` does.
        for path in [
            "crates/wb-server/src/api/nodes.rs",
            "crates/wb-server/src/node_gateway/enroll.rs",
            "crates/wb-server/src/main.rs",
            "crates/wb-daemon/src/main.rs",
        ] {
            assert_named(&files, path, text, 1, shown);
        }
    }
    // A short-name call is named whatever brought it in, the gateway included.
    for (module, file) in [("nodes", NODES_FILE), ("events", EVENTS_FILE)] {
        let w = writer(file);
        for path in [
            "crates/wb-server/src/api/nodes.rs",
            "crates/wb-server/src/node_gateway/enroll.rs",
        ] {
            assert_exactly(
                &files,
                path,
                &format!("use super::{module};\nfn f() {{ {module}::{w}(); }}"),
                &[(2, &format!("{module}::{w}"))],
            );
        }
    }
    // Legal: the type paths and the readers.
    assert_legal(
        &files,
        "crates/wb-server/src/api/nodes.rs",
        "type X = wb_store::nodes::NodeRow;\ntype Y = wb_store::events::EventRow;",
    );
}

#[test]
fn ci03_wb008_the_store_modules_of_the_node_tables_call_no_other_writer() {
    let files = live();
    // The caller of both is the gateway, which holds the transaction: no module of the store
    // writes through another, so the single writer of a table stays one function of one module.
    assert_named(
        &files,
        NODES_FILE,
        "fn f() { crate::events::insert_x(); }",
        1,
        "wb-store writer events::insert_x",
    );
    assert_named(
        &files,
        EVENTS_FILE,
        "fn f() { super::nodes::update_x(); }",
        1,
        "wb-store writer nodes::update_x",
    );
    assert_named(
        &files,
        NODES_FILE,
        "fn f() { crate::auth::insert_user(); }",
        1,
        "wb-store writer auth::insert_user",
    );
    assert_named(
        &files,
        "crates/wb-store/src/projects.rs",
        "fn f() { crate::nodes::insert_x(); }",
        1,
        "wb-store writer nodes::insert_x",
    );
    assert_named(
        &files,
        "crates/wb-store/src/audit.rs",
        "fn f() { crate::events::insert_x(); }",
        1,
        "wb-store writer events::insert_x",
    );
    // Its own module and the readers of the other one are fine.
    assert_legal(
        &files,
        NODES_FILE,
        "fn f() { crate::nodes::insert_x(); crate::events::latest_x(); crate::audit::append(); }",
    );
    // No root re-export of a node writer.
    for text in ["pub use nodes::insert_x;", "pub use crate::events::*;"] {
        assert_all(
            &files,
            "crates/wb-store/src/lib.rs",
            text,
            &[(1, "`pub use` of")],
        );
    }
}
