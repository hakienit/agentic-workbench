//! CI-01: crate dependency rules (WB-001 Q-01; A-02 to A-06).
//!
//! RULE TABLE. Source of truth: `docs/p0/02-component-module-boundary.md` section 3 (matrix and the
//! third-party rules under it) and `docs/specs/WB-001-tasks.md` 2.14. Any edit to the constants
//! `MATRIX`, `EDGES_2_1`, `POSTGRES_CLIENTS`, `HTTP_FRAMEWORKS`, `HTTP_CLIENTS` or `THIRD_PARTY` needs
//! architect review.
//!
//! `check` is a pure function on `cargo metadata` JSON and the lines of
//! `cargo tree -p wb-worker -e normal,build --prefix none --format {p}`. The live tests feed it the
//! real workspace. The mutation tests feed it the live JSON with one injected dependency.
//!
//! Not covered here (02 section 4, other checks): "only modules `native` and `executions` of
//! `wb-workflow` use `wb-store`" and the source-level grep rules. They are not Q-01.

use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// The nine workspace members (A-02).
const MEMBERS: [&str; 9] = [
    "wb-domain",
    "wb-proto",
    "wb-store",
    "wb-workflow",
    "wb-server",
    "wb-daemon",
    "wb-worker",
    "wb-fake-agent",
    "wb-acceptance",
];

/// The seven product crates, in the column order of the 02 section 3 matrix.
const PRODUCT: [&str; 7] = [
    "wb-domain",
    "wb-proto",
    "wb-store",
    "wb-workflow",
    "wb-server",
    "wb-daemon",
    "wb-worker",
];

/// The matrix of 02 section 3, rows = from, columns = to, in `PRODUCT` order.
/// `Y` = "Co" (allowed), `X` = "CAM" (forbidden on purpose), `.` = the diagonal.
const MATRIX: [&str; 7] = [
    ".XXXXXX", // wb-domain
    "Y.XXXXX", // wb-proto
    "YX.XXXX", // wb-store
    "YXY.XXX", // wb-workflow (store: only modules native and executions, a source-level rule)
    "YYYY.XX", // wb-server
    "YYXXX.X", // wb-daemon
    "YYXXXX.", // wb-worker
];

/// The allowed internal edges as listed in WB-001-tasks 2.1, written separately from `MATRIX`.
/// A test proves the two agree.
const EDGES_2_1: [(&str, &str); 12] = [
    ("wb-proto", "wb-domain"),
    ("wb-store", "wb-domain"),
    ("wb-workflow", "wb-domain"),
    ("wb-workflow", "wb-store"),
    ("wb-server", "wb-domain"),
    ("wb-server", "wb-proto"),
    ("wb-server", "wb-store"),
    ("wb-server", "wb-workflow"),
    ("wb-daemon", "wb-domain"),
    ("wb-daemon", "wb-proto"),
    ("wb-worker", "wb-domain"),
    ("wb-worker", "wb-proto"),
];

const POSTGRES_CLIENTS: [&str; 6] = [
    "tokio-postgres",
    "postgres",
    "sqlx",
    "diesel",
    "deadpool-postgres",
    "bb8-postgres",
];
const HTTP_FRAMEWORKS: [&str; 7] = [
    "axum",
    "actix-web",
    "warp",
    "rocket",
    "poem",
    "salvo",
    "tide",
];
const HTTP_CLIENTS: [&str; 8] = [
    "reqwest",
    "ureq",
    "isahc",
    "surf",
    "attohttpc",
    "curl",
    "hyper",
    "hyper-util",
];

enum Scope {
    /// Only these crates may depend on it.
    OnlyIn(&'static [&'static str]),
    /// These crates may not depend on it; others may.
    NotIn(&'static [&'static str]),
}

struct Rule {
    label: &'static str,
    crates: &'static [&'static str],
    scope: Scope,
    /// Also checked against the normal and build tree of `wb-worker`.
    in_worker_tree: bool,
}

