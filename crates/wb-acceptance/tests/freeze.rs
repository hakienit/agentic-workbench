//! Freeze record checker (WB-001 Q-05; A-41, A-42; contract 2.15).
//!
//! `check_freeze` (A-41) recomputes the hash of each contract of a freeze record and names every
//! contract whose hash differs. `validate_record` (A-42) checks the shape of the record. Both are pure
//! functions on a repository root and a record. The fixture tests run them on a temp-dir repository;
//! the live test runs them on the real `docs/p0/contracts/freeze.json`.
//!
//! The live test is red until the architect writes the record (A-1). While red it prints the hash of
//! each of the six contracts as a JSON array that can be pasted into the record.
//!
//! Hash of a contract (2.15): expand each path to every regular file beneath it, recursively; write each
//! file as its repository-relative path with `/`; sort the files by those paths, bytewise; take the
//! lowercase hex SHA-256 of the concatenation of `<path>\n<lowercase hex SHA-256 of file bytes>\n`.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const PROCEDURE_HEADINGS: [&str; 3] = [
    "## Additive only after G1",
    "## Review by the owning section",
    "## Spike-forced changes",
];

/// The six contracts and their paths, from 2.15. The live test also requires the record to list
/// exactly these paths, so a path cannot be dropped from a contract without this table changing.
const CONTRACT_PATHS: [(&str, &[&str]); 6] = [
    (
        "C1",
        &[
            "proto/workbench/node/v1",
            "crates/wb-proto/tests/baseline/workbench.node.v1.binpb",
        ],
    ),
    (
        "C2",
        &[
            "crates/wb-domain/src/lib.rs",
            "crates/wb-domain/src/ids.rs",
            "crates/wb-domain/src/values.rs",
            "crates/wb-domain/src/entity.rs",
            "crates/wb-domain/src/error.rs",
            "crates/wb-domain/src/command.rs",
            "crates/wb-domain/src/state",
        ],
    ),
    ("C3", &["crates/wb-domain/src/event.rs"]),
    ("C4", &["crates/wb-domain/src/policy.rs"]),
    ("C5", &["crates/wb-server/openapi.json"]),
    ("C6", &["crates/wb-store/migrations/0001_baseline.sql"]),
];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Pushes the repository-relative `/` path of every regular file at or beneath `rel`.
/// Symlinks and other non-regular entries are skipped. A missing path is an error.
fn collect(root: &Path, rel: &str, out: &mut BTreeSet<String>) -> Result<(), String> {
    let meta = fs::symlink_metadata(root.join(rel)).map_err(|e| format!("path `{rel}`: {e}"))?;
    if meta.is_file() {
        out.insert(rel.to_string());
    } else if meta.is_dir() {
        let entries = fs::read_dir(root.join(rel)).map_err(|e| format!("path `{rel}`: {e}"))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("path `{rel}`: {e}"))?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| format!("path `{rel}`: a file name is not UTF-8"))?;
            collect(root, &format!("{rel}/{name}"), out)?;
        }
    }
    Ok(())
}

/// The 2.15 hash of a list of paths. `BTreeSet<String>` orders by the bytes of the path.
fn contract_hash(root: &Path, paths: &[String]) -> Result<String, String> {
    let mut files = BTreeSet::new();
    for p in paths {
        collect(root, p, &mut files)?;
    }
    let mut concat = String::new();
    for f in &files {
        let bytes = fs::read(root.join(f)).map_err(|e| format!("file `{f}`: {e}"))?;
        concat.push_str(&format!("{f}\n{}\n", sha256_hex(&bytes)));
    }
    Ok(sha256_hex(concat.as_bytes()))
}

fn string_list(v: &Value) -> Option<Vec<String>> {
    v.as_array()?
        .iter()
        .map(|x| x.as_str().map(str::to_string))
        .collect()
}

fn entries(record: &Value) -> &[Value] {
    record["contracts"].as_array().map_or(&[], Vec::as_slice)
}

fn label(entry: &Value) -> String {
    let id = entry["id"].as_str().unwrap_or("?");
    match entry["name"].as_str() {
        Some(n) => format!("{id} ({n})"),
        None => id.to_string(),
    }
}

