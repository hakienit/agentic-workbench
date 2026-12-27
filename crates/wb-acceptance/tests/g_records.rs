//! WB-012 tasks 2, T13 and T14 (criteria 12E-18, 12E-20 and 12E-21): the records of the ignore matcher, the option
//! of the sandbox scripts, and the operator text. No database, no network. They run in `check.sh` on every machine and
//! change nothing on it: the scripts of `t12e20_` run with an empty environment and stand-ins for `sudo`, `id`,
//! `uname`, `systemctl`, `pgrep` and `cargo`.

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the root of the repository")
        .to_path_buf()
}

fn read(relative: &str) -> String {
    fs::read_to_string(repo_root().join(relative))
        .unwrap_or_else(|why| panic!("cannot read {relative}: {why}"))
}

// ---------------------------------------------------------------- Markdown helpers (12E-20, 12E-21)

fn heading_level(line: &str) -> Option<usize> {
    let line = line.trim_end();
    let hashes = line.chars().take_while(|c| *c == '#').count();
    (1..=6)
        .contains(&hashes)
        .then_some(hashes)
        .filter(|n| line[*n..].starts_with(' '))
}

/// The text of the section whose heading line is `heading`: from that line up to the next heading of the same or a
/// higher level, so a `###` part belongs to its `##` section and the section does not end at its own heading. A line
/// inside a code fence is never a heading.
fn section<'a>(markdown: &'a str, heading: &str) -> Option<&'a str> {
    let wanted = heading_level(heading)?;
    let (mut offset, mut fenced) = (0, false);
    let mut start = None;
    for line in markdown.split_inclusive('\n') {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if !fenced && let Some(level) = heading_level(line) {
            match start {
                None if line.trim_end() == heading => start = Some(offset),
                Some(from) if level <= wanted => return Some(&markdown[from..offset]),
                _ => {}
            }
        }
        offset += line.len();
    }
    start.map(|from| &markdown[from..])
}

/// Paragraphs and list items, lower case: a need is met only when all its words stand in one of them.
fn blocks(text: &str) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    let mut fresh = true;
    for line in text.lines() {
        let item = line.trim_start();
        let starts_item = item.starts_with("- ")
            || item
                .split_once(". ")
                .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        if item.is_empty() {
            fresh = true;
        } else if fresh || starts_item {
            all.push(item.to_lowercase());
            fresh = false;
        } else if let Some(last) = all.last_mut() {
            last.push(' ');
            last.push_str(&item.to_lowercase());
        }
    }
    all
}

struct Need {
    label: &'static str,
    words: &'static [&'static str],
}

/// The index of the first block that holds every word of the need.
fn find(blocks: &[String], need: &Need) -> Option<usize> {
    blocks
        .iter()
        .position(|b| need.words.iter().all(|w| b.contains(&w.to_lowercase())))
}

fn missing(blocks: &[String], needs: &[Need]) -> Vec<&'static str> {
    needs
        .iter()
        .filter(|n| find(blocks, n).is_none())
        .map(|n| n.label)
        .collect()
}

/// For every word of every need: the blocks without that word must fail `holds`. The result lists what the check did
/// NOT notice, so an empty list means that the check sees every element go.
fn uncaught_removals(
    blocks: &[String],
    needs: &[Need],
    holds: impl Fn(&[String]) -> bool,
) -> Vec<String> {
    let mut uncaught = Vec::new();
    for need in needs {
        for word in need.words {
            let lower = word.to_lowercase();
            let without: Vec<String> = blocks.iter().map(|b| b.replace(&lower, "")).collect();
            assert_ne!(
                without, blocks,
                "the word '{word}' of '{}' stands in no block",
                need.label
            );
            if holds(&without) {
                uncaught.push(format!("{}: {word}", need.label));
            }
        }
    }
    uncaught
}

// ---------------------------------------------------------------- the section finder

#[test]
fn t12e21_a_section_ends_at_the_next_heading_of_its_level_or_a_higher_one() {
    let md = "# Top\n\n## One\n\nbody one\n\n### Part\n\npart text\n\n```\n## not a heading\n```\n\nafter fence\n\n## Two\n\nbody two\n";
    let one = section(md, "## One").expect("section One");
    assert!(one.starts_with("## One\n"), "{one}");
    assert!(one.contains("body one"), "{one}");
    assert!(
        one.contains("### Part") && one.contains("part text"),
        "a part belongs to its section: {one}"
    );
    assert!(
        one.contains("after fence"),
        "a fenced line is no heading: {one}"
    );
    assert!(
        !one.contains("body two") && !one.contains("## Two"),
        "{one}"
    );
    let part = section(md, "### Part").expect("part");
    assert!(
        part.contains("part text") && part.contains("after fence"),
        "{part}"
    );
    assert!(!part.contains("body two"), "{part}");
    let last = section(md, "## Two").expect("last section");
    assert_eq!(last, "## Two\n\nbody two\n");
    assert!(section(md, "## Three").is_none());
    assert!(
        section(md, "## not a heading").is_none(),
        "a fenced line is no heading"
    );
}

// ---------------------------------------------------------------- 12E-18: the record of the I-2 runs

/// Every locked version of the crate `name`, in the order of the lock text.
fn locked_versions(lock: &str, name: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut current: Option<&str> = None;
    for line in lock.lines() {
        if line == "[[package]]" {
            current = None;
        } else if let Some(n) = line
            .strip_prefix("name = \"")
            .and_then(|r| r.strip_suffix('"'))
        {
            current = Some(n);
        } else if let Some(v) = line
            .strip_prefix("version = \"")
            .and_then(|r| r.strip_suffix('"'))
            && current == Some(name)
        {
            found.push(v.to_owned());
        }
    }
    found
}

fn git_version(text: &str) -> Result<(u32, u32, u32), String> {
    let parts: Vec<&str> = text.split('.').collect();
    let [major, minor, patch] = parts[..] else {
        return Err(format!("git version '{text}' is not major.minor.patch"));
    };
    let number = |p: &str| {
        p.parse::<u32>()
            .map_err(|_| format!("git version '{text}' is not numbers"))
    };
    Ok((number(major)?, number(minor)?, number(patch)?))
}

/// `needle` stands in `text` as a whole version: not inside a longer number or a longer dotted version.
fn holds_version(text: &str, needle: &str) -> bool {
    text.match_indices(needle).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = &text[at + needle.len()..];
        let mut next = after.chars();
        let first = next.next();
        before.is_none_or(|c| !c.is_ascii_digit() && c != '.')
            && first.is_none_or(|c| !c.is_ascii_digit())
            && !(first == Some('.') && next.next().is_some_and(|c| c.is_ascii_digit()))
    })
}

fn text_field<'a>(object: &'a Value, name: &str, whose: &str) -> Result<&'a str, String> {
    object[name]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("{whose} has no text in '{name}'"))
}

