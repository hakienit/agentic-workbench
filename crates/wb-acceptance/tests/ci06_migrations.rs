//! CI-06 (c): no down migration (WB-003 Q-05; criterion 3C-05; docs/p0/07 section 7, 10 section 6).
//!
//! RULE TABLE. `crates/wb-store/migrations/` holds forward files named `NNNN_<slug>.sql` (four digits,
//! lowercase slug of letters, digits and `_`), one number per file. Nothing else is there: no
//! subdirectory, no other extension. A file name with a down word (`down`, `undo`, `revert`,
//! `rollback`, `reverse`, `rewind`) is a down migration, and so is a file whose SQL has a comment line
//! that only says "down" (for example `-- +migrate Down`, `-- migrate:down`, `-- Down`). An edit to
//! the constants below needs architect review.
//!
//! `check` is a pure function over the entries of the directory: (name, directory?, text). The live
//! test reads the real directory. The mutation tests add one entry in memory: no scratch file is
//! written under `crates/`.
//!
//! The other parts of CI-06 (a, b, e, f, g) are tests of `wb-store` and `wb-acceptance` that need
//! Postgres (`crates/wb-store/tests/migration.rs`, `a_startup.rs`).

use std::collections::BTreeMap;
use std::path::Path;

const DOWN_WORDS: [&str; 6] = ["down", "undo", "revert", "rollback", "reverse", "rewind"];

struct Entry {
    name: String,
    is_dir: bool,
    text: String,
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

fn valid_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".sql") else {
        return false;
    };
    let Some((number, slug)) = stem.split_once('_') else {
        return false;
    };
    number.len() == 4
        && number.chars().all(|c| c.is_ascii_digit())
        && !slug.is_empty()
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Violations as `<file>:<line>: rule` (line 0 for a file name). Empty = pass.
fn check(entries: &[Entry]) -> Vec<String> {
    let mut out = Vec::new();
    let mut numbers: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for e in entries {
        let name = e.name.as_str();
        if e.is_dir {
            out.push(format!(
                "{name}:0: a directory in the migrations folder (a down/ folder?)"
            ));
            continue;
        }
        if words(name).iter().any(|w| DOWN_WORDS.contains(&w.as_str())) {
            out.push(format!("{name}:0: down migration: the name has a down word; migrations only go forward (07 section 7)"));
        } else if !valid_name(name) {
            out.push(format!(
                "{name}:0: name is not NNNN_<slug>.sql (4 digits, lowercase slug)"
            ));
        }
        if let Some(n) = name
            .get(..4)
            .filter(|n| n.chars().all(|c| c.is_ascii_digit()))
        {
            numbers.entry(n).or_default().push(name);
        }
        for (i, line) in e.text.lines().enumerate() {
            let Some(comment) = line.trim_start().strip_prefix("--") else {
                continue;
            };
            let w = words(comment);
            if w.len() <= 3 && w.iter().any(|x| x == "down") {
                out.push(format!(
                    "{name}:{}: down migration marker in a comment",
                    i + 1
                ));
            }
        }
    }
    for (n, names) in numbers.iter().filter(|(_, v)| v.len() > 1) {
        out.push(format!(
            "{}:0: number {n} is used by {} files: {names:?}",
            names[1],
            names.len()
        ));
    }
    if !entries.iter().any(|e| !e.is_dir && valid_name(&e.name)) {
        out.push(
            "migrations:0: no migration file found: the check would pass without proof".to_string(),
        );
    }
    out
}

fn live() -> Vec<Entry> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../wb-store/migrations");
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|e| e.expect("entry").path())
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|p| Entry {
            name: p.file_name().unwrap().to_string_lossy().into_owned(),
            is_dir: p.is_dir(),
            text: if p.is_dir() {
                String::new()
            } else {
                std::fs::read_to_string(p).unwrap_or_default()
            },
        })
        .collect()
}

