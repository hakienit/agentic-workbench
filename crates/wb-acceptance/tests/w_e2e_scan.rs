//! WB-005 part A, 5A-64 (task Q-03; docs/specs/WB-005-tasks.md 2.8; CI-10, WS-08): the seed scan of the
//! e2e run.
//!
//! The tests of a run are `#[ignore]`: they read the output of a finished Playwright run and only
//! `scripts/check-web.sh` (step "e2e output scan") runs them, with
//! `WB_E2E_DIR=$PWD/target/e2e cargo test -p wb-acceptance --test w_e2e_scan -- --ignored`.
//! A plain `cargo test` shows them as ignored and never calls them. That is why 5A-64 has no key in the
//! 3C-09 summary of `scripts/check.sh`: an ignored test never prints `ok` there. The one test on a
//! temp directory is not ignored; its name has no criterion prefix, so the summary does not count it.
//!
//! The launcher of the e2e run (`apps/web/e2e/global-setup.ts`) writes, in `WB_E2E_DIR`:
//! - `seeds.txt`: one secret per line (the admin password first), mode 600;
//! - `logs/<server>/`: the stdout and stderr of the two servers;
//! - `results/` and `report.json`: the Playwright output;
//! - `db.sql`: `pg_dump --data-only` of the e2e database, written by the teardown.
//!
//! The scan reuses the scanner of the harness (`support/scan.rs`, 3C-06) with all its byte forms. A
//! failure names the label (`seed line N`, never the value) and the place (`file:line` or the table).
//! A missing directory, a missing `seeds.txt` or `db.sql`, no seed that can be scanned, and no file
//! to scan are failures, never a pass: scanning nothing proves nothing.

mod support;

use std::path::{Path, PathBuf};

use support::scan::{self, Seeds};

const SEEDS_FILE: &str = "seeds.txt";
const DUMP_FILE: &str = "db.sql";

fn e2e_dir() -> PathBuf {
    let value = std::env::var("WB_E2E_DIR").unwrap_or_else(|_| {
        panic!("WB_E2E_DIR is not set: it names the directory of the e2e run (target/e2e)")
    });
    let dir = PathBuf::from(value);
    assert!(
        dir.is_dir(),
        "WB_E2E_DIR is not a directory: {}",
        dir.display()
    );
    dir
}

/// The seeds of the run: every scannable line of `seeds.txt`, labelled by its line number.
fn read_seeds(dir: &Path) -> Seeds {
    let path = dir.join(SEEDS_FILE);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "cannot read {}: {e} (the launcher writes it)",
            path.display()
        )
    });
    let seeds = Seeds::new();
    let mut scannable = 0;
    for (i, line) in text.lines().enumerate() {
        let value = line.trim_end_matches('\r');
        if value.len() >= scan::MIN_SEED_LEN {
            seeds.add(&format!("seed line {}", i + 1), value);
            scannable += 1;
        }
    }
    assert!(
        scannable > 0,
        "{SEEDS_FILE} holds no seed of at least {} bytes: the first line must be the admin password",
        scan::MIN_SEED_LEN
    );
    seeds
}

/// Every seed found in a file of `dir` except `seeds.txt` (which holds them) and `db.sql` (scanned as
/// a dump). `scan_dir` has no exclusion, so its findings in those two files are dropped here.
fn scan_files(dir: &Path, seeds: &Seeds) -> Vec<String> {
    let found = scan::scan_dir(dir, seeds).unwrap_or_else(|e| panic!("{e}"));
    found
        .into_iter()
        .filter(|f| {
            !f.place.starts_with(&format!("{SEEDS_FILE}:"))
                && !f.place.starts_with(&format!("{DUMP_FILE}:"))
        })
        .map(|f| f.to_string())
        .collect()
}

/// The number of files `scan_files` covers: every file but the two excluded ones.
fn scanned_file_count(dir: &Path) -> usize {
    fn walk(dir: &Path, top: &Path, n: &mut usize) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, top, n);
            } else {
                let rel = path
                    .strip_prefix(top)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                if rel != SEEDS_FILE && rel != DUMP_FILE {
                    *n += 1;
                }
            }
        }
    }
    let mut n = 0;
    walk(dir, dir, &mut n);
    n
}

/// The findings of the files and of the dump. A dump that cannot be scanned is a finding too: it
/// fails the test without hiding a leak already found in a file.
fn run_problems(dir: &Path, seeds: &Seeds) -> Vec<String> {
    let mut problems = scan_files(dir, seeds);
    match std::fs::read_to_string(dir.join(DUMP_FILE)) {
        Err(e) => problems.push(format!(
            "cannot read {DUMP_FILE}: {e} (the global teardown writes the pg_dump)"
        )),
        Ok(dump) if !dump.contains("COPY ") => problems.push(format!(
            "{DUMP_FILE} holds no table data: the dump is empty or is not a data-only pg_dump"
        )),
        Ok(dump) => problems.extend(
            scan::scan_dump(&dump, seeds)
                .iter()
                .map(|f| format!("database {f}")),
        ),
    }
    problems
}

/// 5A-64: Given the whole e2e run, when the seed scan reads the server logs, the Playwright output and
/// a `pg_dump`, then it finds neither the test password nor any session cookie value. Passes with no
/// finding; a finding is listed by label and place.
#[test]
#[ignore = "reads target/e2e after a Playwright run; scripts/check-web.sh runs it with --ignored"]
fn t5a64_the_e2e_output_holds_no_seed() {
    let dir = e2e_dir();
    let seeds = read_seeds(&dir);

    let files = scanned_file_count(&dir);
    assert!(
        files > 0,
        "no file to scan under {}: the servers wrote no log and Playwright no report",
        dir.display()
    );
    let problems = run_problems(&dir, &seeds);

    assert!(
        problems.is_empty(),
        "5A-64: the e2e output scan failed ({files} files and the dump):\n{}",
        problems.join("\n")
    );
}