/// A-41. One message per contract whose recorded hash differs from the computed one, or whose files
/// cannot be read. Each message starts with the contract id.
fn check_freeze(repo_root: &Path, record: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if record["contracts"].as_array().is_none() {
        out.push("record has no `contracts` array".to_string());
    }
    for e in entries(record) {
        let Some(paths) = string_list(&e["paths"]) else {
            out.push(format!("{}: `paths` is not a list of strings", label(e)));
            continue;
        };
        match contract_hash(repo_root, &paths) {
            Ok(h) if Some(h.as_str()) == e["sha256"].as_str() => {}
            Ok(h) => out.push(format!(
                "{}: hash differs (record {}, computed {h})",
                label(e),
                e["sha256"].as_str().unwrap_or("<missing>")
            )),
            Err(err) => out.push(format!("{}: cannot compute hash: {err}", label(e))),
        }
    }
    out
}

/// A repository-relative path: no root, no `..`.
fn is_relative_inside(p: &str) -> bool {
    !p.is_empty()
        && Path::new(p)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

/// A-42. Every violation of the record rules of 2.15.
fn validate_record(repo_root: &Path, record: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let list = entries(record);
    if list.len() != 6 {
        out.push(format!(
            "record has {} entries, expected exactly six (C1 to C6)",
            list.len()
        ));
    }
    let mut seen = BTreeSet::new();
    for e in list {
        let id = e["id"].as_str().unwrap_or("");
        if !seen.insert(id.to_string()) {
            out.push(format!("duplicate id `{id}`"));
        }
        if !CONTRACT_PATHS.iter().any(|(c, _)| *c == id) {
            out.push(format!("unknown id `{id}`, expected one of C1 to C6"));
        }
    }
    for (id, _) in CONTRACT_PATHS {
        if !seen.contains(id) {
            out.push(format!("missing id `{id}`"));
        }
    }
    for e in list {
        let l = label(e);
        match string_list(&e["owners"]) {
            Some(o) if !o.is_empty() => {
                for f in o {
                    let ok = f.starts_with("docs/p0/")
                        && is_relative_inside(&f)
                        && repo_root.join(&f).is_file();
                    if !ok {
                        out.push(format!(
                            "{l}: owner file `{f}` does not exist under docs/p0/"
                        ));
                    }
                }
            }
            _ => out.push(format!("{l}: `owners` is empty or not a list of strings")),
        }
        match e["status"].as_str() {
            Some("candidate" | "frozen") => {}
            other => out.push(format!(
                "{l}: status {other:?} is not `candidate` or `frozen`"
            )),
        }
        match string_list(&e["paths"]) {
            Some(p) if !p.is_empty() => {
                for f in p {
                    if !is_relative_inside(&f) || fs::symlink_metadata(repo_root.join(&f)).is_err()
                    {
                        out.push(format!("{l}: path `{f}` does not exist"));
                    }
                }
            }
            _ => out.push(format!("{l}: `paths` is empty or not a list of strings")),
        }
        let sha_ok = e["sha256"].as_str().is_some_and(|s| {
            s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
        if !sha_ok {
            out.push(format!("{l}: sha256 is not 64 lowercase hex characters"));
        }
    }
    match record["procedure"].as_str() {
        Some(p) if is_relative_inside(p) && repo_root.join(p).is_file() => {
            let text = fs::read_to_string(repo_root.join(p)).unwrap_or_default();
            for h in PROCEDURE_HEADINGS {
                if !text.lines().any(|l| l.trim_end() == h) {
                    out.push(format!("procedure file `{p}` has no heading `{h}`"));
                }
            }
        }
        other => out.push(format!("procedure file {other:?} does not exist")),
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Fixture: a temp-dir repository with six fake artifacts and a matching record.
// ---------------------------------------------------------------------------------------------

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "wb-freeze-{}-{}-{tag}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        let f = Fixture { root };
        f.write(
            "docs/p0/contracts/change-procedure.md",
            &procedure_text(None),
        );
        for n in 1..=6 {
            f.write(&format!("docs/p0/0{n}-owner.md"), "owner\n");
        }
        // C1: a directory with a nested file, C2: a file and a directory, C3..C6: one file each.
        f.write("art/c1/a.proto", "message A {}\n");
        f.write("art/c1/sub/b.proto", "message B {}\n");
        f.write("art/c2/lib.rs", "// lib\n");
        f.write("art/c2/state/mod.rs", "// state\n");
        for n in 3..=6 {
            f.write(&format!("art/c{n}.txt"), &format!("contract {n}\n"));
        }
        f
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn record(&self) -> Value {
        let paths: [Vec<&str>; 6] = [
            vec!["art/c1"],
            vec!["art/c2/lib.rs", "art/c2/state"],
            vec!["art/c3.txt"],
            vec!["art/c4.txt"],
            vec!["art/c5.txt"],
            vec!["art/c6.txt"],
        ];
        let contracts: Vec<Value> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let owned: Vec<String> = p.iter().map(|s| s.to_string()).collect();
                json!({
                    "id": format!("C{}", i + 1),
                    "name": format!("contract {}", i + 1),
                    "owners": [format!("docs/p0/0{}-owner.md", i + 1)],
                    "status": "candidate",
                    "paths": p,
                    "sha256": contract_hash(&self.root, &owned).unwrap(),
                })
            })
            .collect();
        json!({ "procedure": "docs/p0/contracts/change-procedure.md", "contracts": contracts })
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// The procedure text, with the heading at index `skip` left out.
fn procedure_text(skip: Option<usize>) -> String {
    let mut s = String::from("# Change procedure\n\n");
    for (i, h) in PROCEDURE_HEADINGS.iter().enumerate() {
        if Some(i) != skip {
            s.push_str(&format!("{h}\n\nText.\n\n"));
        }
    }
    s
}

fn assert_one_mentions(violations: &[String], needle: &str) {
    assert!(
        violations.iter().any(|v| v.contains(needle)),
        "expected a violation mentioning `{needle}`, got {violations:#?}"
    );
}

// ---------------------------------------------------------------------------------------------
// Hash algorithm (2.15)
// ---------------------------------------------------------------------------------------------

#[test]
fn hash_follows_the_2_15_recipe_with_bytewise_path_order() {
    let f = Fixture::new("recipe");
    // `a.txt` sorts before `a/z` bytewise ('.' 0x2e < '/' 0x2f); a component-wise order differs.
    f.write("h/a/z", "zed");
    f.write("h/a.txt", "dot");
    f.write("h/b", "bee");
    let expected = {
        let mut s = String::new();
        for (p, c) in [("h/a.txt", "dot"), ("h/a/z", "zed"), ("h/b", "bee")] {
            s.push_str(&format!("{p}\n{}\n", sha256_hex(c.as_bytes())));
        }
        sha256_hex(s.as_bytes())
    };
    let got = contract_hash(&f.root, &["h".to_string()]).unwrap();
    assert_eq!(got, expected);
    assert_eq!(got.len(), 64);
    // The order of the listed paths and a path listed twice do not change the hash.
    let again = contract_hash(&f.root, &["h/b".into(), "h".into(), "h/a.txt".into()]).unwrap();
    assert_eq!(again, expected);
}

#[test]
fn hash_depends_on_file_path_and_content() {
    let f = Fixture::new("sensitivity");
    let base = contract_hash(&f.root, &["art/c1".to_string()]).unwrap();
    f.write("art/c1/sub/b.proto", "message B2 {}\n");
    let changed = contract_hash(&f.root, &["art/c1".to_string()]).unwrap();
    assert_ne!(base, changed, "content change must change the hash");
    f.write("art/c1/sub/b.proto", "message B {}\n");
    fs::rename(f.root.join("art/c1/sub"), f.root.join("art/c1/sub2")).unwrap();
    let renamed = contract_hash(&f.root, &["art/c1".to_string()]).unwrap();
    assert_ne!(base, renamed, "path change must change the hash");
}

// ---------------------------------------------------------------------------------------------
// A-41: check_freeze
// ---------------------------------------------------------------------------------------------

#[test]
fn a41_matching_record_passes() {
    let f = Fixture::new("a41-ok");
    assert_eq!(check_freeze(&f.root, &f.record()), Vec::<String>::new());
}

#[test]
fn a41_changed_artifact_fails_and_names_it() {
    // (file to change, the one contract that must be named)
    for (file, id) in [
        ("art/c1/sub/b.proto", "C1"),
        ("art/c2/state/mod.rs", "C2"),
        ("art/c3.txt", "C3"),
        ("art/c4.txt", "C4"),
        ("art/c5.txt", "C5"),
        ("art/c6.txt", "C6"),
    ] {
        let f = Fixture::new("a41-change");
        let record = f.record();
        f.write(file, "changed\n");
        let v = check_freeze(&f.root, &record);
        assert_eq!(v.len(), 1, "changing {file}: {v:#?}");
        assert!(
            v[0].starts_with(id),
            "changing {file} must name {id}: {v:#?}"
        );
        assert!(
            v[0].contains(&format!("contract {}", &id[1..])),
            "name of the contract: {v:#?}"
        );
    }
}

#[test]
fn a41_added_file_under_a_listed_directory_fails() {
    let f = Fixture::new("a41-added");
    let record = f.record();
    f.write("art/c1/new.proto", "message N {}\n");
    let v = check_freeze(&f.root, &record);
    assert_eq!(v.len(), 1, "{v:#?}");
    assert!(v[0].starts_with("C1"), "{v:#?}");
}

#[test]
fn a41_deleted_artifact_fails_and_names_it() {
    let f = Fixture::new("a41-deleted");
    let record = f.record();
    fs::remove_file(f.root.join("art/c4.txt")).unwrap();
    let v = check_freeze(&f.root, &record);
    assert_eq!(v.len(), 1, "{v:#?}");
    assert!(v[0].starts_with("C4"), "{v:#?}");
}

#[test]
fn a41_wrong_recorded_hash_fails_and_names_the_contract() {
    let f = Fixture::new("a41-badhash");
    let mut record = f.record();
    record["contracts"][2]["sha256"] = json!("0".repeat(64));
    let v = check_freeze(&f.root, &record);
    assert_eq!(v.len(), 1, "{v:#?}");
    assert!(v[0].starts_with("C3"), "{v:#?}");
}

// ---------------------------------------------------------------------------------------------
// A-42: validate_record
// ---------------------------------------------------------------------------------------------

#[test]
fn a42_valid_record_passes() {
    let f = Fixture::new("a42-ok");
    assert_eq!(validate_record(&f.root, &f.record()), Vec::<String>::new());
}

#[test]
fn a42_frozen_status_is_valid() {
    let f = Fixture::new("a42-frozen");
    let mut record = f.record();
    record["contracts"][0]["status"] = json!("frozen");
    assert_eq!(validate_record(&f.root, &record), Vec::<String>::new());
}

#[test]
fn a42_five_entries_fail() {
    let f = Fixture::new("a42-five");
    let mut record = f.record();
    record["contracts"].as_array_mut().unwrap().pop();
    let v = validate_record(&f.root, &record);
    assert_one_mentions(&v, "5 entries");
    assert_one_mentions(&v, "missing id `C6`");
}

#[test]
fn a42_seven_entries_fail() {
    let f = Fixture::new("a42-seven");
    let mut record = f.record();
    let mut extra = record["contracts"][0].clone();
    extra["id"] = json!("C7");
    record["contracts"].as_array_mut().unwrap().push(extra);
    let v = validate_record(&f.root, &record);
    assert_one_mentions(&v, "7 entries");
    assert_one_mentions(&v, "unknown id `C7`");
}

#[test]
fn a42_duplicate_id_fails() {
    let f = Fixture::new("a42-dup");
    let mut record = f.record();
    record["contracts"][5]["id"] = json!("C5");
    let v = validate_record(&f.root, &record);
    assert_one_mentions(&v, "duplicate id `C5`");
    assert_one_mentions(&v, "missing id `C6`");
}

#[test]
fn a42_bad_status_fails() {
    for bad in [
        json!("draft"),
        json!("Frozen"),
        json!(""),
        json!(1),
        Value::Null,
    ] {
        let f = Fixture::new("a42-status");
        let mut record = f.record();
        record["contracts"][1]["status"] = bad.clone();
        let v = validate_record(&f.root, &record);
        assert_one_mentions(&v, "C2");
        assert_one_mentions(&v, "status");
    }
}

#[test]
fn a42_missing_owner_file_fails() {
    let f = Fixture::new("a42-owner");
    let mut record = f.record();
    record["contracts"][3]["owners"] = json!(["docs/p0/99-does-not-exist.md"]);
    let v = validate_record(&f.root, &record);
    assert_one_mentions(&v, "C4");
    assert_one_mentions(&v, "docs/p0/99-does-not-exist.md");
}

#[test]
fn a42_owner_outside_docs_p0_fails() {
    let f = Fixture::new("a42-owner-outside");
    let mut record = f.record();
    // The file exists, but it is not under docs/p0/.
    record["contracts"][0]["owners"] = json!(["art/c3.txt"]);
    let v = validate_record(&f.root, &record);
    assert_one_mentions(&v, "art/c3.txt");
    let mut record = f.record();
    record["contracts"][0]["owners"] = json!(["docs/p0/../../art/c3.txt"]);
    let v = validate_record(&f.root, &record);
    assert_one_mentions(&v, "owner file");
}

#[test]
fn a42_empty_owners_fail() {
    let f = Fixture::new("a42-owners-empty");
    let mut record = f.record();
    record["contracts"][0]["owners"] = json!([]);
    assert_one_mentions(&validate_record(&f.root, &record), "owners");
    record["contracts"][0]
        .as_object_mut()
        .unwrap()
        .remove("owners");
    assert_one_mentions(&validate_record(&f.root, &record), "owners");
}

#[test]
fn a42_empty_or_missing_paths_fail() {
    let f = Fixture::new("a42-paths");
    let mut record = f.record();
    record["contracts"][2]["paths"] = json!([]);
    assert_one_mentions(&validate_record(&f.root, &record), "paths");
    let mut record = f.record();
    record["contracts"][2]["paths"] = json!(["art/nowhere"]);
    assert_one_mentions(&validate_record(&f.root, &record), "art/nowhere");
}

#[test]
fn a42_bad_sha256_fails() {
    for bad in [
        "a".repeat(63),
        "a".repeat(65),
        "A".repeat(64),
        "g".repeat(64),
        String::new(),
    ] {
        let f = Fixture::new("a42-sha");
        let mut record = f.record();
        record["contracts"][4]["sha256"] = json!(bad);
        let v = validate_record(&f.root, &record);
        assert_one_mentions(&v, "C5");
        assert_one_mentions(&v, "sha256");
    }
}

#[test]
fn a42_missing_procedure_fails() {
    let f = Fixture::new("a42-noproc");
    fs::remove_file(f.root.join("docs/p0/contracts/change-procedure.md")).unwrap();
    assert_one_mentions(&validate_record(&f.root, &f.record()), "procedure");
    let mut record = f.record();
    record.as_object_mut().unwrap().remove("procedure");
    assert_one_mentions(&validate_record(&f.root, &record), "procedure");
}

#[test]
fn a42_procedure_missing_one_heading_fails() {
    for (i, heading) in PROCEDURE_HEADINGS.iter().enumerate() {
        let f = Fixture::new("a42-heading");
        f.write(
            "docs/p0/contracts/change-procedure.md",
            &procedure_text(Some(i)),
        );
        let v = validate_record(&f.root, &f.record());
        assert_eq!(v.len(), 1, "{v:#?}");
        assert_one_mentions(&v, heading);
    }
}

// ---------------------------------------------------------------------------------------------
// Live: the real record
// ---------------------------------------------------------------------------------------------

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A JSON array, ready to paste into the record: each contract id, its paths and its computed hash.
fn computed_hashes(root: &Path, paths_of: impl Fn(&str, &[&str]) -> Vec<String>) -> String {
    let rows: Vec<Value> = CONTRACT_PATHS
        .iter()
        .map(|(id, p)| {
            let paths = paths_of(id, p);
            let sha = contract_hash(root, &paths).unwrap_or_else(|e| format!("ERROR: {e}"));
            json!({ "id": id, "paths": paths, "sha256": sha })
        })
        .collect();
    serde_json::to_string_pretty(&rows).unwrap()
}

#[test]
fn live_freeze_record_is_valid_and_matches_the_files() {
    let root = repo_root();
    let record_path = root.join("docs/p0/contracts/freeze.json");
    let defaults = |_: &str, p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let text = match fs::read_to_string(&record_path) {
        Ok(t) => t,
        Err(e) => panic!(
            "docs/p0/contracts/freeze.json cannot be read ({e}).\n\
             Computed hashes of the six contracts (paste into the record as `contracts[*].sha256`):\n{}\n",
            computed_hashes(&root, defaults)
        ),
    };
    let record: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => panic!(
            "docs/p0/contracts/freeze.json is not valid JSON ({e}).\n\
             Computed hashes of the six contracts:\n{}\n",
            computed_hashes(&root, defaults)
        ),
    };
    let mut violations = validate_record(&root, &record);
    // The record must list the contract paths of 2.15, as sets, so none can be dropped quietly.
    for e in entries(&record) {
        let id = e["id"].as_str().unwrap_or("");
        if let (Some((_, want)), Some(got)) = (
            CONTRACT_PATHS.iter().find(|(c, _)| *c == id),
            string_list(&e["paths"]),
        ) {
            let want: BTreeSet<&str> = want.iter().copied().collect();
            let got: BTreeSet<&str> = got.iter().map(String::as_str).collect();
            if want != got {
                violations.push(format!("{id}: paths {got:?} differ from 2.15 {want:?}"));
            }
        }
    }
    violations.extend(check_freeze(&root, &record));
    if !violations.is_empty() {
        // Computed from the record's own paths where it has them, otherwise from 2.15.
        let from_record = |id: &str, p: &[&str]| {
            entries(&record)
                .iter()
                .find(|e| e["id"] == id)
                .and_then(|e| string_list(&e["paths"]))
                .unwrap_or_else(|| p.iter().map(|s| s.to_string()).collect())
        };
        panic!(
            "freeze record violations:\n  {}\n\
             Computed hashes of the six contracts (paste into the record as `contracts[*].sha256`):\n{}\n",
            violations.join("\n  "),
            computed_hashes(&root, from_record)
        );
    }
}
