//! CI-06 (c): no down migration (WB-003 Q-05; criterion 3C-05; docs/p0/07 section 7, 10 section 6).
//!
//! RULE TABLE. `crates/wb-store/migrations/` holds forward files named `NNNN_<slug>.sql` (four digits,
//! lowercase slug of letters, digits and `_`), one number per file. Nothing else is there: no
//! subdirectory, no other extension (`.DS_Store`, a file of macOS, is ignored by its exact name). A
//! file name whose FIRST or LAST slug word is a down word (`down`, `undo`, `revert`, `rollback`,
//! `reverse`, `rewind`; whole words, any case) is a down migration, and so is a file whose SQL has a
//! comment line that only says "down" (for example `-- +migrate Down`, `-- migrate:down`,
//! `-- Down`). EM decision (WB-003 part C review): the match is on whole words at the two ends of
//! the slug only, so `0002_shut_down_log.sql` (a middle word) and `0002_downtown.sql` (not the
//! word) are forward names, while `0002_cool_down.sql` (last word) and `0003_reverse_index.sql`
//! (first word) are refused, as before. The slug words are the words of the name without the
//! four-digit number: `0002_add_x.down.sql` has the words `add`, `x`, `down`, `sql`, so its last
//! word before the extension is `down`. An unreadable file fails the test. An edit to the constants
//! below needs architect review.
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

#[derive(Debug)]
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

/// The words of the slug of a migration name: the words of the name without the extension
/// (`.sql`) and without the leading number. `0002_add_x.down.sql` gives `add`, `x`, `down`.
fn slug_words(name: &str) -> Vec<String> {
    let stem = name.strip_suffix(".sql").unwrap_or(name);
    let mut w = words(stem);
    if w.first()
        .is_some_and(|n| n.len() == 4 && n.chars().all(|c| c.is_ascii_digit()))
    {
        w.remove(0);
    }
    w
}

/// A down word as the first or last word of the slug.
fn has_down_word(name: &str) -> bool {
    let w = slug_words(name);
    [w.first(), w.last()]
        .into_iter()
        .flatten()
        .any(|x| DOWN_WORDS.contains(&x.as_str()))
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
        if has_down_word(name) {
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
    read_entries(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../wb-store/migrations"))
}

/// The entries of `dir`, sorted. `.DS_Store` (exact name) is skipped. A file that cannot be read
/// (not UTF-8, no permission) panics: a file the check cannot read must never count as clean.
fn read_entries(dir: &Path) -> Vec<Entry> {
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|e| e.expect("entry").path())
        .filter(|p| p.file_name().is_none_or(|n| n != ".DS_Store"))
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
                std::fs::read_to_string(p)
                    .unwrap_or_else(|e| panic!("cannot read {}: {e}", p.display()))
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
        "0003_reverse_index.sql", // a first word is refused as before
        "0002_cool_down.sql",     // a last word is refused: `cool down` is not a forward name
        "0002_rewind_x.sql",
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
fn ci06_t3c05_a_down_word_inside_the_slug_or_part_of_a_longer_word_is_a_forward_name() {
    // EM decision: whole words at the first or last place of the slug only. A middle word is
    // legal; so is a longer word that only starts or ends like a down word.
    for name in [
        "0002_shut_down_log.sql",
        "0002_a_reverse_b.sql",
        "0002_add_undo_log_table.sql",
        "0002_downtown_index.sql",
        "0002_undone_cleanup.sql",
        "0002_add_rollbacks.sql",
        "0002_countdown.sql",
        "0002_reversed_index.sql",
    ] {
        let v = violations_of(with(live(), name, false, "SELECT 1;\n"));
        assert_eq!(v, Vec::<String>::new(), "{name}");
    }
    // The ends of the slug, with the separators a name may carry.
    for (name, down) in [
        ("0002_down_x.sql", true),
        ("0002_x_down.sql", true),
        ("0002_x_Down.sql", true),
        ("0002_x.down.sql", true),
        ("0002_x_down_y.sql", false),
    ] {
        let v = violations_of(with(live(), name, false, "SELECT 1;\n"));
        assert_eq!(
            v.iter().any(|m| m.contains("down migration")),
            down,
            "{name}: {v:?}"
        );
    }
}

#[test]
fn ci06_t3c05_a_file_the_check_cannot_read_fails_the_test_and_ds_store_is_ignored() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ci06/read");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("0001_a.sql"), "SELECT 1;\n").unwrap();
    // macOS writes this binary file; it is no migration and no entry.
    std::fs::write(dir.join(".DS_Store"), [0u8, 0, 0, 1, 0xff, 0xfe]).unwrap();
    let names: Vec<String> = read_entries(&dir).into_iter().map(|e| e.name).collect();
    assert_eq!(names, ["0001_a.sql"]);
    assert_eq!(check(&read_entries(&dir)), Vec::<String>::new());
    // Only the exact name: a near name is an entry, and it is not a migration.
    std::fs::write(dir.join(".DS_Store.bak"), "x").unwrap();
    std::fs::write(dir.join(".DS_Store2"), "x").unwrap();
    let v = check(&read_entries(&dir));
    for name in [".DS_Store.bak", ".DS_Store2"] {
        assert!(
            v.iter().any(|m| m.starts_with(&format!("{name}:0:"))),
            "{name}: {v:?}"
        );
    }
    // A migration that is not UTF-8 is not read as empty text (no down marker could be seen in it).
    std::fs::remove_file(dir.join(".DS_Store.bak")).unwrap();
    std::fs::remove_file(dir.join(".DS_Store2")).unwrap();
    std::fs::write(dir.join("0002_b.sql"), [0xffu8, 0xfe, b'\n']).unwrap();
    let panicked = std::panic::catch_unwind(|| read_entries(&dir));
    let why = panicked.expect_err("an unreadable file must panic");
    let why = why.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(
        why.contains("cannot read") && why.contains("0002_b.sql"),
        "{why}"
    );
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
        "0002_x.down.sql.bak", // refused as a shape: the extension is not `.sql`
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
