//! The agent process (docs/specs/WB-010-tasks.md 2.5), and what stops it.
//!
//! The group of the agent is signalled only while its leader has not been reaped: an unreaped leader,
//! dead or alive, keeps its pid, so the group id cannot belong to anyone else. The exit is therefore
//! seen with `waitid(NOWAIT)`, and the reaping is the last step.

use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, WaitOptions, getpgid, kill_process, kill_process_group,
    wait, waitid, waitpid,
};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::process::ChildStdout;
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;
use wb_domain::adapter::AgentError;
use wb_domain::error::ErrorCode;

use crate::artifacts::Transcript;
use crate::redact::Redactor;

const MAX_LINE: usize = 4 * 1024 * 1024;
const MAX_STDERR: usize = 1024 * 1024;
/// How long stdout is still read after the process ended, when a detached child holds it open.
/// Only time inside `AgentProcess::next` counts.
const DRAIN: Duration = Duration::from_secs(1);
/// How often process 1 looks for orphans that have ended.
const COLLECT_EVERY: Duration = Duration::from_millis(50);

/// The group of the one agent of this process, for the ways out that have no `Control`: a panic and
/// a daemon that is gone.
static LIVE_GROUP: Mutex<Option<Pid>> = Mutex::new(None);

/// Under the lock, so that the leader cannot be reaped, and its pid given away, before the kill. The
/// panic hook comes here too: nothing done under this lock can panic (an assignment, three system
/// calls), so no thread panics while it holds it.
pub fn kill_live_group() {
    let group = LIVE_GROUP.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(leader) = *group {
        signal_group(leader, Signal::KILL);
    }
}

/// Signals the group of `leader`, which is not reaped yet.
fn signal_group(leader: Pid, signal: Signal) {
    // Fails when no member is left to signal.
    let _ = kill_process_group(leader, signal);
    // A leader that moved to another group is reached by its pid, which is still its own. Only then,
    // so that one in place gets each signal once.
    if getpgid(Some(leader)).ok() != Some(leader) {
        let _ = kill_process(leader, signal);
    }
}

/// Waits until `leader` has ended, and does not reap it. With `others`, meanwhile collects each of
/// those that is an ended child.
fn wait_for_exit(leader: Pid, others: Option<impl Fn() -> Vec<Pid>>) {
    let mut how = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
    if others.is_some() {
        how |= WaitIdOptions::NOHANG;
    }
    while matches!(
        waitid(WaitId::Pid(leader), how),
        Ok(None) | Err(Errno::INTR)
    ) {
        if let Some(others) = &others {
            for pid in others().into_iter().filter(|pid| *pid != leader) {
                let _ = waitpid(Some(pid), WaitOptions::NOHANG);
            }
            std::thread::sleep(COLLECT_EVERY);
        }
    }
}

/// The processes of the pid namespace.
fn in_proc() -> Vec<Pid> {
    let entries = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    entries
        .filter_map(|e| Pid::from_raw(e.file_name().to_str()?.parse().ok()?))
        .collect()
}

/// After the agent has ended and before the evidence (docs/specs/WB-010-tasks-c.md 1.3): every
/// process that is left in the sandbox is killed and collected, so that none writes into `out/`
/// while it is read. Only as process 1.
pub fn kill_and_collect() {
    let collect = || wait(WaitOptions::empty()).map(drop);
    kill_and_collect_as(std::process::id(), crate::harden::kill_all_others, collect);
}

fn kill_and_collect_as(pid: u32, kill: impl FnOnce(), mut wait: impl FnMut() -> Result<(), Errno>) {
    if pid != 1 {
        return;
    }
    kill();
    // Ends with `CHILD`: a process that lost its parent is a child of process 1.
    while matches!(wait(), Ok(()) | Err(Errno::INTR)) {}
}

/// What decided how the run ends. The first one stays.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    User,
    /// `Cancel timeout`, or the worker's own deadline.
    Timeout,
    Shutdown,
    /// The agent or the adapter: what `execute` returns counts.
    Output,
}

#[derive(Default)]
struct State {
    reason: Option<Reason>,
    group: Option<Pid>,
    ladder: bool,
    /// When the scan has to end, set by the first stop asked for, also after the run was decided.
    scan_end: Option<Instant>,
}

/// The stop of the run, shared by the runtime and the agent process.
pub struct Control {
    state: Mutex<State>,
    cancel: watch::Sender<bool>,
    /// The times of `Start`, for a stop that carries none of its own.
    pub grace: Duration,
    pub kill_grace: Duration,
}