fn date_field(object: &Value, whose: &str) -> Result<(), String> {
    let date = text_field(object, "date", whose)?;
    let digits = |s: &str, n: usize| s.len() == n && s.chars().all(|c| c.is_ascii_digit());
    match date.split('-').collect::<Vec<_>>()[..] {
        [y, m, d] if digits(y, 4) && digits(m, 2) && digits(d, 2) => Ok(()),
        _ => Err(format!("{whose} has the date '{date}', not YYYY-MM-DD")),
    }
}

/// 12E-18: for every locked pair of `gix-ignore` and `gix-glob`, the data file has a run with a git older than the
/// reference and one with a git newer than it (numbers are compared, so no entry says "older" or "newer"), and the
/// document that a run names holds both crate versions and the version of git.
fn check_records(
    lock: &str,
    records: &Value,
    document: &dyn Fn(&str) -> Option<String>,
) -> Result<(), String> {
    let reference = &records["reference"];
    let reference_git = git_version(text_field(reference, "git", "the reference")?)?;
    date_field(reference, "the reference")?;
    text_field(reference, "where", "the reference")?;
    text_field(reference, "document", "the reference")?;
    let runs = records["runs"]
        .as_array()
        .ok_or("the data file has no list 'runs'")?;
    let mut parsed = Vec::new();
    for (n, run) in runs.iter().enumerate() {
        let whose = format!("run {n}");
        date_field(run, &whose)?;
        text_field(run, "where", &whose)?;
        let git = text_field(run, "git", &whose)?;
        parsed.push((
            text_field(run, "gix-ignore", &whose)?,
            text_field(run, "gix-glob", &whose)?,
            git,
            git_version(git)?,
            text_field(run, "document", &whose)?,
        ));
    }
    let ignores = locked_versions(lock, "gix-ignore");
    let globs = locked_versions(lock, "gix-glob");
    if ignores.is_empty() || globs.is_empty() {
        return Err("Cargo.lock does not lock both gix-ignore and gix-glob".to_owned());
    }
    for ignore in &ignores {
        for glob in &globs {
            let (mut older, mut newer) = (false, false);
            for (run_ignore, run_glob, git_text, git, doc) in &parsed {
                if run_ignore != ignore || run_glob != glob {
                    continue;
                }
                let text = document(doc).ok_or_else(|| format!("the document {doc} is missing"))?;
                for needle in [ignore.as_str(), glob.as_str(), git_text] {
                    if !holds_version(&text, needle) {
                        return Err(format!("the document {doc} does not hold {needle}"));
                    }
                }
                older |= *git < reference_git;
                newer |= *git > reference_git;
            }
            if !older || !newer {
                return Err(format!(
                    "gix-ignore {ignore} with gix-glob {glob}: no run with a git older than the reference, or none newer (older {older}, newer {newer})"
                ));
            }
        }
    }
    Ok(())
}

fn real_document(path: &str) -> Option<String> {
    fs::read_to_string(repo_root().join(path)).ok()
}

fn real_records() -> Value {
    serde_json::from_str(&read("crates/wb-acceptance/tests/data/ignore-crates.json"))
        .expect("ignore-crates.json is JSON")
}

#[test]
fn t12e18_every_locked_pair_has_an_older_and_a_newer_run() {
    check_records(&read("Cargo.lock"), &real_records(), &real_document)
        .unwrap_or_else(|why| panic!("12E-18: {why}"));
}

#[test]
fn t12e18_a_changed_lock_fails() {
    let lock = read("Cargo.lock");
    let records = real_records();
    let ok = |lock: &str| check_records(lock, &records, &real_document);
    assert!(ok(&lock).is_ok());
    let ignore = lock.replacen(
        "name = \"gix-ignore\"\nversion = \"0.24.1\"",
        "name = \"gix-ignore\"\nversion = \"0.25.0\"",
        1,
    );
    assert_ne!(ignore, lock, "the fixture must change the lock");
    assert!(ok(&ignore).is_err(), "a new gix-ignore needs new runs");
    let glob = lock.replacen(
        "name = \"gix-glob\"\nversion = \"0.29.1\"",
        "name = \"gix-glob\"\nversion = \"0.30.0\"",
        1,
    );
    assert_ne!(glob, lock);
    assert!(ok(&glob).is_err(), "a new gix-glob needs new runs");
    let second = format!("{lock}\n[[package]]\nname = \"gix-glob\"\nversion = \"0.31.0\"\n");
    assert!(
        ok(&second).is_err(),
        "a second locked version needs its own runs"
    );
    assert!(ok("[[package]]\nname = \"other\"\nversion = \"1.0.0\"\n").is_err());
}

#[test]
fn t12e18_a_removed_or_changed_record_fails() {
    let lock = read("Cargo.lock");
    let records = real_records();
    let runs = records["runs"].as_array().expect("runs").len();
    assert!(runs >= 2);
    let ok = |records: &Value| check_records(&lock, records, &real_document);
    for gone in 0..runs {
        let mut cut = records.clone();
        cut["runs"].as_array_mut().expect("runs").remove(gone);
        assert!(ok(&cut).is_err(), "the check passes without run {gone}");
    }
    let mut none = records.clone();
    none["runs"] = Value::Array(Vec::new());
    assert!(ok(&none).is_err());
    // a run with the reference version is neither older nor newer
    for (n, run) in records["runs"].as_array().expect("runs").iter().enumerate() {
        let mut same = records.clone();
        same["runs"][n]["git"] = Value::String("2.54.0".to_owned());
        assert!(
            ok(&same).is_err(),
            "run {n} of git {} counts although it is the reference",
            run["git"]
        );
    }
    // the reference moves: every run is then on one side
    for reference in ["2.40.0", "2.99.0"] {
        let mut moved = records.clone();
        moved["reference"]["git"] = Value::String(reference.to_owned());
        assert!(ok(&moved).is_err(), "reference {reference}");
    }
    // a field goes
    for field in ["gix-ignore", "gix-glob", "git", "date", "where", "document"] {
        let mut cut = records.clone();
        cut["runs"][0].as_object_mut().expect("run").remove(field);
        assert!(ok(&cut).is_err(), "run 0 without '{field}'");
    }
    for field in ["git", "date", "where", "document"] {
        let mut cut = records.clone();
        cut["reference"]
            .as_object_mut()
            .expect("reference")
            .remove(field);
        assert!(ok(&cut).is_err(), "the reference without '{field}'");
    }
    let mut bad_date = records.clone();
    bad_date["runs"][0]["date"] = Value::String("yesterday".to_owned());
    assert!(ok(&bad_date).is_err());
    let mut no_reference = records.clone();
    no_reference
        .as_object_mut()
        .expect("root")
        .remove("reference");
    assert!(ok(&no_reference).is_err());
}

