//! CI-11: no `failpoints` or `temporal-spike` feature in the default build of the three binaries
//! (WB-003 Q-05; criterion 3C-04; docs/p0/10 section 6, 02 section 5).
//!
//! RULE TABLE. The three binaries, built with default features, enable none of `FORBIDDEN` on any
//! crate of their dependency tree (the binary crate itself included). An edit to the constants
//! needs architect review.
//!
//! How the feature set is listed: `cargo tree -p <bin> -e normal,build --target all --prefix none
//! --format "{p} [{f}]"`, one line per package with the features enabled for it in that build. The text of
//! the Q-05 task names `cargo tree -e features`; that form was tried and does not work for this
//! purpose: it prints `feature "..."` nodes of dependencies only, and not the features of the root
//! package, so a default feature `failpoints` of the binary would not show (checked with
//! `-F failpoints` on `wb-server`: no `failpoints` line). `{f}` lists the root and every dependency.
//! `normal,build` leaves out dev-dependencies: they are no part of a release artefact.
//!
//! WB-008 (A-03): `wb-daemon` has its own `failpoints` feature (tasks 2.2: it cannot depend on
//! `wb-store`), so the control run holds for it too: with the feature on, the check must flag
//! `wb-daemon` itself.
//!
//! A second listing covers the whole workspace (`--workspace`, same flags): no package line of it holds
//! a `FORBIDDEN` feature (`WORKSPACE_ALLOWED` is empty), so a crate that is no binary cannot switch
//! the feature on for the others. The feature list is the LAST ` [..]` of a line (the path of a
//! package may hold one); a line may end with ` (*)`.
//!
//! `check` and `check_workspace` are pure functions over that text. The live tests run cargo on the real workspace
//! (`--locked`, no `--offline`: `--target all` needs the crates of other hosts, which a clean runner downloads). A control run with `-F failpoints` on `wb-server`
//! must be flagged, which proves the check reads real cargo output and names the crate.

use std::path::Path;
use std::process::Command;

const BINARIES: [&str; 3] = ["wb-server", "wb-daemon", "wb-worker"];
const FORBIDDEN: [&str; 2] = ["failpoints", "temporal-spike"];
/// (package, feature) pairs that the workspace listing may hold in spite of `FORBIDDEN`: a crate
/// that is no part of a release artefact and needs the feature in its normal or build dependencies.
/// None today. An edit needs architect review.
const WORKSPACE_ALLOWED: [(&str, &str); 0] = [];

/// One package line of a `{p} [{f}]` listing: (line number, package name, its features). The
/// features are in the LAST ` [..]` of the line: the path of a package (`(/x/a [b]/crate)`) may hold
/// one, and cargo may add ` (*)` or ` (proc-macro)` after the features.
fn package_lines(listing: &str) -> Vec<(usize, &str, Vec<&str>)> {
    listing
        .lines()
        .enumerate()
        .filter_map(|(i, line)| {
            let open = line.rfind(" [")?;
            let close = open + line[open..].find(']')?;
            let package = line[..open].split_whitespace().next()?;
            let features = line[open + 2..close]
                .split(',')
                .map(str::trim)
                .filter(|f| !f.is_empty())
                .collect();
            Some((i + 1, package, features))
        })
        .collect()
}

/// `{p} [{f}]` lines for `bin`. Violations as `line N: <package> enables <feature>`. Fails closed:
/// no line for `bin` itself means the listing is not the tree of that binary.
fn check(bin: &str, listing: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lines = package_lines(listing);
    for (n, package, features) in &lines {
        for feature in features.iter().filter(|f| FORBIDDEN.contains(f)) {
            out.push(format!("line {n}: {package} enables feature `{feature}`"));
        }
    }
    if !lines.iter().any(|(_, package, _)| *package == bin) {
        out.push(format!(
            "listing: no package line for {bin}: the check would pass without proof"
        ));
    }
    out
}