impl Control {
    pub fn new(grace: Duration, kill_grace: Duration) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::default(),
            cancel: watch::Sender::new(false),
            grace,
            kill_grace,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn cancelled(&self) -> watch::Receiver<bool> {
        self.cancel.subscribe()
    }

    pub fn reason(&self) -> Option<Reason> {
        self.state().reason
    }

    /// `Cancel` and the deadline: the ladder runs, whatever the adapter does.
    pub fn request(self: &Arc<Self>, reason: Reason, grace: Duration, kill_grace: Duration) {
        {
            let mut state = self.state();
            // Times no clock can hold set no end.
            let left = grace.saturating_add(kill_grace / 3 * 2);
            state.scan_end = state.scan_end.or(Instant::now().checked_add(left));
            if state.reason.is_some() {
                return;
            }
            state.reason = Some(reason);
        }
        self.ladder(grace, kill_grace);
        self.cancel.send_replace(true);
    }

    /// True from `grace + 2/3 kill_grace` after the first stop asked for. The daemon kills the
    /// worker `grace + kill_grace` after `Cancel` (04 section 12): the rest is for the events.
    pub fn stop_overdue(&self) -> bool {
        self.state()
            .scan_end
            .is_some_and(|end| end <= Instant::now())
    }

    pub fn claim_output(&self) {
        self.state().reason.get_or_insert(Reason::Output);
    }

    /// SIGINT now, SIGTERM after `grace`, SIGKILL after one third of `kill_grace` (04 section 12).
    fn ladder(self: &Arc<Self>, grace: Duration, kill_grace: Duration) {
        {
            let mut state = self.state();
            if state.group.is_none() || state.ladder {
                return;
            }
            state.ladder = true;
        }
        self.signal(Signal::INT);
        let control = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(grace).await;
            control.signal(Signal::TERM);
            tokio::time::sleep(kill_grace / 3).await;
            control.signal(Signal::KILL);
        });
    }

    fn signal(&self, signal: Signal) {
        // The lock is held over the call, so the leader cannot be reaped in between.
        let state = self.state();
        if let Some(group) = state.group {
            signal_group(group, signal);
        }
    }

    pub fn kill_group(&self) {
        self.signal(Signal::KILL);
    }

    fn set_group(&self, group: Option<Pid>) {
        self.state().group = group;
        *LIVE_GROUP.lock().unwrap_or_else(PoisonError::into_inner) = group;
    }
}

/// `PATH` without empty and relative entries.
fn absolute_entries(path: &OsStr) -> OsString {
    let kept = std::env::split_paths(path).filter(|p| p.is_absolute());
    // An entry that came out of `split_paths` holds no separator, so joining cannot fail.
    std::env::join_paths(kept).unwrap_or_default()
}

/// `PATH` without empty and relative entries, and `LANG`: the part of the agent's environment that
/// comes from the worker's own. Everything else is given, never inherited.
pub fn base_env() -> Vec<(&'static str, OsString)> {
    let mut env = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        env.push(("PATH", absolute_entries(&path)));
    }
    if let Some(lang) = std::env::var_os("LANG") {
        env.push(("LANG", lang));
    }
    env
}

pub enum AgentLine {
    Json(Value),
    Garbage,
    Eof(ExitStatus),
}

fn spawn_error(message: String) -> AgentError {
    AgentError {
        code: ErrorCode::RuntimeUnavailable,
        message,
        retryable: false,
    }
}

pub struct AgentSpawner {
    /// Root of the workspace of the attempt.
    pub workspace: PathBuf,
    pub egress_proxy_url: String,
    pub control: Arc<Control>,
    pub transcript: Arc<Mutex<Transcript>>,
    pub redactor: Arc<Redactor>,
    pub used: std::sync::atomic::AtomicBool,
}