#[test]
fn t12e18_the_named_document_must_hold_both_crates_and_the_git_version() {
    let lock = read("Cargo.lock");
    let records = real_records();
    for run in records["runs"].as_array().expect("runs") {
        let doc = run["document"].as_str().expect("document");
        let text = real_document(doc).expect("the document exists");
        for needle in [
            run["gix-ignore"].as_str().expect("ignore"),
            run["gix-glob"].as_str().expect("glob"),
            run["git"].as_str().expect("git"),
        ] {
            let without = text.replace(needle, "x.y");
            let fewer = |path: &str| {
                (path == doc)
                    .then(|| without.clone())
                    .or_else(|| real_document(path))
            };
            assert!(
                check_records(&lock, &records, &fewer).is_err(),
                "{doc} without {needle} is accepted"
            );
        }
        let gone = |path: &str| (path != doc).then(|| real_document(path)).flatten();
        assert!(
            check_records(&lock, &records, &gone).is_err(),
            "{doc} missing is accepted"
        );
    }
    // a version inside a longer one is no match
    assert!(holds_version("git 2.47.3.", "2.47.3"));
    assert!(!holds_version("git 12.47.3", "2.47.3"));
    assert!(!holds_version("git 2.47.31", "2.47.3"));
    assert!(!holds_version("git 2.47.3.1", "2.47.3"));
}

// ---------------------------------------------------------------- 12E-21: the operator text

const DISABLED: &str = "## Disable a node: what stays on the machine";
const STOLEN: &str = "## A stolen or copied node identity";
const TRACES: &str = "### Traces";

const NEEDS_DISABLED: &[Need] = &[
    Need {
        label: "stop the service",
        words: &["stop the service"],
    },
    Need {
        label: "no wb-worker or agent process left",
        words: &["`wb-worker`", "agent process", "left"],
    },
    Need {
        label: "delete work/",
        words: &["delete", "`work/`"],
    },
    Need {
        label: "disable the system unit",
        words: &["systemctl disable wb-daemon"],
    },
    Need {
        label: "disable the user unit",
        words: &["systemctl --user disable wb-daemon"],
    },
    Need {
        label: "no start at boot",
        words: &["start again at", "boot"],
    },
    Need {
        label: "disabled in the control plane",
        words: &["control plane"],
    },
];
/// The steps of text 2: disable first; then rotate and enroll again (rotate does not wait for the enrollment); the
/// node is enabled only after the new enrollment.
const NEEDS_STEPS: &[Need] = &[
    Need {
        label: "disable the node in the control plane",
        words: &["disable the node", "control plane"],
    },
    Need {
        label: "rotate the provider key",
        words: &["rotate", "provider key", "do not wait"],
    },
    Need {
        label: "enroll again",
        words: &["enroll", "--force", "re-enrollment token"],
    },
    Need {
        label: "enable only after the new enrollment",
        words: &[
            "enable the node only after",
            "disabled node disabled",
            "activated",
        ],
    },
];
/// Text 3: the four traces, each with what it means.
const NEEDS_TRACES: &[Need] = &[
    Need {
        label: "node.quarantine_flood",
        words: &["`node.quarantine_flood`", "1,000", "placeholder"],
    },
    Need {
        label: "event.integrity",
        words: &["`event.integrity`", "stored"],
    },
    Need {
        label: "secret.denied",
        words: &["`secret.denied`", "real daemon", "refused"],
    },
    Need {
        label: "node.cert_renewed",
        words: &["`node.cert_renewed`", "nobody asked"],
    },
];

fn disabled_missing(readme: &str) -> Vec<&'static str> {
    match section(readme, DISABLED) {
        Some(text) => missing(&blocks(text), NEEDS_DISABLED),
        None => vec!["the section"],
    }
}

/// What the steps lack, and whether they come in the order that the text needs.
fn steps_problems(blocks: &[String]) -> Vec<String> {
    let mut problems: Vec<String> = missing(blocks, NEEDS_STEPS)
        .into_iter()
        .map(|label| format!("missing: {label}"))
        .collect();
    let at: Vec<Option<usize>> = NEEDS_STEPS.iter().map(|n| find(blocks, n)).collect();
    if let [Some(disable), Some(rotate), Some(enroll), Some(enable)] = at[..]
        && !(disable < rotate && disable < enroll && enroll < enable)
    {
        problems.push(
            "the steps are not in the order: disable first, enable after the new enrollment"
                .to_owned(),
        );
    }
    problems
}

fn traces_problems(blocks: &[String]) -> Vec<String> {
    missing(blocks, NEEDS_TRACES)
        .into_iter()
        .map(|label| format!("missing trace: {label}"))
        .collect()
}

/// What the text of the stolen identity lacks: the three steps in this order, and the four traces in its part "Traces".
fn stolen_problems(readme: &str) -> Vec<String> {
    let Some(text) = section(readme, STOLEN) else {
        return vec![format!("no section '{STOLEN}'")];
    };
    let mut problems = steps_problems(&blocks(text));
    match section(text, TRACES) {
        None => problems.push(format!("no part '{TRACES}'")),
        Some(traces) => problems.extend(traces_problems(&blocks(traces))),
    }
    problems
}

#[test]
fn t12e21_the_text_of_a_disabled_node_holds_its_three_elements() {
    let readme = read("deploy/README.md");
    assert_eq!(disabled_missing(&readme), Vec::<&str>::new());
    let text = section(&readme, DISABLED).expect("the section of a disabled node");
    assert!(
        !text.contains(STOLEN),
        "the section must end at the next heading of its level"
    );
}

#[test]
fn t12e21_removing_an_element_of_a_disabled_node_fails() {
    let readme = read("deploy/README.md");
    let b = blocks(section(&readme, DISABLED).expect("section"));
    let uncaught = uncaught_removals(&b, NEEDS_DISABLED, |m| {
        missing(m, NEEDS_DISABLED).is_empty()
    });
    assert_eq!(uncaught, Vec::<String>::new());
    assert!(
        !disabled_missing("## Disable a node: what stays on the machine\n\nnothing\n").is_empty()
    );
    assert!(!disabled_missing("# no section\n").is_empty());
    // the words of another section do not count
    let elsewhere = format!(
        "{DISABLED}\n\nnothing here\n\n## Other\n\nstop the service, `wb-worker` agent process left, delete `work/`\n"
    );
    assert!(!disabled_missing(&elsewhere).is_empty());
}

#[test]
fn t12e21_the_text_of_a_stolen_identity_holds_three_steps_and_four_traces() {
    let readme = read("deploy/README.md");
    assert_eq!(stolen_problems(&readme), Vec::<String>::new());
    let text = section(&readme, STOLEN).expect("section");
    assert!(
        !text.contains("## Backup") && !text.contains("## Data licence"),
        "the section must end at the next heading of its level, not at its own"
    );
    assert!(
        text.contains(TRACES),
        "text 3 is the part 'Traces' of this section"
    );
}

