//! The real `wb-daemon` of WB-008 (contract 2.15): `WB_DAEMON_BIN`, else
//! `<workspace>/target/wb-acceptance/debug/wb-daemon`. The child gets an empty environment with a
//! `HOME` of the test, and every command names its data directory, so the home directory of the
//! developer is never read or written. The token goes on stdin or in a file, never in an argument
//! (except in the test that proves such an argument is refused). The output of every command is
//! written to the log directory of the test, and the token and the private key are registered as
//! seeds, so `Server::finish` scans for both (8A-27).

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use tokio::io::AsyncWriteExt;

use super::scan::Seeds;
use super::server::{sanitize, workspace_root};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(90);

fn next_id() -> u32 {
    static N: AtomicU32 = AtomicU32::new(0);
    N.fetch_add(1, Ordering::SeqCst)
}

fn bin() -> PathBuf {
    let path = std::env::var_os("WB_DAEMON_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            workspace_root()
                .join("target")
                .join("wb-acceptance")
                .join("debug")
                .join("wb-daemon")
        });
    assert!(
        path.is_file(),
        "wb-daemon binary not found at {}: build it with `cargo build -p wb-server -p wb-daemon \
         --features failpoints --target-dir target/wb-acceptance`, or set WB_DAEMON_BIN",
        path.display()
    );
    path
}

/// The secret part of `wbenroll1.<P>.<S>`.
pub fn token_secret(token: &str) -> &str {
    token.rsplit('.').next().unwrap_or("")
}

pub struct Daemon {
    /// A directory of this daemon (mode 0700) that holds `home/` and, by default, `data/`.
    pub root: PathBuf,
    pub data_dir: PathBuf,
    log_dir: PathBuf,
    seeds: Seeds,
}

impl Daemon {
    /// A daemon whose data directory does not exist yet. It lives outside the log and artifact
    /// directories the seed scan reads, since it holds the private key.
    pub fn new(log_dir: &Path, seeds: Seeds) -> Daemon {
        let thread = std::thread::current();
        let root = workspace_root()
            .join("target")
            .join("wb-acceptance")
            .join("daemon")
            .join(format!(
                "{}-{}-{}",
                sanitize(thread.name().unwrap_or("unnamed")),
                std::process::id(),
                next_id()
            ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root.join("home"))
            .unwrap_or_else(|e| panic!("cannot create {}: {e}", root.display()));
        std::fs::set_permissions(&root, PermissionsExt::from_mode(0o700)).expect("chmod");
        Daemon {
            data_dir: root.join("data"),
            root,
            log_dir: log_dir.to_path_buf(),
            seeds,
        }
    }

    /// `wb-daemon <args>` as given: no `--data-dir` is added. `stdin` is written and closed.
    pub async fn exec(&self, args: &[&str], stdin: Option<&str>) -> Output {
        let mut child = tokio::process::Command::new(bin())
            .args(args)
            .env_clear()
            .env("HOME", self.root.join("home"))
            .current_dir(&self.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("cannot run wb-daemon");
        let mut pipe = child.stdin.take().expect("piped stdin");
        if let Some(text) = stdin {
            // The command may end before it reads (a refusal): that is not an error here.
            let _ = pipe.write_all(text.as_bytes()).await;
        }
        drop(pipe);
        let out = tokio::time::timeout(COMMAND_TIMEOUT, child.wait_with_output())
            .await
            .expect("wb-daemon did not end in time")
            .expect("wait for wb-daemon");
        let mut log = out.stdout.clone();
        log.extend_from_slice(&out.stderr);
        let file = self.log_dir.join(format!("daemon-{}.log", next_id()));
        std::fs::write(&file, log)
            .unwrap_or_else(|e| panic!("cannot write {}: {e}", file.display()));
        self.seed_key();
        out
    }

    fn dir_arg(&self) -> &str {
        self.data_dir.to_str().expect("UTF-8 path")
    }

    pub fn seed_token(&self, token: &str) {
        self.seeds.add_if_scannable("enrollment token", token);
        self.seeds
            .add_if_scannable("enrollment token secret", token_secret(token));
    }

    /// The scan of 3C-06 over the logs of this test, for a test that ends without
    /// `Server::finish` (8A-27). Fails on an empty directory: nothing scanned proves nothing.
    pub fn assert_clean_logs(&self) {
        let files = std::fs::read_dir(&self.log_dir)
            .expect("log directory")
            .count();
        assert!(files > 0 && self.seeds.len() > 0, "nothing to scan");
        let found = super::scan::scan_dir(&self.log_dir, &self.seeds).expect("scan");
        assert!(found.is_empty(), "{found:?}");
    }

    /// Every full base64 line of the stored private key.
    fn seed_key(&self) {
        let Ok(pem) = std::fs::read_to_string(self.data_dir.join("identity").join("key.pem"))
        else {
            return;
        };
        for line in pem.lines().filter(|l| !l.starts_with("-----")) {
            self.seeds.add_if_scannable("daemon private key", line);
        }
    }

    /// `enroll` with the token as one line on stdin.
    pub async fn enroll(&self, token: &str) -> Output {
        self.enroll_with(token, &[]).await
    }

    /// `enroll <extra>` with the token on stdin.
    pub async fn enroll_with(&self, token: &str, extra: &[&str]) -> Output {
        self.seed_token(token);
        let mut args = vec!["enroll", "--data-dir", self.dir_arg()];
        args.extend_from_slice(extra);
        self.exec(&args, Some(&format!("{token}\n"))).await
    }

    /// `enroll --token-file <file>`; the file is outside the data directory, mode 0600.
    pub async fn enroll_from_file(&self, token: &str) -> Output {
        self.seed_token(token);
        let file = self.root.join("token");
        super::server::write_key_file(&file, &format!("{token}\n"), 0o600);
        let file = file.to_str().expect("UTF-8 path");
        self.exec(
            &["enroll", "--data-dir", self.dir_arg(), "--token-file", file],
            None,
        )
        .await
    }

    pub async fn status(&self) -> Output {
        self.exec(&["status", "--data-dir", self.dir_arg()], None)
            .await
    }

    /// The stored file `identity/<name>`.
    pub fn identity(&self, name: &str) -> PathBuf {
        self.data_dir.join("identity").join(name)
    }

    pub fn read_identity(&self, name: &str) -> String {
        std::fs::read_to_string(self.identity(name))
            .unwrap_or_else(|e| panic!("cannot read identity/{name}: {e}"))
    }
}