impl AgentSpawner {
    /// Starts the agent in its own group, in `repo/`, with a closed environment. Once per execution.
    pub fn spawn(
        &self,
        program: &Path,
        args: &[OsString],
        env: &[(&str, OsString)],
        stdin: Vec<u8>,
    ) -> Result<AgentProcess, AgentError> {
        // ponytail: one agent process per execution; a list of groups if an adapter needs two.
        if self.used.swap(true, Ordering::SeqCst) {
            return Err(spawn_error("the agent was already started".into()));
        }
        if self.control.reason().is_some() {
            return Err(spawn_error("the run is stopping".into()));
        }
        let dir = |name: &str| self.workspace.join(name);
        let mut command = Command::new(program);
        command
            .args(args)
            .env_clear()
            .envs(base_env())
            .env("HOME", dir("home"))
            .env("TMPDIR", dir("tmp"))
            .env("WB_OUTPUT_DIR", dir("out"));
        if !self.egress_proxy_url.is_empty() {
            command
                .env("HTTP_PROXY", &self.egress_proxy_url)
                .env("HTTPS_PROXY", &self.egress_proxy_url);
        }
        let mut child = command
            .envs(env.iter().map(|(k, v)| (k, v)))
            .current_dir(dir("repo"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|e| spawn_error(format!("cannot start the agent: {}", e.kind())))?;
        let group = Pid::from_child(&child);
        self.control.set_group(Some(group));

        let (pipe_in, pipe_out, pipe_err) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let (exit_seen, exited) = oneshot::channel();
        std::thread::spawn(move || {
            // Process 1 of the sandbox is the parent of every orphan, and collects them.
            let others = (std::process::id() == 1).then_some(in_proc);
            wait_for_exit(group, others);
            let _ = exit_seen.send(());
        });
        // Threads, not tasks: neither pipe may hold up the runtime, which reads stdout and runs the
        // ladder.
        if let Some(mut pipe) = pipe_in {
            // Fails when the agent ends without having read it all.
            std::thread::spawn(move || pipe.write_all(&stdin));
        }
        let (stderr_done, stderr) = oneshot::channel();
        if let Some(pipe) = pipe_err {
            let redactor = self.redactor.clone();
            std::thread::spawn(move || {
                pump_stderr(pipe, &redactor, &mut std::io::stderr());
                let _ = stderr_done.send(());
            });
        }
        let mut process = AgentProcess {
            child,
            control: self.control.clone(),
            stdout: None,
            line: Vec::new(),
            too_long: false,
            stdout_done: false,
            exited,
            drain: None,
            status: None,
            stderr,
            transcript: self.transcript.clone(),
            redactor: self.redactor.clone(),
        };
        // Registered before anything can fail: from here on, drop kills and reaps the group.
        let stdout = pipe_out.and_then(|p| ChildStdout::from_std(p).ok());
        match stdout {
            Some(stdout) => process.stdout = Some(BufReader::new(stdout)),
            None => return Err(spawn_error("cannot read the agent's output".into())),
        }
        Ok(process)
    }
}

/// Marks each line of the agent's stderr and writes its control and non-ASCII bytes as escapes, so
/// that it can neither pass for a line of the worker nor drive a terminal.
struct Marked<'a, W>(&'a mut W);

impl<W: Write> Write for Marked<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut out = Vec::with_capacity(bytes.len() + 64);
        for line in bytes.split_inclusive(|b| *b == b'\n') {
            out.extend_from_slice(b"agent: ");
            for &b in line.strip_suffix(b"\n").unwrap_or(line) {
                match b {
                    b'\t' | b' '..=b'~' => out.push(b),
                    _ => out.extend_from_slice(format!("\\x{b:02x}").as_bytes()),
                }
            }
            // Also after a piece of a line: what comes next is marked again.
            out.push(b'\n');
        }
        // One write: no line of the worker gets into the middle.
        self.0.write_all(&out)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// The first MiB of the agent's stderr, redacted and marked, to the worker's stderr. The rest is
/// read and dropped, so that the agent never blocks on it.
fn pump_stderr(mut from: impl Read, redactor: &Redactor, to: &mut impl Write) {
    let to = &mut Marked(to);
    let mut stream = redactor.stream();
    let mut block = [0; 8192];
    let mut left = MAX_STDERR;
    loop {
        match from.read(&mut block) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let take = n.min(left);
                left -= take;
                if take > 0 && stream.push(&block[..take], to).is_err() {
                    left = 0;
                }
            }
        }
    }
    let _ = stream.finish(to);
}

pub struct AgentProcess {
    child: Child,
    control: Arc<Control>,
    stdout: Option<BufReader<ChildStdout>>,
    /// The line being read. Kept here, so that a dropped `next` loses nothing.
    line: Vec<u8>,
    too_long: bool,
    stdout_done: bool,
    exited: oneshot::Receiver<()>,
    /// What is left of `DRAIN`; `None` until the exit is seen.
    drain: Option<Duration>,
    status: Option<ExitStatus>,
    stderr: oneshot::Receiver<()>,
    transcript: Arc<Mutex<Transcript>>,
    redactor: Arc<Redactor>,
}