#[test]
fn t12e21_removing_a_step_or_a_trace_fails() {
    let readme = read("deploy/README.md");
    let text = section(&readme, STOLEN).expect("section");
    let steps = blocks(text);
    let uncaught = uncaught_removals(&steps, NEEDS_STEPS, |m| steps_problems(m).is_empty());
    assert_eq!(uncaught, Vec::<String>::new());
    let traces = blocks(section(text, TRACES).expect("traces"));
    let uncaught = uncaught_removals(&traces, NEEDS_TRACES, |m| traces_problems(m).is_empty());
    assert_eq!(uncaught, Vec::<String>::new());
    // the order: swap the first and the last step, and the enrollment and the enabling
    for (x, y) in [(0, 3), (2, 3)] {
        let mut swapped = steps.clone();
        let first = find(&swapped, &NEEDS_STEPS[x]).expect("a step");
        let last = find(&swapped, &NEEDS_STEPS[y]).expect("a step");
        swapped.swap(first, last);
        assert!(
            !steps_problems(&swapped).is_empty(),
            "the order of steps {x} and {y} is not checked"
        );
    }
    // the part "Traces" must exist, and the section must exist
    assert!(
        stolen_problems(&readme.replace("### Traces", "### Notes"))
            .iter()
            .any(|p| p.contains("Traces"))
    );
    assert!(!stolen_problems("# nothing\n").is_empty());
}

#[test]
fn t12e21_the_section_of_a_stolen_identity_does_not_run_to_the_end_of_the_file() {
    // the review found a finder that took its own heading as the next one: text after the section must not count
    let readme = read("deploy/README.md");
    let text = section(&readme, STOLEN).expect("section");
    let after = readme.split(STOLEN).nth(1).expect("the rest");
    assert!(
        after.len() > text.len(),
        "the README goes on after the section"
    );
    let appended = format!("{STOLEN}\n\nnothing\n\n## Other\n\n{text}\n");
    assert!(
        !stolen_problems(&appended).is_empty(),
        "the elements after the end of the section must not satisfy it"
    );
}

/// The names of audit records in backticks: `word.word` with lower case letters and `_`.
fn trace_names(text: &str) -> Vec<String> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .filter(|s| {
            let mut parts = s.split('.');
            let (a, b, rest) = (parts.next(), parts.next(), parts.next());
            let word = |w: Option<&str>| {
                w.is_some_and(|w| {
                    !w.is_empty() && w.chars().all(|c| c.is_ascii_lowercase() || c == '_')
                })
            };
            word(a) && word(b) && rest.is_none()
        })
        .map(str::to_owned)
        .collect()
}

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// A name stands in `docs/p0/08` or in the code of a crate (`crates/*/src`, not the tests: a test file cannot vouch for itself).
fn trace_exists(name: &str) -> bool {
    if read("docs/p0/08-security-sandbox.md").contains(name) {
        return true;
    }
    let mut files = Vec::new();
    for krate in fs::read_dir(repo_root().join("crates"))
        .expect("crates")
        .flatten()
    {
        rust_sources(&krate.path().join("src"), &mut files);
    }
    files
        .iter()
        .any(|f| fs::read_to_string(f).is_ok_and(|t| t.contains(name)))
}

#[test]
fn t12e21_every_trace_that_the_text_names_exists_in_the_design_or_the_code() {
    let readme = read("deploy/README.md");
    let traces = section(section(&readme, STOLEN).expect("section"), TRACES).expect("traces");
    let names = trace_names(traces);
    for required in [
        "node.quarantine_flood",
        "event.integrity",
        "secret.denied",
        "node.cert_renewed",
    ] {
        assert!(
            names.iter().any(|n| n == required),
            "the text does not name {required}: {names:?}"
        );
    }
    for name in &names {
        assert!(
            trace_exists(name),
            "the text names `{name}`, which is in neither docs/p0/08 nor the code"
        );
    }
    // the control: a name that nobody wrote
    assert!(!trace_exists("node.made_up_trace_of_this_test"));
    assert_eq!(
        trace_names("a `x.y` and `a.b.c` and `wb-daemon` and `work/` and `Node.Up`"),
        ["x.y"]
    );
}

// ---------------------------------------------------------------- 12E-20: the option of the sandbox scripts

const OPTION: &str = "this-machine-may-be-changed";
const SANDBOX_SECTION: &str = "## Running the sandbox scripts on a machine that is not hosted";

/// What the section of the operator text must name (T13): each setting, the hosts file, and the steps after a kill.
const NEEDS_SANDBOX_SECTION: &[Need] = &[
    Need {
        label: "the variable and its value",
        words: &["WB_SANDBOX_CHECK_MACHINE=this-machine-may-be-changed"],
    },
    Need {
        label: "ptrace_scope",
        words: &["kernel.yama.ptrace_scope=0"],
    },
    Need {
        label: "port start",
        words: &["net.ipv4.ip_unprivileged_port_start=80"],
    },
    Need {
        label: "user namespaces",
        words: &["user.max_user_namespaces=0"],
    },
    Need {
        label: "the address on lo",
        words: &["169.254.169.254", "`lo`"],
    },
    Need {
        label: "the address of the DNS test on lo (sandbox-check.sh)",
        words: &["198.51.100.53/32", "t12e07p_"],
    },
    Need {
        label: "the port setting 53 (sandbox-check.sh)",
        words: &["net.ipv4.ip_unprivileged_port_start=53"],
    },
    Need {
        label: "the DNS test of container-check.sh: address and port setting 53",
        words: &[
            "t12e07k_",
            "198.51.100.53/32",
            "ip_unprivileged_port_start` to `53`",
        ],
    },
    Need {
        label: "the host names a.z and b.z",
        words: &[
            "a.z<32 hex digits>.test",
            "b.z<32 hex digits>.test",
            "[ab]\\.z[0-9a-f]\\{32\\}\\.test",
        ],
    },
    Need {
        label: "mounts and the profile",
        words: &["mounts", "apparmor profile"],
    },
    Need {
        label: "/etc/hosts lines",
        words: &["/etc/hosts", "h<32 hex digits>.test"],
    },
    Need {
        label: "NOT RESTORED",
        words: &["`NOT RESTORED`"],
    },
    Need {
        label: "restart the machine",
        words: &["restart the machine", "sysctl"],
    },
    Need {
        label: "clean /etc/hosts by hand",
        words: &["restart does not clean `/etc/hosts`", "sudo sed -i"],
    },
    Need {
        label: "delete both programs after a kill -9",
        words: &[
            "`kill -9`",
            "sudo rm -f /usr/local/bin/wb-daemon /usr/local/bin/wb-worker",
        ],
    },
    Need {
        label: "the release build again",
        words: &["install the release build again"],
    },
    Need {
        label: "no program stays",
        words: &["neither program installed"],
    },
    Need {
        label: "session manager restart",
        words: &["restarts the session manager", "lingering"],
    },
    Need {
        label: "run it from SSH or a text console",
        words: &["ssh", "text console"],
    },
    Need {
        label: "units of other accounts",
        words: &["units of other accounts are not seen"],
    },
    Need {
        label: "docker restart and dead proxy",
        words: &["restarts docker", "wb-marker.conf", "points nowhere"],
    },
];