/// 8E-44 (WB-008 E-02): given a token made through the page and recorded as a seed, when the scan
/// reads the server logs, the Playwright output and the dump, then it finds no token. `t5a64_`
/// above scans every seed; this one also fails when the run recorded no token at all, so that a
/// run without the token tests is never a pass.
#[test]
#[ignore = "reads target/e2e after a Playwright run; scripts/check-web.sh runs it with --ignored"]
fn t8e44_the_e2e_output_holds_no_enrollment_token() {
    let dir = e2e_dir();
    let text = std::fs::read_to_string(dir.join(SEEDS_FILE))
        .unwrap_or_else(|e| panic!("cannot read {SEEDS_FILE}: {e}"));
    let seeds = Seeds::new();
    let mut tokens = 0;
    for line in text.lines().filter(|l| l.starts_with("wbenroll1.")) {
        tokens += 1;
        seeds.add(&format!("token {tokens}"), line);
        let secret = line.rsplit('.').next().unwrap_or("");
        assert!(
            secret.len() >= scan::MIN_SEED_LEN,
            "token {tokens} is short"
        );
        seeds.add(&format!("secret of token {tokens}"), secret);
    }
    assert!(
        tokens > 0,
        "no enrollment token among the seeds of this run"
    );

    let files = scanned_file_count(&dir);
    assert!(files > 0, "no file to scan under {}", dir.display());
    let problems = run_problems(&dir, &seeds);
    assert!(
        problems.is_empty(),
        "8E-44: the e2e output scan failed ({files} files and the dump):\n{}",
        problems.join("\n")
    );
}

/// A temp directory removed on drop (also when an assertion fails).
struct Tmp(PathBuf);

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 5A-64, second case: given one real seed of the run (the first line of `seeds.txt`, the admin
/// password) deliberately appended to a copy of a log of the run, the same scan as the first test
/// (`scan_files` over the seeds of the run) finds it and names the place, and the finding does not
/// print the value. The copy lives in a temp directory; the real output is not changed.
#[test]
#[ignore = "reads target/e2e after a Playwright run; scripts/check-web.sh runs it with --ignored"]
fn t5a64_a_seed_appended_to_a_log_is_found_and_named() {
    let dir = e2e_dir();
    let seeds = read_seeds(&dir);
    let planted = std::fs::read_to_string(dir.join(SEEDS_FILE))
        .unwrap()
        .lines()
        .next()
        .unwrap_or("")
        .trim_end_matches('\r')
        .to_string();
    assert!(
        planted.len() >= scan::MIN_SEED_LEN,
        "the first line of {SEEDS_FILE} is the admin password and is at least {} bytes",
        scan::MIN_SEED_LEN
    );

    let logs = dir.join("logs");
    let mut candidates: Vec<PathBuf> = Vec::new();
    fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect(&path, out);
            } else if path.extension().is_some_and(|e| e == "log") {
                out.push(path);
            }
        }
    }
    assert!(logs.is_dir(), "no log directory {}", logs.display());
    collect(&logs, &mut candidates);
    candidates.sort();
    let source = candidates
        .first()
        .unwrap_or_else(|| panic!("no *.log file under {}", logs.display()));

    let temp = Tmp(std::env::temp_dir().join(format!("wb-w-e2e-scan-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&temp.0);
    std::fs::create_dir_all(&temp.0).unwrap();
    let mut text = std::fs::read_to_string(source).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    let line = text.lines().count() + 1;
    text.push_str(&format!("{{\"msg\":\"debug: {planted}\"}}\n"));
    std::fs::write(temp.0.join("copy.log"), text).unwrap();

    let shown = scan_files(&temp.0, &seeds);
    assert!(
        shown
            .iter()
            .any(|f| f == &format!("seed `seed line 1` found at copy.log:{line}")),
        "the scan must name `seed line 1` at copy.log:{line}, got: {shown:?}"
    );
    assert!(
        shown.iter().all(|f| !f.contains(&planted)),
        "a finding must not print the seed value"
    );
}

/// No e2e run needed: given a throwaway seed leaked in a log, and a dump that is missing, then
/// empty, the findings name both the log line and the dump, and never the value.
#[test]
fn a_leak_in_a_log_is_listed_when_the_dump_is_unusable() {
    const SEED: &str = "throwaway-scan-seed";
    let temp = Tmp(std::env::temp_dir().join(format!("wb-w-e2e-dump-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&temp.0);
    std::fs::create_dir_all(&temp.0).unwrap();
    std::fs::write(temp.0.join("server.log"), format!("debug: {SEED}\n")).unwrap();
    let seeds = Seeds::new();
    seeds.add("throwaway", SEED);

    for (dump, expected) in [
        (None, "cannot read db.sql: "),
        (Some(""), "db.sql holds no table data"),
    ] {
        if let Some(text) = dump {
            std::fs::write(temp.0.join(DUMP_FILE), text).unwrap();
        }
        let shown = run_problems(&temp.0, &seeds);
        assert_eq!(shown.len(), 2, "{shown:?}");
        assert_eq!(shown[0], "seed `throwaway` found at server.log:1");
        assert!(shown[1].starts_with(expected), "{shown:?}");
        assert!(shown.iter().all(|f| !f.contains(SEED)));
    }
}