const THIRD_PARTY: [Rule; 4] = [
    Rule {
        label: "postgres client",
        crates: &POSTGRES_CLIENTS,
        scope: Scope::OnlyIn(&["wb-store"]),
        in_worker_tree: false,
    },
    // Exact name `tonic`: `tonic-build` and `tonic-prost` are not matched.
    Rule {
        label: "tonic",
        crates: &["tonic"],
        scope: Scope::OnlyIn(&["wb-proto", "wb-server", "wb-daemon"]),
        in_worker_tree: true,
    },
    Rule {
        label: "http framework",
        crates: &HTTP_FRAMEWORKS,
        scope: Scope::OnlyIn(&["wb-server"]),
        in_worker_tree: false,
    },
    Rule {
        label: "http client",
        crates: &HTTP_CLIENTS,
        scope: Scope::NotIn(&["wb-worker"]),
        in_worker_tree: true,
    },
];

impl Rule {
    fn permits(&self, from: &str) -> bool {
        match self.scope {
            Scope::OnlyIn(list) => list.contains(&from),
            Scope::NotIn(list) => !list.contains(&from),
        }
    }
}

fn cells(want: char) -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    for (row, line) in MATRIX.iter().enumerate() {
        for (col, c) in line.chars().enumerate() {
            if c == want {
                out.push((PRODUCT[row], PRODUCT[col]));
            }
        }
    }
    out
}

fn edge_allowed(from: &str, to: &str) -> bool {
    cells('Y').contains(&(from, to)) || (from == "wb-acceptance" && PRODUCT.contains(&to))
}

/// Violations, each naming the edge or the rule. Empty = pass.
fn check(metadata: &Value, worker_tree: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let ids: BTreeSet<&str> = metadata["workspace_members"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let members: Vec<&Value> = metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| ids.contains(p["id"].as_str().unwrap_or("")))
        .collect();
    let names: BTreeSet<&str> = members.iter().filter_map(|p| p["name"].as_str()).collect();

    for n in names.iter().filter(|n| !MEMBERS.contains(n)) {
        out.push(format!("unexpected workspace member: {n}"));
    }
    for m in MEMBERS.iter().filter(|m| !names.contains(*m)) {
        out.push(format!("missing workspace member: {m}"));
    }

    for p in &members {
        let from = p["name"].as_str().unwrap_or("?");
        for d in p["dependencies"].as_array().into_iter().flatten() {
            let to = d["name"].as_str().unwrap_or("?");
            let kind = d["kind"].as_str().unwrap_or("normal");
            // A path dependency (no registry source) is an internal edge too.
            let internal = MEMBERS.contains(&to) || names.contains(to) || d["source"].is_null();
            if internal && !edge_allowed(from, to) {
                out.push(format!("forbidden edge: {from} -> {to} ({kind})"));
            }
            // wb-acceptance dev-dependencies are exempt from the third-party rules.
            if from == "wb-acceptance" && kind == "dev" {
                continue;
            }
            for r in &THIRD_PARTY {
                if r.crates.contains(&to) && !r.permits(from) {
                    out.push(format!(
                        "rule \"{}\": {from} depends on {to} ({kind})",
                        r.label
                    ));
                }
            }
        }
    }

    let tree: BTreeSet<&str> = worker_tree
        .iter()
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    if !tree.contains("wb-worker") {
        // An empty or wrong tree would pass vacuously. Fail closed.
        out.push(
            "rule \"worker tree\": cargo tree output has no wb-worker line, cannot prove tonic and HTTP clients are absent"
                .to_string(),
        );
    }
    for r in THIRD_PARTY.iter().filter(|r| r.in_worker_tree) {
        for c in r.crates.iter().filter(|c| tree.contains(*c)) {
            if !r.permits("wb-worker") {
                out.push(format!("rule \"{}\": wb-worker tree contains {c}", r.label));
            }
        }
    }
    out
}

/// Tauri row of the matrix: `apps/desktop` depends on no backend crate (allowed list is empty).
fn tauri_violations(metadata: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for p in metadata["packages"].as_array().into_iter().flatten() {
        let from = p["name"].as_str().unwrap_or("?");
        for d in p["dependencies"].as_array().into_iter().flatten() {
            let to = d["name"].as_str().unwrap_or("?");
            if MEMBERS.contains(&to) {
                out.push(format!("forbidden edge: {from} -> {to}"));
            }
        }
    }
    out
}