#[test]
fn t12e20_the_operator_text_names_every_setting_and_the_steps_after_a_kill() {
    let readme = read("deploy/README.md");
    let text = section(&readme, SANDBOX_SECTION).expect("the section of T13");
    let b = blocks(text);
    assert_eq!(missing(&b, NEEDS_SANDBOX_SECTION), Vec::<&str>::new());
    assert!(
        !text.contains("## Disable a node"),
        "the section ends at the next heading of its level"
    );
    let uncaught = uncaught_removals(&b, NEEDS_SANDBOX_SECTION, |m| {
        missing(m, NEEDS_SANDBOX_SECTION).is_empty()
    });
    assert_eq!(uncaught, Vec::<String>::new());
    assert!(section("# nothing\n", SANDBOX_SECTION).is_none());
}

/// The text without every line that holds `word`: a private copy in memory, never the file.
fn without_lines_with(text: &str, word: &str) -> String {
    text.lines()
        .filter(|l| !l.contains(word))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn t12e20_the_text_check_notices_a_removed_sentence_about_the_address_the_port_or_the_names() {
    let readme = read("deploy/README.md");
    let text = section(&readme, SANDBOX_SECTION).expect("the section of T13");
    assert!(missing(&blocks(text), NEEDS_SANDBOX_SECTION).is_empty());
    // The sentences that name the address, the port setting and the names are cut from a copy.
    for (word, labels) in [
        (
            "198.51.100.53/32",
            &[
                "the address of the DNS test on lo (sandbox-check.sh)",
                "the DNS test of container-check.sh: address and port setting 53",
            ][..],
        ),
        (
            "ip_unprivileged_port_start=53",
            &["the port setting 53 (sandbox-check.sh)"][..],
        ),
        (
            "ip_unprivileged_port_start` to `53`",
            &["the DNS test of container-check.sh: address and port setting 53"][..],
        ),
        ("a.z<32 hex digits>", &["the host names a.z and b.z"][..]),
    ] {
        let cut = without_lines_with(text, word);
        assert_ne!(cut, text, "no line holds '{word}'");
        let gone = missing(&blocks(&cut), NEEDS_SANDBOX_SECTION);
        for label in labels {
            assert!(
                gone.contains(label),
                "'{label}' not noticed without '{word}': {gone:?}"
            );
        }
    }
    // The same function on a text that never had the sentences.
    let bare = "## Running the sandbox scripts on a machine that is not hosted\n\n- It sets `net.ipv4.ip_unprivileged_port_start=80`.\n";
    let gone = missing(&blocks(bare), NEEDS_SANDBOX_SECTION);
    for label in [
        "the address of the DNS test on lo (sandbox-check.sh)",
        "the port setting 53 (sandbox-check.sh)",
        "the host names a.z and b.z",
    ] {
        assert!(gone.contains(&label), "{label}: {gone:?}");
    }
}

/// The stand-ins of one machine, in a folder of its own. Nothing here reaches the real `sudo`, `systemctl` or `cargo`.
struct Machine {
    dir: PathBuf,
    /// `XDG_RUNTIME_DIR` of a user manager that runs, and the home that holds a user unit file.
    runtime: Option<PathBuf>,
    home: Option<PathBuf>,
}

static MACHINES: AtomicUsize = AtomicUsize::new(0);

struct Kind<'a> {
    user: &'a str,
    uid: &'a str,
    system: &'a str,
    /// Exit code of the stand-in `sudo`.
    sudo: i32,
    /// Body of the stand-in `systemctl` for its two allowed calls: (the system manager, `--global is-enabled`).
    systemctl: (&'a str, &'a str),
    /// Exit code of the stand-in `pgrep`: 0 means a process runs.
    pgrep: i32,
    /// A user manager that runs (a socket at `$XDG_RUNTIME_DIR/systemd/private`) and what its `show` says.
    user_manager: Option<&'a str>,
    /// A unit file of the user in `~/.config/systemd/user`.
    user_unit_file: bool,
}

const NORMAL: Kind = Kind {
    user: "alice",
    uid: "4242",
    system: "Linux",
    sudo: 1,
    systemctl: ("exit 1", "exit 1"),
    pgrep: 1,
    user_manager: None,
    user_unit_file: false,
};

impl Machine {
    fn new(kind: &Kind) -> Machine {
        let n = MACHINES.fetch_add(1, Ordering::Relaxed);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("t12e20-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).expect("the folder of the stand-ins");
        // a socket path is short: the limit of `sun_path` is 104 bytes on macOS
        let runtime = kind.user_manager.map(|_| {
            let runtime = PathBuf::from(format!("/tmp/we-{}-{n}", std::process::id()));
            fs::create_dir_all(runtime.join("systemd")).expect("the runtime folder");
            drop(
                std::os::unix::net::UnixListener::bind(runtime.join("systemd/private"))
                    .expect("a socket"),
            );
            runtime
        });
        let home = kind.user_unit_file.then(|| {
            let unit = dir.join("home/.config/systemd/user");
            fs::create_dir_all(&unit).expect("the user unit folder");
            fs::write(unit.join("wb-daemon.service"), "[Service]\n").expect("a unit file");
            dir.join("home")
        });
        let machine = Machine { dir, runtime, home };
        let log = |name: &str| machine.dir.join(name).display().to_string();
        machine.shim("id", &format!("case \"$1\" in -un) echo {};; -u) echo {};; -g) echo {};; *) echo 'uid={}({})';; esac\n", kind.user, kind.uid, kind.uid, kind.uid, kind.user));
        machine.shim(
            "uname",
            &format!(
                "case \"$1\" in -s) echo '{}';; *) echo '{} 1 1 x';; esac\n",
                kind.system, kind.system
            ),
        );
        machine.shim(
            "sudo",
            &format!("echo \"$*\" >>{}\nexit {}\n", log("sudo.log"), kind.sudo),
        );
        machine.shim(
            "pgrep",
            &format!("echo \"$*\" >>{}\nexit {}\n", log("pgrep.log"), kind.pgrep),
        );
        machine.shim(
            "systemctl",
            &format!(
                "echo \"$*\" >>{}\ncase \"$*\" in\n  '--system show -p LoadState,ActiveState,UnitFileState wb-daemon') {} ;;\n  '--user show -p LoadState,ActiveState,UnitFileState wb-daemon') {} ;;\n  '--global is-enabled wb-daemon') {} ;;\n  *) echo \"unexpected: $*\" >&2; exit 3 ;;\nesac\n",
                log("systemctl.log"),
                kind.systemctl.0,
                kind.user_manager.unwrap_or("exit 1"),
                kind.systemctl.1
            ),
        );
        // an old git ends container-check.sh before it makes anything, on every machine
        machine.shim("git", "echo 'git version 2.30.0'\n");
        for name in ["cargo", "docker", "podman", "loginctl", "rustup"] {
            machine.shim(
                name,
                &format!("echo \"{name} $*\" >>{}\nexit 1\n", log("forbidden.log")),
            );
        }
        machine
    }

    fn shim(&self, name: &str, body: &str) {
        let path = self.dir.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}")).expect("a stand-in");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("its mode");
    }