/// The listing of the whole workspace (`--workspace`, every target): no package line holds a
/// `FORBIDDEN` feature unless `WORKSPACE_ALLOWED` names it. Fails closed on the three binaries.
fn check_workspace(listing: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lines = package_lines(listing);
    for (n, package, features) in &lines {
        for feature in features.iter().filter(|f| FORBIDDEN.contains(f)) {
            if !WORKSPACE_ALLOWED.contains(&(*package, *feature)) {
                out.push(format!("line {n}: {package} enables feature `{feature}`"));
            }
        }
    }
    for bin in BINARIES {
        if !lines.iter().any(|(_, package, _)| *package == bin) {
            out.push(format!(
                "listing: no package line for {bin}: the check would pass without proof"
            ));
        }
    }
    out
}

fn cargo_tree(selection: &[&str], extra: &[&str]) -> String {
    cargo_tree_for("all", selection, extra)
}

fn cargo_tree_for(target: &str, selection: &[&str], extra: &[&str]) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = Command::new(env!("CARGO"))
        .args(["tree", "--locked"])
        .args(selection)
        .args(["-e", "normal,build", "--target", target, "--prefix", "none"])
        .args(["--format", "{p} [{f}]"])
        .args(extra)
        .current_dir(root)
        .env("CARGO_TERM_COLOR", "never")
        .output()
        .expect("spawn cargo");
    assert!(
        out.status.success(),
        "cargo tree {selection:?} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("cargo output is utf-8")
}

// ---- 3C-04 ----------------------------------------------------------------------------------

#[test]
fn ci11_t3c04_default_build_of_each_binary_has_no_failpoints_or_temporal_spike() {
    for bin in BINARIES {
        let listing = cargo_tree(&["-p", bin], &[]);
        assert!(
            listing.lines().count() > 3,
            "{bin}: listing too short: {listing}"
        );
        let v = check(bin, &listing);
        assert!(
            v.is_empty(),
            "CI-11 violations for {bin}:\n{}",
            v.join("\n")
        );
    }
}

#[test]
fn ci11_t3c04_control_a_failpoints_build_of_the_server_is_flagged() {
    // The feature exists on `wb-server` (and `wb-store`): with it on, the check must flag both.
    let listing = cargo_tree(&["-p", "wb-server"], &["-F", "failpoints"]);
    let v = check("wb-server", &listing);
    assert!(
        v.iter()
            .any(|m| m.contains("wb-server enables") && m.contains("enables feature `failpoints`")),
        "the binary's own feature is not found in cargo's output: {v:?}"
    );
    assert!(
        v.iter()
            .any(|m| m.contains("wb-store enables") && m.contains("enables feature `failpoints`")),
        "the store's feature is not found in cargo's output: {v:?}"
    );
}

#[test]
fn ci11_t3c04_a_listing_with_a_forbidden_feature_names_the_line_and_crate() {
    let listing = "wb-daemon v0.1.0 (/x/crates/wb-daemon) []\n\
                   wb-domain v0.1.0 (/x/crates/wb-domain) []\n\
                   wb-proto v0.1.0 (/x/crates/wb-proto) [default,grpc]\n";
    assert_eq!(check("wb-daemon", listing), Vec::<String>::new());
    for (feature, line_no) in [
        ("failpoints", 2),
        ("temporal-spike", 2),
        ("grpc,failpoints", 3),
    ] {
        let mut lines: Vec<String> = listing.lines().map(str::to_string).collect();
        let l = &mut lines[line_no - 1];
        *l = l
            .replace("[]", &format!("[{feature}]"))
            .replace("[default,grpc]", &format!("[default,{feature}]"));
        let v = check("wb-daemon", &lines.join("\n"));
        assert_eq!(v.len(), 1, "{feature}: {v:?}");
        assert!(v[0].starts_with(&format!("line {line_no}:")), "{v:?}");
        assert!(v[0].contains(feature.rsplit(',').next().unwrap()), "{v:?}");
    }
    // Names that only contain the word are not the feature.
    assert_eq!(
        check(
            "wb-daemon",
            "wb-daemon v0.1.0 (/x) []\nfailpoints-helper v1.0.0 [default]\n"
        ),
        Vec::<String>::new()
    );
}

#[test]
fn ci11_t3c04_an_empty_or_foreign_listing_fails_closed() {
    for listing in ["", "error: something\n", "wb-store v0.1.0 (/x) []\n"] {
        let v = check("wb-server", listing);
        assert_eq!(v.len(), 1, "{listing:?}: {v:?}");
        assert!(v[0].contains("no package line for wb-server"));
    }
}