// ---- live inputs ----------------------------------------------------------------------------

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn cargo(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO"))
        .args(args)
        .current_dir(root())
        .output()
        .expect("spawn cargo");
    assert!(
        out.status.success(),
        "cargo {args:?} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("cargo output is utf-8")
}

fn live() -> &'static (Value, Vec<String>) {
    static LIVE: OnceLock<(Value, Vec<String>)> = OnceLock::new();
    LIVE.get_or_init(|| {
        let meta = serde_json::from_str(&cargo(&["metadata", "--format-version", "1"]))
            .expect("cargo metadata is JSON");
        let tree = cargo(&[
            "tree",
            "-p",
            "wb-worker",
            "-e",
            "normal,build",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ])
        .lines()
        .map(str::to_string)
        .collect();
        (meta, tree)
    })
}

// ---- mutation helpers -----------------------------------------------------------------------

const KINDS: [Option<&str>; 3] = [None, Some("dev"), Some("build")];

fn kind_name(k: Option<&str>) -> &str {
    k.unwrap_or("normal")
}

/// Copy of `meta` with one more dependency `dep` on member `from`.
fn with_dep(meta: &Value, from: &str, dep: &str, kind: Option<&str>) -> Value {
    let mut m = meta.clone();
    let pkg = m["packages"]
        .as_array_mut()
        .expect("packages")
        .iter_mut()
        .find(|p| p["name"] == from)
        .unwrap_or_else(|| panic!("member {from} not in metadata"));
    let source = if dep.starts_with("wb-") {
        Value::Null
    } else {
        json!("registry+https://github.com/rust-lang/crates.io-index")
    };
    pkg["dependencies"]
        .as_array_mut()
        .expect("dependencies")
        .push(json!({
            "name": dep, "source": source, "req": "*", "kind": kind, "rename": null,
            "optional": false, "uses_default_features": true, "features": [],
            "target": null, "registry": null
        }));
    m
}

fn with_tree_line(tree: &[String], line: &str) -> Vec<String> {
    let mut t = tree.to_vec();
    t.push(line.to_string());
    t
}

/// Violations present in `after` and not in `before`.
fn added(before: &[String], after: &[String]) -> Vec<String> {
    after
        .iter()
        .filter(|v| !before.contains(v))
        .cloned()
        .collect()
}

/// The violation text for `from` depending on `dep`, if the mutation adds exactly one and it
/// contains every needle. Otherwise a description of what went wrong.
fn expect_one(label: &str, new: &[String], needles: &[&str]) -> Option<String> {
    if new.len() == 1 && needles.iter().all(|n| new[0].contains(n)) {
        None
    } else {
        Some(format!(
            "{label}: wanted one violation with {needles:?}, got {new:?}"
        ))
    }
}

fn expect_none(label: &str, new: &[String]) -> Option<String> {
    (!new.is_empty()).then(|| format!("{label}: wanted no new violation, got {new:?}"))
}