fn with(mut entries: Vec<Entry>, name: &str, is_dir: bool, text: &str) -> Vec<Entry> {
    entries.push(Entry {
        name: name.to_string(),
        is_dir,
        text: text.to_string(),
    });
    entries
}

fn violations_of(entries: Vec<Entry>) -> Vec<String> {
    check(&entries)
}

// ---- 3C-05 ----------------------------------------------------------------------------------

#[test]
fn ci06_t3c05_unmodified_migrations_have_no_violation() {
    let entries = live();
    assert!(entries.iter().any(|e| e.name == "0001_baseline.sql"));
    let v = check(&entries);
    assert!(v.is_empty(), "CI-06 (c) violations:\n{}", v.join("\n"));
}

#[test]
fn ci06_t3c05_a_down_migration_file_is_named() {
    for name in [
        "0002_add_x.down.sql",
        "0001_baseline.down.sql",
        "0002_down.sql",
        "0002_undo_baseline.sql",
        "0002_revert_x.sql",
        "0002_rollback.sql",
        "0002_x_reverse.sql",
        "0002-x-down.sql",
        "0002_X_DOWN.sql",
        "down.sql",
        "0001_baseline_down.sql",
    ] {
        let v = violations_of(with(live(), name, false, "SELECT 1;\n"));
        assert!(
            v.iter()
                .any(|m| m.starts_with(&format!("{name}:")) && m.contains("down")),
            "{name}: not named in {v:?}"
        );
    }
}

#[test]
fn ci06_t3c05_a_down_marker_in_a_file_is_named_with_its_line() {
    for marker in [
        "-- +migrate Down",
        "-- migrate:down",
        "--Down",
        "  -- DOWN",
        "-- +goose Down",
    ] {
        let v = violations_of(with(
            live(),
            "0002_add_x.sql",
            false,
            &format!("CREATE TABLE x (id int);\n{marker}\nDROP TABLE x;\n"),
        ));
        assert!(
            v.iter()
                .any(|m| m.starts_with("0002_add_x.sql:2:") && m.contains("marker")),
            "{marker}: {v:?}"
        );
    }
    // A comment that only mentions the word in a sentence is not a marker.
    let v = violations_of(with(
        live(),
        "0002_add_x.sql",
        false,
        "-- the lock is taken down the table list in order, to avoid a deadlock\nSELECT 1;\n",
    ));
    assert_eq!(v, Vec::<String>::new());
}

#[test]
fn ci06_t3c05_other_shapes_are_named() {
    // A folder, a file that is no migration, a duplicate number, a name that breaks the pattern.
    let v = violations_of(with(live(), "down", true, ""));
    assert!(
        v.iter()
            .any(|m| m.starts_with("down:0:") && m.contains("directory")),
        "{v:?}"
    );
    for name in [
        "0002_x.txt",
        "0002_x.sql.bak",
        "02_x.sql",
        "0002.sql",
        "0002_X.sql",
        "0002_x y.sql",
        "README.md",
    ] {
        let v = violations_of(with(live(), name, false, ""));
        assert!(
            v.iter()
                .any(|m| m.starts_with(&format!("{name}:0:")) && m.contains("NNNN_<slug>.sql")),
            "{name}: {v:?}"
        );
    }
    let v = violations_of(with(live(), "0001_second.sql", false, "SELECT 1;\n"));
    assert!(
        v.iter()
            .any(|m| m.contains("number 0001 is used by 2 files")),
        "{v:?}"
    );
    // A forward file with a fresh number is legal.
    assert_eq!(
        violations_of(with(
            live(),
            "0002_add_index.sql",
            false,
            "CREATE INDEX i ON t (a);\n"
        )),
        Vec::<String>::new()
    );
}

#[test]
fn ci06_t3c05_an_empty_directory_fails_closed() {
    let v = check(&[]);
    assert_eq!(v.len(), 1, "{v:?}");
    assert!(v[0].contains("no migration file found"));
}