    fn log(&self, name: &str) -> String {
        fs::read_to_string(self.dir.join(name)).unwrap_or_default()
    }

    /// Runs a script of `scripts/` with an empty environment: the stand-ins first on `PATH`, the option as given.
    fn run(&self, script: &str, option: Option<&str>) -> (Option<i32>, String) {
        // the stand-ins must be what the script finds: `sudo` (and the rest) resolve inside the folder of this machine
        for name in ["sudo", "systemctl", "pgrep", "id", "uname", "cargo"] {
            let found = Command::new("/bin/sh")
                .args(["-c", &format!("command -v {name}")])
                .env_clear()
                .env("PATH", format!("{}:/usr/bin:/bin", self.dir.display()))
                .output()
                .expect("sh");
            assert_eq!(
                String::from_utf8_lossy(&found.stdout).trim(),
                self.dir.join(name).display().to_string(),
                "`{name}` does not resolve to the stand-in: a real one could be reached"
            );
        }
        let mut command = Command::new("/bin/bash");
        command
            .arg(repo_root().join("scripts").join(script))
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", self.dir.display()))
            .current_dir(&self.dir)
            .stdin(Stdio::null());
        if let Some(value) = option {
            command.env("WB_SANDBOX_CHECK_MACHINE", value);
        }
        if let Some(runtime) = &self.runtime {
            command.env("XDG_RUNTIME_DIR", runtime);
        }
        if let Some(home) = &self.home {
            command.env("HOME", home);
        }
        let out = command.output().expect("bash");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text)
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
        if let Some(runtime) = &self.runtime {
            let _ = fs::remove_dir_all(runtime);
        }
    }
}

const SCRIPTS: [&str; 2] = ["sandbox-check.sh", "container-check.sh"];

fn assert_refused(what: &str, (code, out): &(Option<i32>, String)) {
    assert_eq!(*code, Some(1), "{what}: {out}");
    assert!(out.contains("refusing to run"), "{what}: {out}");
}

#[test]
fn t12e20_without_the_right_option_both_scripts_refuse_and_never_call_sudo() {
    let values: [Option<&str>; 11] = [
        None,
        Some("1"),
        Some(""),
        Some("this-machine-may-be-changed "),
        Some(" this-machine-may-be-changed"),
        Some("this-machine"),
        Some("this-machine-may-be-changed-too"),
        Some("THIS-MACHINE-MAY-BE-CHANGED"),
        Some("this-machine-may-be-changed\n"),
        Some("yes"),
        Some("this-machine-may-be-changed;"),
    ];
    for script in SCRIPTS.iter().chain(["service-check.sh"].iter()) {
        for value in values {
            let machine = Machine::new(&NORMAL);
            let what = format!("{script} with {value:?}");
            assert_refused(&what, &machine.run(script, value));
            assert_eq!(machine.log("sudo.log"), "", "{what}: sudo was called");
            assert_eq!(machine.log("forbidden.log"), "", "{what}");
        }
    }
}

#[test]
fn t12e20_the_right_option_passes_the_guard_and_ends_at_sudo() {
    for script in SCRIPTS {
        let machine = Machine::new(&NORMAL);
        let (code, out) = machine.run(script, Some(OPTION));
        assert_eq!(code, Some(1), "{script}: {out}");
        assert!(
            out.contains("sudo needs a password"),
            "{script} did not reach the check of sudo: {out}"
        );
        assert!(!out.contains("refusing to run"), "{script}: {out}");
        assert_eq!(
            machine.log("sudo.log"),
            "-n true\n",
            "{script}: the only call of sudo is `sudo -n true`"
        );
        assert_eq!(machine.log("forbidden.log"), "", "{script}");
        assert_eq!(machine.log("systemctl.log"), "", "{script}");
    }
}

#[test]
fn t12e20_the_right_option_is_refused_on_another_system_and_as_root() {
    let other_systems = [
        Kind {
            system: "Darwin",
            ..NORMAL
        },
        Kind {
            system: "linux",
            ..NORMAL
        },
        Kind {
            system: "Linux ",
            ..NORMAL
        },
    ];
    let roots = [
        Kind {
            user: "root",
            uid: "0",
            ..NORMAL
        },
        Kind { uid: "0", ..NORMAL },
    ];
    for kind in other_systems.iter().chain(roots.iter()) {
        for script in SCRIPTS.iter().chain(["service-check.sh"].iter()) {
            let machine = Machine::new(kind);
            let what = format!(
                "{script} as {} uid {} on {}",
                kind.user, kind.uid, kind.system
            );
            assert_refused(&what, &machine.run(script, Some(OPTION)));
            assert_eq!(machine.log("sudo.log"), "", "{what}");
        }
    }
}

#[test]
fn t12e20_service_check_refuses_with_the_option_and_the_hosted_variables_alone() {
    // `service-check.sh` has no option; the variable of the other scripts does nothing there
    let machine = Machine::new(&NORMAL);
    assert_refused(
        "service-check.sh",
        &machine.run("service-check.sh", Some(OPTION)),
    );
    assert_eq!(machine.log("sudo.log"), "");
}

const LOADED_INACTIVE_DISABLED: &str =
    "printf 'LoadState=loaded\\nActiveState=inactive\\nUnitFileState=disabled\\n'";
const NOT_FOUND: &str = "printf 'LoadState=not-found\\nActiveState=inactive\\nUnitFileState=\\n'";
const GLOBAL_NOT_FOUND: &str = "echo 'Failed to get unit file state for wb-daemon.service: No such file or directory' >&2; exit 1";

