//! CI-11: no `failpoints` or `temporal-spike` feature in the default build of the three binaries
//! (WB-003 Q-05; criterion 3C-04; docs/p0/10 section 6, 02 section 5).
//!
//! RULE TABLE. The three binaries, built with default features, enable none of `FORBIDDEN` on any
//! crate of their dependency tree (the binary crate itself included). An edit to the constants
//! needs architect review.
//!
//! How the feature set is listed: `cargo tree -p <bin> -e normal,build --prefix none --format
//! "{p} [{f}]"`, one line per package with the features enabled for it in that build. The text of
//! the Q-05 task names `cargo tree -e features`; that form was tried and does not work for this
//! purpose: it prints `feature "..."` nodes of dependencies only, and not the features of the root
//! package, so a default feature `failpoints` of the binary would not show (checked with
//! `-F failpoints` on `wb-server`: no `failpoints` line). `{f}` lists the root and every dependency.
//! `normal,build` leaves out dev-dependencies: they are no part of a release artefact.
//!
//! `check` is a pure function over that text. The live tests run cargo on the real workspace
//! (offline: the lock file holds every crate). A control run with `-F failpoints` on `wb-server`
//! must be flagged, which proves the check reads real cargo output and names the crate.

use std::path::Path;
use std::process::Command;

const BINARIES: [&str; 3] = ["wb-server", "wb-daemon", "wb-worker"];
const FORBIDDEN: [&str; 2] = ["failpoints", "temporal-spike"];

/// `{p} [{f}]` lines for `bin`. Violations as `line N: <package> enables <feature>`. Fails closed:
/// no line for `bin` itself means the listing is not the tree of that binary.
fn check(bin: &str, listing: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut saw_bin = false;
    for (i, line) in listing.lines().enumerate() {
        let Some(open) = line.find(" [") else {
            continue; // not a package line
        };
        let Some(close) = line[open..].find(']') else {
            continue;
        };
        let package = line[..open].split_whitespace().next().unwrap_or("?");
        saw_bin |= package == bin;
        for feature in line[open + 2..open + close].split(',').map(str::trim) {
            if FORBIDDEN.contains(&feature) {
                out.push(format!(
                    "line {}: {package} enables feature `{feature}`",
                    i + 1
                ));
            }
        }
    }
    if !saw_bin {
        out.push(format!(
            "listing: no package line for {bin}: the check would pass without proof"
        ));
    }
    out
}

fn cargo_tree(bin: &str, extra: &[&str]) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = Command::new(env!("CARGO"))
        .args([
            "tree",
            "--offline",
            "-p",
            bin,
            "-e",
            "normal,build",
            "--prefix",
            "none",
        ])
        .args(["--format", "{p} [{f}]"])
        .args(extra)
        .current_dir(root)
        .output()
        .expect("spawn cargo");
    assert!(
        out.status.success(),
        "cargo tree -p {bin} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("cargo output is utf-8")
}

// ---- 3C-04 ----------------------------------------------------------------------------------

#[test]
fn ci11_t3c04_default_build_of_each_binary_has_no_failpoints_or_temporal_spike() {
    for bin in BINARIES {
        let listing = cargo_tree(bin, &[]);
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
    let listing = cargo_tree("wb-server", &["-F", "failpoints"]);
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