fn assert_no_failures(failures: Vec<String>) {
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ---- tests ----------------------------------------------------------------------------------

#[test]
fn rule_table_matrix_has_30_forbidden_cells_and_equals_section_2_1() {
    assert_eq!(cells('X').len(), 30, "02 section 3 has 30 CAM cells");
    let mut from_matrix = cells('Y');
    let mut from_2_1 = EDGES_2_1.to_vec();
    from_matrix.sort();
    from_2_1.sort();
    assert_eq!(from_matrix, from_2_1, "MATRIX and EDGES_2_1 disagree");
}

#[test]
fn a02_member_set_equals_the_nine() {
    let (meta, _) = live();
    let ids: BTreeSet<&str> = meta["workspace_members"]
        .as_array()
        .expect("workspace_members")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let got: BTreeSet<&str> = meta["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .filter(|p| ids.contains(p["id"].as_str().unwrap_or("")))
        .filter_map(|p| p["name"].as_str())
        .collect();
    let want: BTreeSet<&str> = MEMBERS.into_iter().collect();
    assert_eq!(got, want);
}

#[test]
fn a02_a_tenth_or_missing_member_is_named() {
    let (meta, tree) = live();
    let base = check(meta, tree);

    let mut ten = meta.clone();
    let id = "path+file:///x/crates/wb-tenth#0.0.0";
    ten["workspace_members"]
        .as_array_mut()
        .unwrap()
        .push(json!(id));
    ten["packages"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": id, "name": "wb-tenth", "dependencies": []}));
    let new = added(&base, &check(&ten, tree));
    assert_no_failures(
        expect_one(
            "tenth member",
            &new,
            &["unexpected workspace member: wb-tenth"],
        )
        .into_iter()
        .collect(),
    );

    let mut nine_minus = meta.clone();
    let wm = nine_minus["workspace_members"].as_array_mut().unwrap();
    let drop_at = wm
        .iter()
        .position(|v| v.as_str().unwrap().contains("wb-fake-agent"))
        .unwrap();
    wm.remove(drop_at);
    let new = added(&base, &check(&nine_minus, tree));
    assert_no_failures(
        expect_one(
            "missing member",
            &new,
            &["missing workspace member: wb-fake-agent"],
        )
        .into_iter()
        .collect(),
    );
}

#[test]
fn a03_live_skeleton_passes() {
    let (meta, tree) = live();
    let v = check(meta, tree);
    assert!(
        v.is_empty(),
        "CI-01 violations on the live workspace:\n{}",
        v.join("\n")
    );
}

#[test]
fn a03_live_inputs_are_not_vacuous() {
    let (meta, tree) = live();
    let names: BTreeSet<&str> = tree
        .iter()
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    for c in ["wb-worker", "wb-domain", "wb-proto", "prost"] {
        assert!(names.contains(c), "worker tree lacks {c}: {tree:?}");
    }
    assert_eq!(meta["workspace_members"].as_array().unwrap().len(), 9);
}

#[test]
fn a03_live_internal_edges_equal_section_2_1() {
    // B-01 contract: the declared edges (any kind) of the seven product crates are exactly 2.1.
    let (meta, _) = live();
    let mut got = Vec::new();
    for p in meta["packages"].as_array().unwrap() {
        let from = p["name"].as_str().unwrap();
        if !PRODUCT.contains(&from) {
            continue;
        }
        for d in p["dependencies"].as_array().unwrap() {
            let to = d["name"].as_str().unwrap();
            if MEMBERS.contains(&to) {
                got.push((from.to_string(), to.to_string()));
            }
        }
    }
    got.sort();
    got.dedup();
    let mut want: Vec<(String, String)> = EDGES_2_1
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    want.sort();
    assert_eq!(got, want);
}

#[test]
fn a04_each_of_the_30_forbidden_cells_fails_and_names_the_edge() {
    let (meta, tree) = live();
    let base = check(meta, tree);
    let mut failures = Vec::new();
    for (from, to) in cells('X') {
        for kind in KINDS {
            let new = added(&base, &check(&with_dep(meta, from, to, kind), tree));
            let label = format!("{from} -> {to} ({})", kind_name(kind));
            failures.extend(expect_one(&label, &new, &[&format!("{from} -> {to}")]));
        }
    }
    assert_no_failures(failures);
}

#[test]
fn a04_allowed_edges_do_not_fail() {
    let (meta, tree) = live();
    let base = check(meta, tree);
    let mut allowed: Vec<(&str, &str)> = cells('Y');
    for to in PRODUCT {
        allowed.push(("wb-acceptance", to));
    }
    let mut failures = Vec::new();
    for (from, to) in allowed {
        for kind in KINDS {
            let new = added(&base, &check(&with_dep(meta, from, to, kind), tree));
            failures.extend(expect_none(
                &format!("{from} -> {to} ({})", kind_name(kind)),
                &new,
            ));
        }
    }
    assert_no_failures(failures);
}

#[test]
fn a05_acceptance_and_fake_agent_are_not_dependencies_of_any_product_crate() {
    let (meta, tree) = live();
    let base = check(meta, tree);
    let mut failures = Vec::new();
    for from in PRODUCT {
        for to in ["wb-acceptance", "wb-fake-agent"] {
            for kind in KINDS {
                let new = added(&base, &check(&with_dep(meta, from, to, kind), tree));
                let label = format!("{from} -> {to} ({})", kind_name(kind));
                failures.extend(expect_one(&label, &new, &[&format!("{from} -> {to}")]));
            }
        }
    }
    assert_no_failures(failures);
}

#[test]
fn a05_non_product_members_have_no_extra_internal_edges() {
    let (meta, tree) = live();
    let base = check(meta, tree);
    let mut cases = vec![
        ("wb-acceptance", "wb-fake-agent"),
        ("wb-fake-agent", "wb-acceptance"),
    ];
    cases.extend(PRODUCT.iter().map(|p| ("wb-fake-agent", *p)));
    let mut failures = Vec::new();
    for (from, to) in cases {
        let new = added(&base, &check(&with_dep(meta, from, to, None), tree));
        failures.extend(expect_one(
            &format!("{from} -> {to}"),
            &new,
            &[&format!("{from} -> {to}")],
        ));
    }
    assert_no_failures(failures);
}

#[test]
fn a06_postgres_client_outside_wb_store() {
    let (meta, tree) = live();
    let base = check(meta, tree);
    let mut failures = Vec::new();
    for dep in POSTGRES_CLIENTS {
        for from in MEMBERS.iter().filter(|m| **m != "wb-store") {
            for kind in KINDS {
                if *from == "wb-acceptance" && kind == Some("dev") {
                    continue; // exempt, see the next test
                }
                let new = added(&base, &check(&with_dep(meta, from, dep, kind), tree));
                let label = format!("{from} -> {dep} ({})", kind_name(kind));
                failures.extend(expect_one(&label, &new, &["postgres client", from, dep]));
            }
        }
        for kind in KINDS {
            let new = added(&base, &check(&with_dep(meta, "wb-store", dep, kind), tree));
            failures.extend(expect_none(&format!("wb-store -> {dep}"), &new));
        }
    }
    assert_no_failures(failures);
}

#[test]
fn a06_tonic_outside_the_three_allowed_crates() {
    let (meta, tree) = live();
    let base = check(meta, tree);
    let mut failures = Vec::new();
    for from in MEMBERS {
        let allowed = ["wb-proto", "wb-server", "wb-daemon"].contains(&from);
        for kind in KINDS {
            if from == "wb-acceptance" && kind == Some("dev") {
                continue;
            }
            let new = added(&base, &check(&with_dep(meta, from, "tonic", kind), tree));
            let label = format!("{from} -> tonic ({})", kind_name(kind));
            failures.extend(if allowed {
                expect_none(&label, &new)
            } else {
                expect_one(&label, &new, &["tonic", from])
            });
        }
    }
    // Exact name match: tonic-prost and tonic-build are not `tonic`.
    for dep in ["tonic-prost", "tonic-build", "tonic-prost-build"] {
        let new = added(&base, &check(&with_dep(meta, "wb-worker", dep, None), tree));
        failures.extend(expect_none(&format!("wb-worker -> {dep}"), &new));
    }
    assert_no_failures(failures);
}

#[test]
fn a06_tonic_in_the_worker_tree() {
    let (meta, tree) = live();
    let base = check(meta, tree);
    let mut failures = Vec::new();
    let new = added(&base, &check(meta, &with_tree_line(tree, "tonic v0.14.10")));
    failures.extend(expect_one("tree tonic", &new, &["tonic", "wb-worker tree"]));
    let new = added(
        &base,
        &check(meta, &with_tree_line(tree, "tonic v0.14.10 (*)")),
    );
    failures.extend(expect_one(
        "tree tonic (*)",
        &new,
        &["tonic", "wb-worker tree"],
    ));
    let new = added(
        &base,
        &check(meta, &with_tree_line(tree, "tonic-prost v0.14.10")),
    );
    failures.extend(expect_none("tree tonic-prost", &new));
    assert_no_failures(failures);
}

#[test]
fn a06_http_framework_outside_wb_server() {
    let (meta, tree) = live();
    let base = check(meta, tree);
    let mut failures = Vec::new();
    for dep in HTTP_FRAMEWORKS {
        for from in MEMBERS.iter().filter(|m| **m != "wb-server") {
            let new = added(&base, &check(&with_dep(meta, from, dep, None), tree));
            let label = format!("{from} -> {dep}");
            failures.extend(expect_one(&label, &new, &["http framework", from, dep]));
        }
        let new = added(&base, &check(&with_dep(meta, "wb-server", dep, None), tree));
        failures.extend(expect_none(&format!("wb-server -> {dep}"), &new));
    }
    assert_no_failures(failures);
}

#[test]
fn a06_http_client_in_wb_worker_direct_and_in_tree() {
    let (meta, tree) = live();
    let base = check(meta, tree);
    let mut failures = Vec::new();
    for dep in HTTP_CLIENTS {
        for kind in KINDS {
            let new = added(&base, &check(&with_dep(meta, "wb-worker", dep, kind), tree));
            let label = format!("wb-worker -> {dep} ({})", kind_name(kind));
            failures.extend(expect_one(&label, &new, &["http client", "wb-worker", dep]));
        }
        let new = added(
            &base,
            &check(meta, &with_tree_line(tree, &format!("{dep} v1.0.0"))),
        );
        failures.extend(expect_one(
            &format!("tree {dep}"),
            &new,
            &["http client", "wb-worker tree", dep],
        ));
        // Other crates may use an HTTP client.
        for from in ["wb-server", "wb-daemon"] {
            let new = added(&base, &check(&with_dep(meta, from, dep, None), tree));
            failures.extend(expect_none(&format!("{from} -> {dep}"), &new));
        }
    }
    assert_no_failures(failures);
}

#[test]
fn a06_acceptance_dev_dependencies_are_exempt_but_normal_ones_are_not() {
    let (meta, tree) = live();
    let base = check(meta, tree);
    let mut failures = Vec::new();
    for dep in ["tokio-postgres", "tonic", "axum"] {
        let new = added(
            &base,
            &check(&with_dep(meta, "wb-acceptance", dep, Some("dev")), tree),
        );
        failures.extend(expect_none(&format!("wb-acceptance dev {dep}"), &new));
        let new = added(
            &base,
            &check(&with_dep(meta, "wb-acceptance", dep, None), tree),
        );
        failures.extend(expect_one(
            &format!("wb-acceptance normal {dep}"),
            &new,
            &[dep, "wb-acceptance"],
        ));
    }
    assert_no_failures(failures);
}

#[test]
fn an_empty_worker_tree_fails_closed() {
    let (meta, _) = live();
    let v = check(meta, &[]);
    assert!(
        v.iter()
            .any(|m| m.contains("worker tree") && m.contains("no wb-worker line")),
        "{v:?}"
    );
}

#[test]
fn tauri_row_is_empty_when_apps_desktop_exists() {
    // Pure part: any edge from a Tauri package to a backend crate is named.
    let meta = json!({"packages": [{"name": "wb-desktop", "dependencies": [
        {"name": "serde"}, {"name": "wb-domain"}]}]});
    assert_eq!(
        tauri_violations(&meta),
        vec!["forbidden edge: wb-desktop -> wb-domain"]
    );
    assert!(
        tauri_violations(
            &json!({"packages": [{"name": "d", "dependencies": [{"name": "serde"}]}]})
        )
        .is_empty()
    );

    // Live part: only once apps/desktop exists (02 section 3 Tauri row has no cases before).
    let dir = root().join("apps/desktop");
    if !dir.exists() {
        eprintln!("skipped live part: apps/desktop does not exist yet");
        return;
    }
    let manifest = ["Cargo.toml", "src-tauri/Cargo.toml"]
        .iter()
        .map(|m| dir.join(m))
        .find(|m| m.exists())
        .expect("apps/desktop exists but has no Cargo.toml at a known place: update ci01_deps.rs");
    let json: Value = serde_json::from_str(&cargo(&[
        "metadata",
        "--no-deps",
        "--format-version",
        "1",
        "--manifest-path",
        manifest.to_str().unwrap(),
    ]))
    .unwrap();
    let v = tauri_violations(&json);
    assert!(v.is_empty(), "{}", v.join("\n"));
}
