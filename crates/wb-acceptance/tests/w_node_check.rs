//! WB-005 part A, 5A-09 (task Q-03; docs/specs/WB-005-tasks.md 2.8 and section 6 item 9): the web check
//! script fails, and does not skip, when the Node of `.nvmrc` is not available.
//!
//! The test runs `bash scripts/check-web.sh` with an environment of only `PATH`, `HOME` and `NVM_DIR`.
//! `HOME` and `NVM_DIR` point into a temp directory, so the real Node under `~/.nvm` can never be found
//! and the script can never go on to `npm ci` and the real web run. It needs no Node, no cargo and no
//! database. (`scripts/check.sh` calls `scripts/check-web.sh` under `set -e`; the whole `check.sh` would
//! need cargo and Postgres to reach it, so the test runs the web script.)
//!
//! A non-zero exit that is only a missing `.nvmrc` would also name `.nvmrc`, so the message is checked
//! for the version that `.nvmrc` holds and for the word "needed".

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use support::server::{wait_or_kill, workspace_root};

/// A temp directory removed on drop.
struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        let dir = std::env::temp_dir().join(format!("wb-w-node-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp directory");
        Tmp(dir)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `.nvmrc` as the script reads it.
fn nvmrc() -> String {
    std::fs::read_to_string(workspace_root().join(".nvmrc"))
        .expect(".nvmrc exists (it pins the Node version)")
        .trim()
        .to_string()
}

/// An executable `node` that prints `version` for any argument.
fn fake_node(dir: &Path, version: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join("node");
    std::fs::write(&path, format!("#!/bin/sh\necho {version}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Runs `scripts/check-web.sh` with the three variables and returns (exit success, exit code,
/// stdout, stderr). A script that runs on is killed after 60 s and fails the test.
async fn run_check_web(
    path: &str,
    home: &Path,
    nvm_dir: &Path,
) -> (bool, Option<i32>, String, String) {
    let out_dir = home.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let (stdout, stderr) = (out_dir.join("stdout"), out_dir.join("stderr"));
    let mut child = Command::new("/bin/bash")
        .arg("scripts/check-web.sh")
        .current_dir(workspace_root())
        .env_clear()
        .env("PATH", path)
        .env("HOME", home)
        .env("NVM_DIR", nvm_dir)
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&stdout).unwrap())
        .stderr(std::fs::File::create(&stderr).unwrap())
        .spawn()
        .expect("run /bin/bash");
    let status = wait_or_kill("scripts/check-web.sh", &mut child, Duration::from_secs(60))
        .await
        .unwrap_or_else(|why| panic!("{why}"));
    (
        status.success(),
        status.code(),
        std::fs::read_to_string(&stdout).unwrap_or_default(),
        std::fs::read_to_string(&stderr).unwrap_or_default(),
    )
}

fn assert_refused_for_node(case: &str, run: (bool, Option<i32>, String, String), found: &str) {
    let (success, code, stdout, stderr) = run;
    let want = format!("v{}", nvmrc());
    assert!(
        !success && code.is_some_and(|c| c != 0),
        "{case}: the script must exit non-zero, got {code:?}\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stderr.contains(".nvmrc"),
        "{case}: the message must name .nvmrc, got: {stderr}"
    );
    assert!(
        stderr.contains(&want) && stderr.contains("needed"),
        "{case}: the message must say that Node {want} is needed, got: {stderr}"
    );
    assert!(
        stderr.contains(&format!("found: {found}")),
        "{case}: the message must say what was found ({found}), got: {stderr}"
    );
    assert!(
        !stdout.contains("npm ci") && !stderr.contains("npm ci"),
        "{case}: the script went on to npm ci instead of stopping"
    );
}

/// 5A-09: Given Node not on the `PATH` (simulated), when the web checks start, then the script exits
/// non-zero and its message says that Node per `.nvmrc` is needed; it does not skip. The `PATH` is
/// `/usr/bin:/bin`, `HOME` and `NVM_DIR` are empty temp directories: no Node anywhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t5a09_check_web_fails_when_no_node_is_found() {
    let tmp = Tmp::new("none");
    let nvm = tmp.0.join("nvm");
    std::fs::create_dir_all(&nvm).unwrap();
    for dir in ["/usr/bin", "/bin"] {
        assert!(
            !Path::new(dir).join("node").exists(),
            "the machine has a node in {dir}: the 'no Node' case cannot be simulated"
        );
    }
    let run = run_check_web("/usr/bin:/bin", &tmp.0, &nvm).await;
    assert_refused_for_node("no node", run, "none");
}

/// 5A-09, second case: a `node` that is not the Node of `.nvmrc` is not accepted either, whether it is
/// an absurd version or a plausible other one (the script requires an exact match and never takes a
/// different Node).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t5a09_check_web_fails_when_node_is_not_the_version_of_nvmrc() {
    for (tag, version) in [("old", "v0.0.1"), ("other", "v26.8.1")] {
        assert_ne!(
            version,
            format!("v{}", nvmrc()),
            "the fake must differ from .nvmrc"
        );
        let tmp = Tmp::new(tag);
        let nvm = tmp.0.join("nvm");
        std::fs::create_dir_all(&nvm).unwrap();
        let bin = tmp.0.join("fake-bin");
        fake_node(&bin, version);
        let path = format!("{}:/usr/bin:/bin", bin.display());
        let run = run_check_web(&path, &tmp.0, &nvm).await;
        assert_refused_for_node(&format!("node {version}"), run, version);
    }
}
