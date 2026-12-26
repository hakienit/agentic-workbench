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

/// The daemon under test; `wb-worker` and `wb-fake-agent` are next to it.
pub fn bin() -> PathBuf {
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

/// A `wb-daemon run` of `Daemon::run`.
pub struct Running {
    child: tokio::process::Child,
    log: PathBuf,
}

impl Running {
    /// `None` once the process has been waited for.
    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    /// What it has written so far (stdout and stderr).
    pub fn log(&self) -> String {
        std::fs::read_to_string(&self.log)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", self.log.display()))
    }

    /// The end of the process, if it has ended. Does not wait.
    pub fn exited(&mut self) -> Option<std::process::ExitStatus> {
        self.child.try_wait().expect("wait for wb-daemon")
    }

    /// The file that receives stdout and stderr.
    pub fn log_path(&self) -> &Path {
        &self.log
    }

    /// SIGTERM, by the `kill` of the shell (2.15: no new dependency; the image of the Linux job has
    /// no `/bin/kill`). `wait` gives the exit code.
    pub fn terminate(&self) {
        let pid = self.pid().expect("a running wb-daemon").to_string();
        let sent = std::process::Command::new("/bin/sh")
            .args(["-c", &format!("kill -TERM {pid}")])
            .status()
            .expect("cannot run kill");
        assert!(sent.success(), "kill -TERM {pid} failed");
    }

    /// SIGKILL, then waits for the end.
    pub async fn kill(&mut self) {
        self.child.kill().await.expect("kill wb-daemon");
    }

    /// The exit code, `None` for a death by signal.
    pub async fn wait(&mut self) -> Option<i32> {
        tokio::time::timeout(COMMAND_TIMEOUT, self.child.wait())
            .await
            .expect("wb-daemon did not end in time")
            .expect("wait for wb-daemon")
            .code()
    }
}

pub struct Daemon {
    /// A directory of this daemon (mode 0700) that holds `home/` and, by default, `data/`.
    pub root: PathBuf,
    pub data_dir: PathBuf,
    log_dir: PathBuf,
    seeds: Seeds,
    /// The program that `run` and the commands start.
    pub program: PathBuf,
    /// Words in front of the program of `run`: a wrapper that ends with `--`. It gets the
    /// variables as `--env name=value`, because `sudo` drops the environment.
    pub under: Vec<String>,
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
        // The root is below `target/`, which this checkout ignores, and the daemon refuses a source
        // in an ignored folder. So the root is a repository: the search upwards ends here.
        for folder in [".git/objects", ".git/refs"] {
            std::fs::create_dir_all(root.join(folder)).expect("mkdir");
        }
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").expect("HEAD");
        Daemon {
            data_dir: root.join("data"),
            root,
            log_dir: log_dir.to_path_buf(),
            seeds,
            program: bin(),
            under: Vec::new(),
        }
    }

    /// `wb-daemon <args>` as given: no `--data-dir` is added. `stdin` is written and closed.
    pub async fn exec(&self, args: &[&str], stdin: Option<&str>) -> Output {
        let mut child = tokio::process::Command::new(&self.program)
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

    /// `wb-daemon run` on the data directory, left running, with `vars` (the switches of 2.2) in
    /// its environment. What it writes goes to the log directory as it is written, so
    /// `assert_clean_logs` and `Server::finish` read it. Dropping the handle kills the process.
    pub fn run(&self, vars: &[(&str, &str)]) -> Running {
        self.run_holding(vars, None)
    }

    /// As `run`. With `held`, the daemon also starts with that file as descriptor 9, inheritable.
    pub fn run_holding(&self, vars: &[(&str, &str)], held: Option<&Path>) -> Running {
        self.seed_key();
        let log = self.log_dir.join(format!("daemon-{}.log", next_id()));
        let out = std::fs::File::create(&log)
            .unwrap_or_else(|e| panic!("cannot create {}: {e}", log.display()));
        let mut words: Vec<std::ffi::OsString> = Vec::new();
        // `exec` keeps the pid.
        if let Some(file) = held {
            words = ["/bin/sh", "-c", "exec 9<\"$0\"; exec \"$@\""]
                .map(Into::into)
                .to_vec();
            words.push(file.into());
        }
        if !self.under.is_empty() {
            words.extend(self.under.iter().map(Into::into));
            let home = self.root.join("home");
            let home = format!("HOME={}", home.display());
            let all = std::iter::once(home).chain(vars.iter().map(|(k, v)| format!("{k}={v}")));
            words.extend(all.flat_map(|v| ["--env".into(), v.into()]));
            words.push("--".into());
        }
        words.push((&self.program).into());
        let mut command = tokio::process::Command::new(&words[0]);
        command.args(&words[1..]);
        let child = command
            .args(["run", "--data-dir", self.dir_arg()])
            .env_clear()
            .env("HOME", self.root.join("home"))
            .envs(vars.iter().copied())
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .stdout(out.try_clone().expect("a second handle"))
            .stderr(out)
            .kill_on_drop(true)
            .spawn()
            .expect("cannot run wb-daemon");
        Running { child, log }
    }

    pub async fn status(&self) -> Output {
        self.exec(&["status", "--data-dir", self.dir_arg()], None)
            .await
    }

    /// Every segment below `spool/` as `<stream>/<file>`, with its length, sorted (2.14).
    pub fn spool_files(&self) -> Vec<(String, u64)> {
        let mut found = Vec::new();
        let Ok(streams) = std::fs::read_dir(self.data_dir.join("spool")) else {
            return found;
        };
        for stream in streams.flatten() {
            let Ok(files) = std::fs::read_dir(stream.path()) else {
                continue;
            };
            for file in files.flatten() {
                let name = format!(
                    "{}/{}",
                    stream.file_name().to_string_lossy(),
                    file.file_name().to_string_lossy()
                );
                // A segment can be deleted between the listing and here.
                if let (true, Ok(meta)) = (name.ends_with(".seg"), file.metadata()) {
                    found.push((name, meta.len()));
                }
            }
        }
        found.sort();
        found
    }

    /// Cuts the last segment in the middle of its last record: each record is `len` and `crc`,
    /// both u32 little-endian, then `len` bytes (2.14). The daemon must not run.
    pub fn tear_last_record(&self) {
        let (name, _) = self.spool_files().pop().expect("a segment");
        let path = self.data_dir.join("spool").join(name);
        let bytes = std::fs::read(&path).expect("the segment");
        let (mut at, mut last) = (0, 0);
        while at + 4 <= bytes.len() {
            last = at;
            let len = u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
            at += 8 + len as usize;
        }
        assert_eq!(at, bytes.len(), "the segment is not whole records");
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_len((last + (at - last) / 2) as u64))
            .expect("cut the segment");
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