// ---- review round: the whole workspace, and the parse -------------------------------------------

#[test]
fn ci11_t3c04_no_package_of_the_workspace_enables_failpoints_or_temporal_spike() {
    let listing = cargo_tree(&["--workspace"], &[]);
    let lines = package_lines(&listing);
    assert!(lines.len() > 20, "listing too short: {listing}");
    // The listing is the whole workspace: the crates that are no binary are in it.
    for krate in [
        "wb-store",
        "wb-domain",
        "wb-proto",
        "wb-workflow",
        "wb-fake-agent",
    ] {
        assert!(
            lines.iter().any(|(_, p, _)| *p == krate),
            "{krate} is not in the workspace listing"
        );
    }
    let v = check_workspace(&listing);
    assert!(
        v.is_empty(),
        "CI-11 violations in the workspace:\n{}",
        v.join("\n")
    );
}

#[test]
fn ci11_t3c04_control_a_failpoints_build_of_the_workspace_is_flagged() {
    let listing = cargo_tree(&["--workspace"], &["--features", "wb-server/failpoints"]);
    let v = check_workspace(&listing);
    for krate in ["wb-server", "wb-store"] {
        assert!(
            v.iter()
                .any(|m| m.contains(&format!("{krate} enables feature `failpoints`"))),
            "{krate} is not flagged: {v:?}"
        );
    }
}

#[test]
fn ci11_t3c04_the_feature_list_is_the_last_bracket_of_the_line() {
    // A bracket in the path of a package is no feature list, before or after the real one.
    let listing = "wb-server v0.1.0 (/x/a [failpoints]/wb-server) []\n\
                   wb-daemon v0.1.0 (/x/a [b]/wb-daemon) [default]\n\
                   wb-worker v0.1.0 (/x/[temporal-spike] y/wb-worker) [] (*)\n\
                   wb-store v0.1.0 (/x/a [b]/wb-store) [failpoints] (*)\n\
                   wb-proto v0.1.0 (/x) [grpc,temporal-spike] (proc-macro)\n";
    let v = check_workspace(listing);
    assert_eq!(v.len(), 2, "{v:?}");
    assert!(v[0].starts_with("line 4:") && v[0].contains("wb-store enables feature `failpoints`"));
    assert!(
        v[1].starts_with("line 5:") && v[1].contains("wb-proto enables feature `temporal-spike`")
    );
    assert_eq!(
        package_lines(listing)[0],
        (1, "wb-server", Vec::<&str>::new())
    );
    // The per-binary check reads the same way.
    assert_eq!(
        check("wb-server", listing)[0],
        "line 4: wb-store enables feature `failpoints`"
    );
}

#[test]
fn ci11_t3c04_the_workspace_listing_fails_closed_and_has_no_allowance_today() {
    assert!(
        WORKSPACE_ALLOWED.is_empty(),
        "an allowance needs architect review"
    );
    for listing in [
        "",
        "error: x\n",
        "wb-server v0.1.0 (/x) []\nwb-daemon v0.1.0 (/x) []\n",
    ] {
        let v = check_workspace(listing);
        assert!(
            v.iter()
                .any(|m| m.contains("no package line for wb-worker"))
                || v.iter()
                    .any(|m| m.contains("no package line for wb-server")),
            "{listing:?}: {v:?}"
        );
    }
    let all = "wb-server v0.1.0 (/x) []\nwb-daemon v0.1.0 (/x) []\nwb-worker v0.1.0 (/x) []\n";
    assert_eq!(check_workspace(all), Vec::<String>::new());
    // Not a binary, and still refused: no crate of the workspace may switch the feature on.
    let v = check_workspace(&format!("{all}wb-acceptance v0.1.0 (/x) [failpoints]\n"));
    assert_eq!(v, ["line 4: wb-acceptance enables feature `failpoints`"]);
}

// ---- WB-008 part A (A-03): the daemon has a failpoints feature of its own ------------------------

