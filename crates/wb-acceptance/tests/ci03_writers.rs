//! CI-03: single writer per table group, by source text (WB-003 Q-05; criterion 3C-02; docs/p0/07
//! section 4, docs/specs/WB-003-tasks.md 2.5 naming rule).
//!
//! RULE TABLE. An edit to the constants below needs architect review.
//!
//! - A `wb-store` function that writes starts with `insert_`, `update_`, `upsert_`, `delete_`,
//!   `revoke_`, `set_`, `touch_` or `lock_`. A reader starts with `get_`, `list_`, `count_`,
//!   `latest_` or is `scope_chain`, `schema_status`, `append`. Every top-level `pub fn` of
//!   `wb-store/src/auth.rs` and `projects.rs` must be one of the two: a function with another prefix
//!   is named, so a new writer cannot hide behind a new prefix.
//! - `wb_store::auth::<writer>` is named only under `crates/wb-server/src/api/auth/`.
//! - `wb_store::projects::<writer>` (tenancy tables; includes `lock_organization`,
//!   `lock_user_for_update`, `lock_user_key_share`) only in `crates/wb-server/src/projects.rs`.
//! - Any other module of `wb_store` (but `db`, `migrate`, `failpoint`) has no allowed caller of a
//!   writer. `audit::append` may be called from anywhere (it is a reader name by rule).
//! - `use wb_store::auth`, `use wb_store::projects`, an item of them, a group that holds them, a glob
//!   `use wb_store::*` and a rename `use wb_store as x` are forbidden anywhere in `crates/wb-server/`,
//!   so the text rule above sees every call.
//! - Inside `wb-store`, `projects.rs` never calls a writer of `auth.rs` and the other way round.
//!
//! The rule applies to every `.rs` file under `crates/` outside `crates/wb-store/` (its own tests
//! call its writers). A writer is any path `wb_store::<module>::<name>`, called or not (passing the
//! function as a value is a call site too). `check` is a pure function over (repo-relative path,
//! text) pairs; mutations are made in memory.

mod ci_scan;

use ci_scan::{Tok, mask, paths, repo_root, rust_files, tokens};

const WRITER_PREFIXES: [&str; 8] = [
    "insert_", "update_", "upsert_", "delete_", "revoke_", "set_", "touch_", "lock_",
];
const READER_PREFIXES: [&str; 4] = ["get_", "list_", "count_", "latest_"];
const READER_NAMES: [&str; 3] = ["scope_chain", "schema_status", "append"];

/// Modules of `wb-store` that write no table: any name is fine.
const INFRA_MODULES: [&str; 3] = ["db", "migrate", "failpoint"];
/// Modules whose every function is classified.
const CLASSIFIED: [(&str, &str); 2] = [
    ("auth", "crates/wb-store/src/auth.rs"),
    ("projects", "crates/wb-store/src/projects.rs"),
];
const AUTH_CALLERS: &str = "crates/wb-server/src/api/auth/";
const PROJECTS_CALLER: &str = "crates/wb-server/src/projects.rs";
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

/// `wb_store::<module>` writers may be named from `path` only if this says so.
fn may_write(module: &str, path: &str) -> bool {
    match module {
        "auth" => path.starts_with(AUTH_CALLERS),
        "projects" => path == PROJECTS_CALLER,
        _ => false,
    }
}