/// False at the end of the pipe. Safe to drop at its one await.
async fn read_line(
    stdout: &mut BufReader<ChildStdout>,
    line: &mut Vec<u8>,
    too_long: &mut bool,
) -> bool {
    loop {
        let Ok(block) = stdout.fill_buf().await else {
            return false;
        };
        if block.is_empty() {
            return false;
        }
        let end = block.iter().position(|b| *b == b'\n');
        let part = &block[..end.unwrap_or(block.len())];
        if !*too_long && line.len() + part.len() <= MAX_LINE {
            line.extend_from_slice(part);
        } else {
            *too_long = true;
            line.clear();
        }
        let used = part.len() + usize::from(end.is_some());
        stdout.consume(used);
        if end.is_some() {
            return true;
        }
    }
}

impl AgentProcess {
    /// Next line of stdout, already redacted and in the transcript. The adapter keeps reading until
    /// `Eof`.
    pub async fn next(&mut self) -> AgentLine {
        // The drain counts only the time spent in here: the adapter may wait long to send an event
        // while the last lines are still in the pipe. Counted on drop, so a dropped `next` counts.
        struct Inside<'a>(&'a mut AgentProcess, Instant);
        impl Drop for Inside<'_> {
            fn drop(&mut self) {
                if let Some(left) = &mut self.0.drain {
                    *left = left.saturating_sub(self.1.elapsed());
                }
            }
        }
        let mut inside = Inside(self, Instant::now());
        inside.0.read(&mut inside.1).await
    }

    /// `since`: when the time that counts for the drain began.
    async fn read(&mut self, since: &mut Instant) -> AgentLine {
        loop {
            if let Some(status) = self.status {
                return AgentLine::Eof(status);
            }
            if self.drain.is_some_and(|left| since.elapsed() >= left) {
                self.stdout_done = true;
            }
            if self.stdout_done {
                if !self.line.is_empty() || self.too_long {
                    return self.take_line();
                }
                if self.drain.is_some() {
                    let left = self.drain.unwrap_or_default();
                    self.finish(left.saturating_sub(since.elapsed())).await;
                    continue;
                }
            }
            let until = *since + self.drain.unwrap_or_default();
            tokio::select! {
                whole = async {
                    match &mut self.stdout {
                        Some(stdout) => read_line(stdout, &mut self.line, &mut self.too_long).await,
                        None => false,
                    }
                }, if !self.stdout_done => {
                    if whole {
                        return self.take_line();
                    }
                    self.stdout_done = true;
                }
                _ = &mut self.exited, if self.drain.is_none() => {
                    self.drain = Some(DRAIN);
                    *since = Instant::now();
                }
                () = tokio::time::sleep_until(until), if self.drain.is_some() && !self.stdout_done => {}
            }
        }
    }

    fn take_line(&mut self) -> AgentLine {
        let line = std::mem::take(&mut self.line);
        let mut transcript = self
            .transcript
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if std::mem::take(&mut self.too_long) {
            transcript.line(b"[a line above 4 MiB was dropped]");
            return AgentLine::Garbage;
        }
        match serde_json::from_slice::<Value>(&line) {
            Ok(mut value) => {
                self.redactor.json(&mut value);
                transcript.line(value.to_string().as_bytes());
                AgentLine::Json(value)
            }
            Err(_) => {
                transcript.line(
                    self.redactor
                        .text(&String::from_utf8_lossy(&line))
                        .as_bytes(),
                );
                AgentLine::Garbage
            }
        }
    }

    /// `left`: what stdout did not use of `DRAIN`. A detached child holds both pipes, and one wait
    /// is for both.
    async fn finish(&mut self, left: Duration) {
        // What is left of the group dies before the leader gives up the group id.
        self.control.kill_group();
        self.control.claim_output();
        self.status = Some(self.reap());
        let _ = tokio::time::timeout(left, &mut self.stderr).await;
    }

    fn reap(&mut self) -> ExitStatus {
        self.control.set_group(None);
        // Only an unreaped child is waited for, so this cannot fail; a failure reads as a failure.
        self.child
            .wait()
            .unwrap_or_else(|_| std::os::unix::process::ExitStatusExt::from_raw(1 << 8))
    }

    /// SIGINT now, SIGTERM after grace, SIGKILL after one third of kill grace. Calling twice is
    /// harmless.
    pub fn stop(&mut self) {
        self.control.claim_output();
        let (grace, kill_grace) = (self.control.grace, self.control.kill_grace);
        self.control.ladder(grace, kill_grace);
    }

    /// SIGKILL to the group now.
    pub fn kill(&mut self) {
        self.control.claim_output();
        self.control.kill_group();
    }
}