#[test]
fn ci11_wb008_a_daemon_listing_with_failpoints_names_the_daemon() {
    // The shape of `cargo tree -p wb-daemon -F failpoints`: the root carries the feature.
    let listing = "wb-daemon v0.1.0 (/x/crates/wb-daemon) [failpoints]\n\
                   wb-domain v0.1.0 (/x/crates/wb-domain) []\n\
                   wb-proto v0.1.0 (/x/crates/wb-proto) [default,grpc]\n";
    assert_eq!(
        check("wb-daemon", listing),
        ["line 1: wb-daemon enables feature `failpoints`"]
    );
    // The default build of the daemon is clean, and the same text with the feature off passes.
    assert_eq!(
        check("wb-daemon", &listing.replace("[failpoints]", "[]")),
        Vec::<String>::new()
    );
    // The workspace listing names it as well, whatever binary the line is for.
    let all = format!("{listing}wb-server v0.1.0 (/x) []\nwb-worker v0.1.0 (/x) []\n");
    assert_eq!(
        check_workspace(&all),
        ["line 1: wb-daemon enables feature `failpoints`"]
    );
}

/// The live control: a build of the daemon with its feature `failpoints` is flagged, in the
/// package listing and in the workspace listing.
#[test]
fn ci11_wb008_control_a_failpoints_build_of_the_daemon_is_flagged() {
    let listing = cargo_tree(&["-p", "wb-daemon"], &["-F", "failpoints"]);
    let v = check("wb-daemon", &listing);
    assert!(
        v.iter()
            .any(|m| m.contains("wb-daemon enables feature `failpoints`")),
        "the daemon's own feature is not found in cargo's output: {v:?}"
    );
    let ws = cargo_tree(&["--workspace"], &["--features", "wb-daemon/failpoints"]);
    let v = check_workspace(&ws);
    assert!(
        v.iter()
            .any(|m| m.contains("wb-daemon enables feature `failpoints`")),
        "the workspace listing does not flag the daemon: {v:?}"
    );
}

// ---- WB-010 10B-02 --------------------------------------------------------------------------