#[test]
fn t12e20_a_unit_that_is_not_stopped_and_disabled_is_refused_and_nothing_is_changed() {
    let sudo_ok = Kind { sudo: 0, ..NORMAL };
    // (what the system manager says, what --global says, the part of the refusal that names the reason)
    let cases: [(&str, &str, &str, &str); 7] = [
        (
            "activating",
            "printf 'LoadState=loaded\\nActiveState=activating\\nUnitFileState=disabled\\n'",
            GLOBAL_NOT_FOUND,
            "activating",
        ),
        (
            "active",
            "printf 'LoadState=loaded\\nActiveState=active\\nUnitFileState=disabled\\n'",
            GLOBAL_NOT_FOUND,
            "is active",
        ),
        (
            "inactive but enabled",
            "printf 'LoadState=loaded\\nActiveState=inactive\\nUnitFileState=enabled\\n'",
            GLOBAL_NOT_FOUND,
            "is 'enabled'",
        ),
        (
            "inactive but static",
            "printf 'LoadState=loaded\\nActiveState=inactive\\nUnitFileState=static\\n'",
            GLOBAL_NOT_FOUND,
            "is 'static'",
        ),
        (
            "a failed query",
            "echo 'Failed to connect to bus' >&2; exit 1",
            GLOBAL_NOT_FOUND,
            "query of the unit wb-daemon in the --system manager failed",
        ),
        (
            "an answer that cannot be read",
            "echo nothing useful",
            GLOBAL_NOT_FOUND,
            "cannot be read",
        ),
        (
            "enabled for every user",
            NOT_FOUND,
            "echo enabled",
            "--global is-enabled wb-daemon says 'enabled'",
        ),
    ];
    for script in SCRIPTS {
        for (name, system, global, reason) in cases {
            let machine = Machine::new(&Kind {
                systemctl: (system, global),
                ..sudo_ok
            });
            let (code, out) = machine.run(script, Some(OPTION));
            let what = format!("{script}, unit {name}");
            assert_eq!(code, Some(1), "{what}: {out}");
            assert!(
                out.contains(reason),
                "{what}: expected '{reason}' in: {out}"
            );
            assert!(
                !out.contains("refusing to run"),
                "{what} was refused by the guard, not by the unit check: {out}"
            );
            assert_eq!(
                machine.log("sudo.log"),
                "-n true\n",
                "{what}: the only call of sudo is `sudo -n true`"
            );
            assert_eq!(machine.log("forbidden.log"), "", "{what}");
            assert_eq!(
                machine.log("pgrep.log"),
                "",
                "{what}: a process was asked for before the unit was refused"
            );
            for call in machine.log("systemctl.log").lines() {
                assert!(
                    call == "--system show -p LoadState,ActiveState,UnitFileState wb-daemon"
                        || call == "--global is-enabled wb-daemon",
                    "{what}: the script must only ask, never change a unit: systemctl {call}"
                );
            }
        }
    }
}

#[test]
fn t12e20_a_failing_pgrep_and_an_active_unit_that_is_not_found_are_refused() {
    let found = Kind {
        sudo: 0,
        systemctl: (NOT_FOUND, GLOBAL_NOT_FOUND),
        ..NORMAL
    };
    let active = "printf 'LoadState=not-found\\nActiveState=active\\nUnitFileState=\\n'";
    for script in SCRIPTS {
        // only exit code 1 of pgrep passes the check; any other code refuses
        for code in [2, 127] {
            let machine = Machine::new(&Kind {
                pgrep: code,
                ..found
            });
            let (rc, out) = machine.run(script, Some(OPTION));
            assert_eq!(rc, Some(1), "{script}, pgrep {code}: {out}");
            assert!(
                out.contains("pgrep failed"),
                "{script}, pgrep {code}: {out}"
            );
            assert_eq!(machine.log("sudo.log"), "-n true\n", "{script}");
        }
        // ActiveState counts also when the unit is not found
        let machine = Machine::new(&Kind {
            systemctl: (active, GLOBAL_NOT_FOUND),
            ..found
        });
        let (rc, out) = machine.run(script, Some(OPTION));
        assert_eq!(rc, Some(1), "{script}: {out}");
        assert!(out.contains("is active, not inactive"), "{script}: {out}");
        assert_eq!(machine.log("pgrep.log"), "", "{script}");
    }
}

#[test]
fn t12e20_a_stopped_and_disabled_unit_passes_and_a_running_process_is_refused() {
    // the control of the cases above: these answers pass the unit check, and the script goes on to the next refusal
    let controls = [
        ("not found", NOT_FOUND, GLOBAL_NOT_FOUND),
        (
            "inactive and disabled",
            LOADED_INACTIVE_DISABLED,
            "echo disabled; exit 1",
        ),
        (
            "failed and masked",
            "printf 'LoadState=masked\\nActiveState=failed\\nUnitFileState=masked\\n'",
            "echo masked; exit 1",
        ),
    ];
    for script in SCRIPTS {
        for (name, system, global) in controls {
            let machine = Machine::new(&Kind {
                sudo: 0,
                systemctl: (system, global),
                pgrep: 0,
                ..NORMAL
            });
            let (code, out) = machine.run(script, Some(OPTION));
            assert_eq!(code, Some(1), "{script}, unit {name}: {out}");
            assert!(
                out.contains("a process named wb-daemon is running"),
                "{script}, unit {name}: {out}"
            );
            assert_eq!(
                machine.log("sudo.log"),
                "-n true\n",
                "{script}, unit {name}"
            );
            assert_eq!(machine.log("forbidden.log"), "", "{script}, unit {name}");
        }
    }
}

const ACTIVATING: &str =
    "printf 'LoadState=loaded\\nActiveState=activating\\nUnitFileState=disabled\\n'";