impl Drop for AgentProcess {
    fn drop(&mut self) {
        if self.status.is_none() {
            self.control.kill_group();
            self.status = Some(self.reap());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testing::Temp;
    use std::sync::atomic::AtomicBool;

    pub const SECOND: Duration = Duration::from_secs(1);

    /// A zombie is dead: in a container without an init nobody reaps an orphan.
    pub fn alive(pid: &str) -> bool {
        let pid = pid.trim();
        if cfg!(target_os = "linux") {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            return stat
                .rsplit_once(") ")
                .is_some_and(|(_, rest)| !rest.starts_with('Z'));
        }
        let pid = Pid::from_raw(pid.parse().unwrap()).unwrap();
        rustix::process::test_kill_process(pid).is_ok()
    }

    /// A process that is gone may still be a zombie of its new parent for a moment.
    pub async fn gone(pid: &str) -> bool {
        for _ in 0..200 {
            if !alive(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    struct Agent {
        temp: Temp,
        spawner: AgentSpawner,
    }

    fn agent_with(key: Option<&str>, proxy: &str) -> Agent {
        let temp = Temp::new();
        for dir in ["repo", "home", "tmp", "out", "run"] {
            std::fs::create_dir(temp.path(dir)).unwrap();
        }
        let transcript = Transcript::create(&temp.path("run"), 64 << 20).unwrap();
        let spawner = AgentSpawner {
            workspace: temp.path(""),
            egress_proxy_url: proxy.to_owned(),
            control: Control::new(SECOND, SECOND * 3 / 2),
            transcript: Arc::new(Mutex::new(transcript)),
            redactor: Arc::new(Redactor::new(key.map(str::to_owned))),
            used: AtomicBool::new(false),
        };
        Agent { temp, spawner }
    }

    fn agent() -> Agent {
        agent_with(None, "")
    }

    impl Agent {
        fn sh(&self, script: &str) -> AgentProcess {
            let args = [OsString::from("-c"), OsString::from(script)];
            self.spawner
                .spawn(Path::new("/bin/sh"), &args, &[], b"the prompt\n".to_vec())
                .unwrap()
        }

        fn out(&self, name: &str) -> String {
            std::fs::read_to_string(self.temp.path("out").join(name)).unwrap()
        }
    }

    async fn lines(process: &mut AgentProcess) -> (Vec<Option<Value>>, ExitStatus) {
        let mut lines = Vec::new();
        loop {
            match process.next().await {
                AgentLine::Json(v) => lines.push(Some(v)),
                AgentLine::Garbage => lines.push(None),
                AgentLine::Eof(status) => return (lines, status),
            }
        }
    }

    #[test]
    fn only_process_1_kills_and_collects() {
        for (pid, kills, waits) in [(2, 0, 0), (1, 1, 4)] {
            let (mut killed, mut waited) = (0, 0);
            let mut answers = [Ok(()), Err(Errno::INTR), Ok(()), Err(Errno::CHILD)].into_iter();
            kill_and_collect_as(
                pid,
                || killed += 1,
                || {
                    waited += 1;
                    answers.next().unwrap()
                },
            );
            assert_eq!((killed, waited), (kills, waits), "pid {pid}");
        }
    }

    #[test]
    fn an_orphan_is_collected_and_the_exit_of_the_agent_is_still_seen() {
        let sh = |script: &str| {
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", script]).stdin(Stdio::piped());
            command.spawn().unwrap()
        };
        let orphan = Pid::from_child(&sh("exit 0"));
        let mut agent = sh("read line; exit 7");
        let leader = Pid::from_child(&agent);
        let input = std::cell::RefCell::new(agent.stdin.take());
        // A zombie still takes signal 0; a collected process does not.
        let there = |pid| rustix::process::test_kill_process(pid).is_ok();
        // So that a collector that takes nothing fails the test and does not hang it.
        let looks = std::cell::Cell::new(0);
        wait_for_exit(
            leader,
            Some(|| {
                looks.set(looks.get() + 1);
                if !there(orphan) || looks.get() > 100 {
                    // The agent ends now, so that the collecting meets its zombie.
                    drop(input.take());
                    std::thread::sleep(Duration::from_millis(300));
                }
                vec![orphan, leader]
            }),
        );
        assert!(!there(orphan), "the orphan was not collected");
        assert_eq!(agent.wait().unwrap().code(), Some(7));
    }

    #[test]
    fn relative_and_empty_entries_leave_the_path() {
        let path = OsStr::new("/usr/bin::.:bin:/bin:../x");
        assert_eq!(absolute_entries(path), "/usr/bin:/bin");
    }

    #[tokio::test]
    async fn the_agent_gets_a_closed_environment_its_prompt_and_repo_as_cwd() {
        let a = agent_with(None, "http://127.0.0.1:9");
        let args = [
            OsString::from("-c"),
            OsString::from("env > ../out/env; pwd > ../out/pwd; cat > ../out/stdin; exit 3"),
        ];
        let extra = [("ADDED", OsString::from("1"))];
        let mut process = a
            .spawner
            .spawn(
                Path::new("/bin/sh"),
                &args,
                &extra,
                b"the prompt\n".to_vec(),
            )
            .unwrap();
        let (none, status) = lines(&mut process).await;
        assert!(none.is_empty());
        assert_eq!(status.code(), Some(3));
        assert_eq!(a.out("stdin"), "the prompt\n");
        assert!(a.out("pwd").trim_end().ends_with("/repo"));
        let mut names: Vec<_> = a
            .out("env")
            .lines()
            .map(|l| l.split('=').next().unwrap().to_owned())
            // What `sh` sets by itself.
            .filter(|n| !["PWD", "SHLVL", "_", "OLDPWD"].contains(&n.as_str()))
            .collect();
        names.sort();
        let mut expected = vec![
            "ADDED",
            "HOME",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "TMPDIR",
            "WB_OUTPUT_DIR",
        ];
        expected.extend(base_env().iter().map(|(k, _)| *k));
        expected.sort();
        assert_eq!(names, expected);
        assert!(
            a.out("env")
                .contains(&format!("HOME={}", a.temp.path("home").display()))
        );
    }

    #[tokio::test]
    async fn the_agent_inherits_no_descriptor_of_the_worker() {
        use crate::artifacts::OutDir;
        let script = "for n in 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19; do \
                      if (: <&$n) 2>/dev/null; then echo $n; fi; done";
        // The shell opens descriptors of its own for a redirection: compare with a plain `sh` that
        // runs the same text.
        let script = format!("{{ {script}; }} > fds");
        let plain = Temp::new();
        std::process::Command::new("/bin/sh")
            .args(["-c", &script])
            .current_dir(plain.path(""))
            .status()
            .unwrap();
        let expected = std::fs::read_to_string(plain.path("fds")).unwrap();
        let a = agent();
        let _out = OutDir::open(&a.temp.path("out")).unwrap();
        let mut process = a.sh(&script);
        lines(&mut process).await;
        let got = std::fs::read_to_string(a.temp.path("repo/fds")).unwrap();
        assert_eq!(got, expected);
    }

    #[tokio::test]
    async fn lines_are_redacted_into_the_transcript_and_a_line_above_4_mib_is_garbage() {
        let a = agent_with(Some("wb-test-api-key-0001"), "");
        // The key is written as an escape in one value and plain in a line that is no JSON.
        let mut process = a.sh(concat!(
            r#"printf '%s\n' '{"k":"\u0077b-test-api-key-0001"}' 'no json wb-test-api-key-0001'; "#,
            "head -c 4194305 /dev/zero | tr '\\0' x; echo; printf '{\"last\":1}'",
        ));
        let (got, _) = lines(&mut process).await;
        let clean = serde_json::json!({"k": "[REDACTED:api-key]"});
        let last = serde_json::json!({"last": 1});
        assert_eq!(got, [Some(clean), None, None, Some(last)]);
        let mut transcript = a.spawner.transcript.lock().unwrap();
        let mut text = Vec::new();
        transcript.line(b"end");
        std::io::Read::read_to_end(&mut transcript.within(1 << 20).unwrap().0, &mut text).unwrap();
        assert_eq!(
            String::from_utf8(text).unwrap(),
            "{\"k\":\"[REDACTED:api-key]\"}\nno json [REDACTED:api-key]\n\
             [a line above 4 MiB was dropped]\n{\"last\":1}\nend\n"
        );
    }

    #[tokio::test]
    async fn the_ladder_sends_int_then_term_then_kill_at_its_times() {
        let a = agent();
        // It notes both signals and stays; only SIGKILL ends it. Not `sh`: bash 3.2, the one of macOS,
        // now and then loses a signal it has a trap for.
        let script = r#"$| = 1; open(F, ">>", "../out/sig") or die; for my $s (qw(INT TERM)) { $SIG{$s} = sub { syswrite F, "$s\n" } } print "{}\n"; select(undef, undef, undef, 0.02) while 1"#;
        let args = [OsString::from("-e"), OsString::from(script)];
        let mut process = a
            .spawner
            .spawn(Path::new("/usr/bin/perl"), &args, &[], Vec::new())
            .unwrap();
        assert!(matches!(process.next().await, AgentLine::Json(_)));
        let start = std::time::Instant::now();
        process.stop();
        process.stop();
        let (_, status) = lines(&mut process).await;
        let took = start.elapsed();
        // grace 1 s, then a third of 1.5 s.
        assert!(took >= SECOND * 3 / 2, "{took:?}");
        assert!(took < SECOND * 5 / 2, "{took:?}");
        assert_eq!(a.out("sig"), "INT\nTERM\n");
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9)
        );
    }

    #[tokio::test]
    async fn eof_does_not_wait_for_a_child_that_holds_stdout_and_that_child_dies() {
        let a = agent();
        let mut process = a.sh("sleep 30 & echo $! > ../out/child; echo '{}'");
        let start = std::time::Instant::now();
        let (got, status) = lines(&mut process).await;
        assert!(start.elapsed() < SECOND * 5);
        assert_eq!((got.len(), status.code()), (1, Some(0)));
        assert!(gone(&a.out("child")).await);
        assert!(matches!(process.next().await, AgentLine::Eof(_)));
        assert!(a.spawner.control.reason() == Some(Reason::Output));
    }

    #[tokio::test]
    async fn kill_and_drop_end_the_whole_group() {
        for kill in [true, false] {
            let a = agent();
            let mut process = a.sh("sleep 30 & echo $$ $!; echo $$ > ../out/leader; \
                                    echo $! > ../out/child; echo '{}'; wait");
            while !matches!(process.next().await, AgentLine::Json(_)) {}
            if kill {
                process.kill();
                lines(&mut process).await;
            }
            drop(process);
            assert!(gone(&a.out("leader")).await);
            assert!(gone(&a.out("child")).await);
        }
    }

    #[tokio::test]
    async fn a_reader_that_pauses_loses_no_line() {
        let a = agent();
        let mut process = a.sh("i=0; while [ $i -lt 20 ]; do echo '{}'; i=$((i+1)); done");
        // The agent has ended; its lines wait in the pipe.
        tokio::time::sleep(SECOND / 3).await;
        for _ in 0..10 {
            assert!(matches!(process.next().await, AgentLine::Json(_)));
        }
        tokio::time::sleep(SECOND * 2).await;
        let (rest, _) = lines(&mut process).await;
        assert_eq!(rest.len(), 10);
    }

    #[tokio::test]
    async fn a_leader_that_left_its_group_is_still_killed() {
        let a = agent();
        let args = [
            OsString::from("-e"),
            OsString::from(
                "$| = 1; setpgrp(0, getpgrp(getppid())) or die; print \"{}\\n\"; sleep 20",
            ),
        ];
        let mut process = a
            .spawner
            .spawn(Path::new("/usr/bin/perl"), &args, &[], Vec::new())
            .unwrap();
        assert!(matches!(process.next().await, AgentLine::Json(_)));
        let start = std::time::Instant::now();
        process.kill();
        let (_, status) = lines(&mut process).await;
        assert!(start.elapsed() < SECOND * 5);
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9)
        );
    }

    #[test]
    fn the_first_reason_stays() {
        let control = Control::new(SECOND, SECOND);
        control.claim_output();
        control.request(Reason::User, SECOND, SECOND);
        assert!(control.reason() == Some(Reason::Output));
        assert!(!*control.cancelled().borrow());

        let control = Control::new(SECOND, SECOND);
        control.request(Reason::User, SECOND, SECOND);
        control.request(Reason::Timeout, SECOND, SECOND);
        control.claim_output();
        assert!(control.reason() == Some(Reason::User));
        assert!(*control.cancelled().borrow());
    }

    #[tokio::test]
    async fn an_agent_starts_once_and_not_after_a_stop() {
        let a = agent();
        let _first = a.sh("true");
        let again = a.spawner.spawn(Path::new("/bin/sh"), &[], &[], Vec::new());
        assert!(again.is_err());

        let b = agent();
        b.spawner.control.request(Reason::User, SECOND, SECOND);
        let refused = b.spawner.spawn(Path::new("/bin/sh"), &[], &[], Vec::new());
        assert!(refused.is_err());
    }

    #[test]
    fn stderr_is_redacted_and_ends_at_1_mib() {
        let redactor = Redactor::new(Some("wb-test-api-key-0001".into()));
        let mut long = b"key wb-test-api-key-0001\n".to_vec();
        long.resize(MAX_STDERR + 100_000, b'.');
        let mut from = long.as_slice();
        let mut to = Vec::new();
        pump_stderr(&mut from, &redactor, &mut to);
        assert!(from.is_empty(), "all of it is read");
        let to = String::from_utf8(to).unwrap();
        assert!(to.starts_with("agent: key [REDACTED:api-key]\nagent: ..."));
        let shorter = "wb-test-api-key-0001".len() - "[REDACTED:api-key]".len();
        // Without the marks and the ends of lines, the one of the agent's own included.
        let kept: usize = to.lines().map(|l| l.len() - "agent: ".len()).sum();
        assert_eq!(kept, MAX_STDERR - shorter - 1);
    }

    #[test]
    fn a_line_of_the_agent_cannot_pass_for_one_of_the_worker_or_drive_a_terminal() {
        let mut from: &[u8] = b"wb-worker: forged\n\x1b[2J\rwb-worker: again\t\xc2\x9b\nlast";
        let mut to = Vec::new();
        pump_stderr(&mut from, &Redactor::new(None), &mut to);
        assert_eq!(
            String::from_utf8(to).unwrap(),
            "agent: wb-worker: forged\nagent: \\x1b[2J\\x0dwb-worker: again\t\\xc2\\x9b\n\
             agent: last\n"
        );
    }

    #[test]
    fn the_leader_is_not_reaped_while_the_live_group_is_held() {
        let held = LIVE_GROUP.lock().unwrap_or_else(PoisonError::into_inner);
        let control = Control::new(SECOND, SECOND);
        // The first step of the reaping waits for the lock.
        let reaping = std::thread::spawn(move || control.set_group(None));
        std::thread::sleep(SECOND / 20);
        assert!(!reaping.is_finished());
        drop(held);
        reaping.join().unwrap();
    }

    #[test]
    fn a_stop_after_the_run_is_decided_is_still_heard() {
        let control = Control::new(SECOND, SECOND);
        control.claim_output();
        assert!(!control.stop_overdue());
        // The times of the `Cancel` count, not those of the `Start`.
        control.request(Reason::User, Duration::ZERO, Duration::ZERO);
        assert!(control.stop_overdue());
    }

    #[test]
    fn the_scan_ends_at_grace_and_two_thirds_of_kill_grace_after_the_first_stop() {
        let control = Control::new(SECOND, SECOND);
        let before = Instant::now();
        control.request(Reason::User, SECOND * 3, SECOND * 3);
        control.request(Reason::Timeout, SECOND * 60, SECOND * 60);
        let end = control.state().scan_end.unwrap();
        assert!(end >= before + SECOND * 5 && end < before + SECOND * 6);
        // Times no clock can hold end nothing, and panic nowhere.
        let control = Control::new(SECOND, SECOND);
        control.request(Reason::User, Duration::MAX, Duration::MAX);
        assert!(!control.stop_overdue());
    }

    #[tokio::test]
    async fn a_detached_child_costs_one_wait_for_both_pipes() {
        let a = agent();
        // It leaves the group before the agent ends, and holds stdout and stderr.
        let mut process = a.sh(
            "perl -e 'setpgrp(0, 0) or die; open F, q(>), q(../out/moved); sleep 4' & \
             while [ ! -e ../out/moved ]; do sleep 0.01; done",
        );
        let start = std::time::Instant::now();
        lines(&mut process).await;
        assert!(start.elapsed() < DRAIN * 9 / 5, "{:?}", start.elapsed());
    }
}