/// Names of the top-level `pub fn` of a file, with their lines.
fn top_level_fns(text: &str) -> Vec<(usize, String)> {
    mask(text, false)
        .lines()
        .enumerate()
        .filter_map(|(i, l)| {
            let rest = [
                "pub fn ",
                "pub async fn ",
                "pub(crate) fn ",
                "pub(crate) async fn ",
            ]
            .iter()
            .find_map(|p| l.strip_prefix(p))?;
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            Some((i + 1, name))
        })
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

/// Violations as `path:line: rule`. Empty = pass.
fn check(files: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();

    // 1. Every function of the two classified modules is a writer or a reader; at least one writer.
    for (module, file) in CLASSIFIED {
        let Some((_, text)) = files.iter().find(|(p, _)| p == file) else {
            out.push(format!(
                "{file}:1: file not found: cannot classify the writers of `{module}`"
            ));
            continue;
        };
        let fns = top_level_fns(text);
        let mut writers = 0;
        for (line, name) in &fns {
            match classify(name) {
                Kind::Writer => writers += 1,
                Kind::Reader => {}
                Kind::Unknown => out.push(format!(
                    "{file}:{line}: `{name}` has no writer prefix and is no listed reader: name it with a writer prefix (insert_, update_, upsert_, delete_, revoke_, set_, touch_, lock_) or a reader prefix (get_, list_, count_, latest_)"
                )),
            }
        }
        if writers == 0 {
            out.push(format!(
                "{file}:1: no writer found: the scan would pass without proof"
            ));
        }
    }

    for (path, text) in files {
        let toks: Vec<Tok> = tokens(&mask(text, false));
        let in_store = path.starts_with("crates/wb-store/");

        // 2. Every reference to a function of another crate's view of the store.
        if !in_store {
            for (line, segs) in paths(&toks) {
                if segs.len() < 3 || segs[0] != "wb_store" {
                    continue;
                }
                let (module, name) = (segs[1].as_str(), segs[2].as_str());
                if INFRA_MODULES.contains(&module)
                    || !name.starts_with(|c: char| c.is_ascii_lowercase())
                {
                    continue; // infrastructure, or a type, a constant, a variant
                }
                match classify(name) {
                    Kind::Writer if !may_write(module, path) => out.push(format!(
                        "{path}:{line}: writer wb_store::{module}::{name} named outside its module ({})",
                        match module {
                            "auth" => AUTH_CALLERS,
                            "projects" => PROJECTS_CALLER,
                            _ => "no module may call it",
                        }
                    )),
                    Kind::Unknown if CLASSIFIED.iter().any(|(m, _)| *m == module) => out.push(format!(
                        "{path}:{line}: wb_store::{module}::{name} has no writer or reader prefix: CI-03 cannot tell if it writes"
                    )),
                    _ => {}
                }
            }
        }

        // 3. Inside wb-store: no call from the module of one group into the writers of the other.
        if path.starts_with("crates/wb-store/src/") {
            for (line, segs) in paths(&toks) {
                if segs.len() < 3 || !matches!(segs[0].as_str(), "crate" | "super") {
                    continue;
                }
                for (module, file) in CLASSIFIED {
                    if segs[1] == module
                        && path != file
                        && classify(&segs[2]) != Kind::Reader
                        && segs[2].starts_with(|c: char| c.is_ascii_lowercase())
                    {
                        out.push(format!(
                            "{path}:{line}: wb-store writer {module}::{} named from another module",
                            segs[2]
                        ));
                    }
                }
            }
        }

        // 4. No `use` of the writer modules in wb-server.
        if path.starts_with("crates/wb-server/") {
            let words: Vec<&str> = toks.iter().map(|t| t.text.as_str()).collect();
            for (k, w) in words.iter().enumerate() {
                if *w != "use" {
                    continue;
                }
                let end = words[k..]
                    .iter()
                    .position(|x| *x == ";")
                    .map_or(words.len(), |e| k + e);
                let mut i = k + 1;
                let mut found = Vec::new();
                expand(&words[..end], &mut i, Vec::new(), &mut found);
                // One message per `use` item: the first path that breaks the rule.
                let bad = found.iter().find(|p| {
                    p.first().is_some_and(|s| s == "wb_store")
                        && (p.len() == 1 || matches!(p[1].as_str(), "auth" | "projects" | "*"))
                });
                if let Some(p) = bad {
                    out.push(format!(
                        "{path}:{}: `use {}` of wb_store: name the full path at each call (2.5)",
                        toks[k].line,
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

/// A copy of `files` with `text` put before the first line of `path` (a new file when absent), so
/// line `n` of `text` is line `n` of the result.
fn with_text(files: &[(String, String)], path: &str, text: &str) -> Vec<(String, String)> {
    let mut out = files.to_vec();
    match out.iter_mut().find(|(p, _)| p == path) {
        Some((_, t)) => *t = format!("{text}\n{t}"),
        None => out.push((path.to_string(), text.to_string())),
    }
    out
}

/// Violations that `mutated` has and `files` has not. Every rule but the classification looks at
/// one file, so only the changed files and the two classified store files are checked: the whole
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
            .filter(|(p, _)| {
                changed.contains(&p.as_str()) || CLASSIFIED.iter().any(|(_, f)| f == p)
            })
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
    top_level_fns(text)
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
    // The real callers are inside the allowed files, so the guard passes for a reason.
    let hits = |dir: &str, module: &str| {
        files
            .iter()
            .filter(|(p, _)| p.starts_with(dir))
            .any(|(_, t)| t.contains(&format!("wb_store::{module}::")))
    };
    assert!(hits(AUTH_CALLERS, "auth") && hits(PROJECTS_CALLER, "projects"));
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
        "fn f() { wb_store::workflow::update_run(); }",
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
    let v = check(&[]);
    assert_eq!(v.len(), 2, "{v:?}");
    assert!(v.iter().all(|m| m.contains("file not found")), "{v:?}");
    let empty = vec![
        (
            "crates/wb-store/src/auth.rs".to_string(),
            "pub fn get_user() {}".to_string(),
        ),
        (
            "crates/wb-store/src/projects.rs".to_string(),
            "pub fn get_project() {}".to_string(),
        ),
    ];
    let v = check(&empty);
    assert_eq!(v.len(), 2, "{v:?}");
    assert!(v.iter().all(|m| m.contains("no writer found")), "{v:?}");
}