#[test]
fn t12e20_the_user_manager_is_asked_too() {
    let base = Kind {
        sudo: 0,
        systemctl: (NOT_FOUND, GLOBAL_NOT_FOUND),
        ..NORMAL
    };
    // (name, kind, the part of the refusal that names the reason)
    let refused: [(&str, Kind, &str); 5] = [
        (
            "a user unit that is activating",
            Kind {
                user_manager: Some(ACTIVATING),
                ..base
            },
            "(--user manager) is activating",
        ),
        (
            "a user unit that is enabled",
            Kind {
                user_manager: Some(
                    "printf 'LoadState=loaded\\nActiveState=inactive\\nUnitFileState=enabled\\n'",
                ),
                ..base
            },
            "(--user manager) is 'enabled'",
        ),
        (
            "a failed query of the user manager",
            Kind {
                user_manager: Some("echo 'Failed to connect to bus' >&2; exit 1"),
                ..base
            },
            "in the --user manager failed",
        ),
        (
            "an unreadable answer",
            Kind {
                user_manager: Some("echo nothing"),
                ..base
            },
            "in the --user manager cannot be read",
        ),
        (
            "a user unit file and no user manager",
            Kind {
                user_unit_file: true,
                ..base
            },
            "the user manager is not running",
        ),
    ];
    for script in SCRIPTS {
        for (name, kind, reason) in &refused {
            let machine = Machine::new(kind);
            let (code, out) = machine.run(script, Some(OPTION));
            let what = format!("{script}, {name}");
            assert_eq!(code, Some(1), "{what}: {out}");
            assert!(
                out.contains(reason),
                "{what}: expected '{reason}' in: {out}"
            );
            assert!(!out.contains("refusing to run"), "{what}: {out}");
            assert_eq!(machine.log("sudo.log"), "-n true\n", "{what}");
            assert_eq!(machine.log("pgrep.log"), "", "{what}");
            assert_eq!(machine.log("forbidden.log"), "", "{what}");
            let asked = machine.log("systemctl.log").contains("--user show");
            assert_eq!(
                asked,
                kind.user_manager.is_some(),
                "{what}: the user manager is asked exactly when it runs"
            );
        }
        // controls: a user manager that says "not found" or "inactive and disabled" passes, and so does no user unit
        for answer in [NOT_FOUND, LOADED_INACTIVE_DISABLED] {
            let machine = Machine::new(&Kind {
                user_manager: Some(answer),
                pgrep: 0,
                ..base
            });
            let (code, out) = machine.run(script, Some(OPTION));
            assert_eq!(code, Some(1), "{script}: {out}");
            assert!(
                out.contains("a process named wb-daemon is running"),
                "{script}: {out}"
            );
            assert!(
                machine.log("systemctl.log").contains("--user show"),
                "{script}: the user manager was not asked"
            );
        }
    }
}

#[test]
fn t12e20_the_script_prints_what_it_changes_before_the_build() {
    // everything passes, so the script prints its list and then reaches the stand-in of `cargo` (or a missing tool)
    for (script, needles) in [
        (
            "sandbox-check.sh",
            &[
                "kernel.yama.ptrace_scope=0",
                "net.ipv4.ip_unprivileged_port_start=80",
                "user.max_user_namespaces=0",
                "169.254.169.254",
                "198.51.100.53/32",
                "net.ipv4.ip_unprivileged_port_start=53",
                "a.z<32 hex digits>.test",
                "b.z<32 hex digits>.test",
                "[ab]\\.z[0-9a-f]\\{32\\}\\.test",
                "mounts",
                "AppArmor profile",
                "/etc/hosts",
                "NOT RESTORED",
                "kill -9",
                "NEITHER program installed",
                "sudo rm -f /usr/local/bin/wb-daemon /usr/local/bin/wb-worker",
                "restart the machine",
                "h[0-9a-f]\\{32\\}\\.test",
            ][..],
        ),
        (
            "container-check.sh",
            &[
                "lingering",
                "RESTART THE SESSION MANAGER",
                "RUN IT FROM SSH OR A TEXT CONSOLE",
                "RESTART DOCKER",
                "wb-marker.conf",
                "POINTS NOWHERE",
                "198.51.100.53/32",
                "net.ipv4.ip_unprivileged_port_start to 53",
                "ip addr del 198.51.100.53/32 dev lo",
                "/etc/hosts",
                "NOT RESTORED",
                "kill -9",
                "h[0-9a-f]\\{32\\}\\.test",
            ][..],
        ),
    ] {
        let machine = Machine::new(&Kind {
            sudo: 0,
            systemctl: (NOT_FOUND, GLOBAL_NOT_FOUND),
            ..NORMAL
        });
        let (code, out) = machine.run(script, Some(OPTION));
        assert_ne!(code, Some(0), "{script}: {out}");
        let marker = out
            .find("THIS RUN CHANGES THIS MACHINE")
            .unwrap_or_else(|| panic!("{script} printed no list: {out}"));
        let list = &out[marker..];
        for needle in needles {
            assert!(
                list.contains(needle),
                "{script} does not print '{needle}': {out}"
            );
        }
        // The check notices a list that lacks the sentence that names the address: a copy without its lines.
        let cut = without_lines_with(list, "198.51.100.53/32");
        assert_ne!(cut, list, "{script}: no line names the address");
        assert!(
            !cut.contains("198.51.100.53/32") && needles.iter().any(|n| !cut.contains(n)),
            "{script}: the list without the address would still pass"
        );
        assert!(!out.contains("refusing to run"), "{script}: {out}");
        assert_eq!(machine.log("sudo.log"), "-n true\n", "{script}");
    }
}

// the same rule as a pure function, for the tests that change the machine (support::sandbox::guard_allows)

fn lookup_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
    move |name| {
        pairs
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| (*v).to_owned())
    }
}

const HOSTED: &[(&str, &str)] = &[
    ("WB_SERVICE_TESTS", "1"),
    ("RUNNER_ENVIRONMENT", "github-hosted"),
];
const WITH_OPTION: &[(&str, &str)] = &[("WB_SANDBOX_CHECK_MACHINE", OPTION)];

#[test]
fn t12e20_the_function_of_the_tests_follows_the_rule() {
    use support::sandbox::guard_allows;
    // the right value on macOS and as root are refused; a wrong value on Linux is refused; the right value on Linux
    // as a normal user passes
    assert!(!guard_allows(
        lookup_of(WITH_OPTION),
        "alice",
        "Darwin",
        501
    ));
    assert!(!guard_allows(lookup_of(WITH_OPTION), "root", "Linux", 0));
    assert!(!guard_allows(
        lookup_of(&[("WB_SANDBOX_CHECK_MACHINE", "yes")]),
        "alice",
        "Linux",
        1000
    ));
    assert!(!guard_allows(
        lookup_of(&[("WB_SANDBOX_CHECK_MACHINE", "this-machine-may-be-changed ")]),
        "alice",
        "Linux",
        1000
    ));
    assert!(!guard_allows(lookup_of(&[]), "alice", "Linux", 1000));
    assert!(guard_allows(lookup_of(WITH_OPTION), "alice", "Linux", 1000));
    // the hosted condition is unchanged: the user must be `runner`, on any system
    assert!(guard_allows(lookup_of(HOSTED), "runner", "Linux", 1001));
    assert!(!guard_allows(lookup_of(HOSTED), "alice", "Linux", 1001));
    assert!(!guard_allows(
        lookup_of(&[("WB_SERVICE_TESTS", "1")]),
        "runner",
        "Linux",
        1001
    ));
    assert!(!guard_allows(
        lookup_of(&[("RUNNER_ENVIRONMENT", "github-hosted")]),
        "runner",
        "Linux",
        1001
    ));
    // `allowed` is the hosted condition alone, and `s_service.rs` keeps using it
    assert!(!support::sandbox::allowed(lookup_of(WITH_OPTION), "alice"));
    assert!(support::sandbox::allowed(lookup_of(HOSTED), "runner"));
}