/// `cargo check --release -p <package> --features failpoints` in a target directory of its own,
/// so that it waits for no other build. Gives what cargo wrote on stderr after a failure.
fn release_with_failpoints_fails(package: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = Command::new(env!("CARGO"))
        .args(["check", "--release", "--locked", "-p", package])
        .args(["--features", "failpoints", "--target-dir"])
        .arg(root.join("target").join("wb-release-check"))
        .current_dir(root)
        .env("CARGO_TERM_COLOR", "never")
        .output()
        .expect("spawn cargo");
    assert!(
        !out.status.success(),
        "a release build of {package} with failpoints compiles"
    );
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The feature that holds every test switch cannot be in a release build of the daemon or of the
/// worker. The search of the release binaries for the switches is in `scripts/check-extra.sh`
/// (B-06).
#[test]
fn t10b02_a_release_build_of_daemon_or_worker_with_failpoints_does_not_compile() {
    let daemon = release_with_failpoints_fails("wb-daemon");
    let guard = "the failpoints feature is for debug and test builds only";
    assert!(daemon.contains(guard), "another failure: {daemon}");
    let worker = release_with_failpoints_fails("wb-worker");
    assert!(worker.contains(guard), "another failure: {worker}");
}

// ---- WB-010 part C ----------------------------------------------------------------------------

/// docs/specs/WB-010-tasks-c.md section 2: the filter of the sandbox comes in only with the two
/// programs that install it. The listing covers every target, so it sees what Linux alone needs.
#[test]
fn ci11_wb010_only_the_programs_of_a_node_have_seccompiler() {
    let has = |bin: &str| {
        let listing = cargo_tree(&["-p", bin], &[]);
        let lines = package_lines(&listing);
        lines
            .iter()
            .any(|(_, package, _)| *package == "seccompiler")
    };
    assert!(!has("wb-server"));
    // Control: the same listing shows it where it is wanted.
    assert!(has("wb-daemon"));
    assert!(has("wb-worker"));
}

/// docs/specs/WB-010-tasks-d.md D-02: the client of the container runtime is in the daemon only,
/// and only on Linux.
#[test]
fn ci11_wb010_only_the_daemon_on_linux_has_bollard() {
    let ours = |target: &str| {
        let listing = cargo_tree_for(target, &["--workspace", "-i", "bollard"], &[]);
        let mut ours: Vec<String> = package_lines(&listing)
            .iter()
            .filter(|(_, package, _)| package.starts_with("wb-"))
            .map(|(_, package, _)| (*package).to_owned())
            .collect();
        ours.sort();
        ours.dedup();
        ours
    };
    // The first is the control of the others: the listing shows it where it is wanted.
    assert_eq!(ours("x86_64-unknown-linux-gnu"), ["wb-daemon"]);
    assert_eq!(ours("aarch64-apple-darwin"), [""; 0]);
    assert_eq!(ours("x86_64-pc-windows-msvc"), [""; 0]);
}

/// WB-010, files that git ignores (ADR-0030): the matcher is in the daemon only, and `gix-trace`,
/// which it brings, records nothing.
#[test]
fn ci11_wb010_only_the_daemon_has_gix_ignore_and_gix_trace_has_no_tracing() {
    let listing = cargo_tree(&["--workspace", "-i", "gix-ignore"], &[]);
    let mut ours: Vec<&str> = package_lines(&listing)
        .into_iter()
        .map(|(_, package, _)| package)
        .filter(|package| package.starts_with("wb-"))
        .collect();
    ours.sort_unstable();
    ours.dedup();
    assert_eq!(ours, ["wb-daemon"]);
    let listing = cargo_tree(&["--workspace"], &[]);
    let traces: Vec<_> = package_lines(&listing)
        .into_iter()
        .filter(|(_, package, _)| *package == "gix-trace")
        .collect();
    assert!(
        !traces.is_empty(),
        "no gix-trace in the tree: nothing checked"
    );
    assert!(
        traces.iter().all(|(_, _, f)| !f.contains(&"tracing")),
        "{traces:?}"
    );
}

/// The live control for the third binary, as for server and daemon (security review of part C).
#[test]
fn ci11_wb010_control_a_failpoints_build_of_the_worker_is_flagged() {
    let listing = cargo_tree(&["-p", "wb-worker"], &["-F", "failpoints"]);
    let v = check("wb-worker", &listing);
    assert!(
        v.iter()
            .any(|m| m.contains("wb-worker enables feature `failpoints`")),
        "the worker's own feature is not found in cargo's output: {v:?}"
    );
    let ws = cargo_tree(&["--workspace"], &["--features", "wb-worker/failpoints"]);
    let v = check_workspace(&ws);
    assert!(
        v.iter()
            .any(|m| m.contains("wb-worker enables feature `failpoints`")),
        "the workspace listing does not flag the worker: {v:?}"
    );
}

/// A debug build of the worker in a target directory of its own.
fn built_worker(directory: &str, features: &[&str]) -> std::path::PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = root.join("target").join(directory);
    let out = Command::new(env!("CARGO"))
        .args(["build", "--locked", "-p", "wb-worker"])
        .args(features)
        .arg("--target-dir")
        .arg(&target)
        .current_dir(root)
        .output()
        .expect("spawn cargo");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    target.join("debug").join("wb-worker")
}

/// WB-010-tasks-c.md section 12, choice 2: the three switches exist in the test build only.
#[test]
fn ci11_wb010_a_normal_worker_refuses_each_test_switch() {
    let exit = |worker: &Path, args: &[&str]| {
        Command::new(worker)
            .arg("run")
            .args(args)
            .env_clear()
            .stdin(std::process::Stdio::null())
            .output()
            .expect("wb-worker")
            .status
            .code()
    };
    let normal = built_worker("wb-release-check", &[]);
    let test = built_worker("wb-test-worker", &["--features", "failpoints"]);
    // Control: without a switch the arguments are accepted, so exit 2 is about the switch.
    assert_ne!(exit(&normal, &[]), Some(2));
    for switch in [
        "--failpoint-skip-self-check",
        "--failpoint-keep-dumpable",
        "--failpoint-no-filter",
    ] {
        assert_eq!(exit(&normal, &[switch]), Some(2), "{switch}");
        // Control: the name is right, the test build takes it.
        assert_ne!(exit(&test, &[switch]), Some(2), "{switch}");
    }
}
