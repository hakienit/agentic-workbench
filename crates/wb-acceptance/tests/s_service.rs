//! WB-009 part A, the daemon as a service (task A-03): 9A-01 to 9A-10 against the systemd units and
//! the LaunchAgent of `deploy/service/`, with the real `wb-server serve` as the control plane.
//!
//! THESE TESTS START SERVICES AND USE SUDO. They run only in the two hosted jobs of `ci.yml`, after
//! `scripts/service-check.sh <os>` installed the units by the written steps:
//!
//! ```text
//! cargo test -p wb-acceptance --test s_service -- --ignored --test-threads=1
//! ```
//!
//! The `s_wb010_*` tests (WB-010 part C, at the end of the file) are different: the installed units
//! talk to the fake control plane of `n_common`, not to the real server, which would acknowledge the
//! events that they read. They need `wb-fake-agent` (`WB_FAKE_AGENT_BIN`, else
//! `target/wb-acceptance/debug/`).
//!
//! Every test is `#[ignore]`d and its first statement refuses unless `WB_SERVICE_TESTS=1` and
//! `RUNNER_ENVIRONMENT=github-hosted`. One machine has one user unit, one system unit and one
//! agent, so the tests run one at a time; each stops the service first and enrolls a new node with
//! `--force`, over what an earlier test left.
//!
//! The Linux tests are tests on Linux only and the macOS tests on macOS only. Both are compiled on
//! both, so a build on either one checks all of the file.
#![allow(
    dead_code,
    reason = "the tests of the other OS are compiled here and are not tests"
)]

mod a_common;
mod b_common;
mod n_common;
#[path = "support/node.rs"]
mod node;
mod support;

use std::collections::BTreeMap;
use std::future::Future;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use node::{Ended, Node, agent, count, daemon_events, dump, report, started};
use serde_json::{Value, json};
use support::feed::{Dispatch, append, commands_log, private_file, regular_files};
use support::hello::{self, Cgroup};
use support::sandbox::{
    Proc, STOPS, Stops, SweepArg, allowed, connected, fake_agent, guard, host_name, is_launcher,
    is_worker, listener, marked, network, private_address, procs, sudo,
};
use uuid::Uuid;
use wb_proto::pb::EventType as Kind;
use wb_proto::pb::platform_event::Payload;

use b_common::*;
use n_common::{ask_token, field, mint, org, text_of, token_of};
use tokio::io::AsyncWriteExt as _;

/// `RestartSec` of the units and `ThrottleInterval` of the agent.
const DELAY: Duration = Duration::from_secs(10);

/// "No new process starts during three restart delays" (9A-04, 9A-05).
const WATCH: Duration = Duration::from_secs(30);

/// Longest wait for one thing; a slow hosted runner is inside it.
const LIMIT: Duration = Duration::from_secs(90);

const BINARY: &str = "/usr/local/bin/wb-daemon";

/// The written steps. Every command a test runs on the service is a command of this text.
const README: &str = include_str!("../../../deploy/service/README.md");

/// The lines of `wb-daemon` for exit 3 and for the two forms of exit 4.
const DISABLED: &str = "wb-daemon: this node is disabled on the control plane";
const CHANGED: &str = "wb-daemon: identity changed, start again";
const NOT_ACCEPTED: &str = "wb-daemon: the certificate of this node is no longer accepted";

// ---- the guard ----

/// Not ignored: the refusal is proven by every run of the suite.
#[test]
fn the_guard_needs_both_variables() {
    let by = |user: &str, service: Option<&str>, runner: Option<&str>| {
        allowed(
            |name| match name {
                "WB_SERVICE_TESTS" => service.map(str::to_string),
                "RUNNER_ENVIRONMENT" => runner.map(str::to_string),
                other => panic!("the guard reads {other}"),
            },
            user,
        )
    };
    let with = |service, runner| by("runner", service, runner);
    assert!(with(Some("1"), Some("github-hosted")));
    // Both variables set, on the machine of a person.
    for user in ["root", "someone", ""] {
        assert!(!by(user, Some("1"), Some("github-hosted")), "{user:?}");
    }
    for (service, runner) in [
        (None, None),
        (Some("1"), None),
        (None, Some("github-hosted")),
        (Some("1"), Some("self-hosted")),
        (Some("0"), Some("github-hosted")),
        (Some("true"), Some("github-hosted")),
        (Some(""), Some("")),
    ] {
        assert!(!with(service, runner), "{service:?} {runner:?}");
    }
}

// ---- commands ----

/// A command of the written steps, as it is written there.
fn written(command: &'static str) -> &'static str {
    assert!(
        README.contains(command),
        "deploy/service/README.md does not give the command `{command}`"
    );
    command
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
    User,
    System,
    Agent,
}

impl Unit {
    fn start(self) -> &'static str {
        written(match self {
            Unit::User => "systemctl --user enable --now wb-daemon",
            Unit::System => "sudo systemctl enable --now wb-daemon",
            Unit::Agent => {
                "launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/wb-daemon.plist"
            }
        })
    }

    /// "Start again after exit 3 or 4".
    fn again(self) -> &'static str {
        written(match self {
            Unit::User => "systemctl --user restart wb-daemon",
            Unit::System => "sudo systemctl restart wb-daemon",
            Unit::Agent => "launchctl kickstart gui/$(id -u)/wb-daemon",
        })
    }

    fn status(self) -> &'static str {
        written(match self {
            Unit::User | Unit::Agent => "/usr/local/bin/wb-daemon status",
            Unit::System => {
                "sudo -u wb-daemon /usr/local/bin/wb-daemon status --data-dir /var/lib/wb-daemon"
            }
        })
    }

    fn enroll(self) -> &'static str {
        written(match self {
            Unit::User | Unit::Agent => "/usr/local/bin/wb-daemon enroll",
            Unit::System => {
                "sudo -u wb-daemon /usr/local/bin/wb-daemon enroll --data-dir /var/lib/wb-daemon"
            }
        })
    }

    /// The state of the service and its last log lines, for the message of a failure.
    fn diagnostics(self) -> String {
        let script = match self {
            Unit::User => {
                "systemctl --user show wb-daemon -p ActiveState,SubState,Result,MainPID,NRestarts,ExecMainStatus; \
                 journalctl --user -u wb-daemon -n 30 --no-pager"
            }
            Unit::System => {
                "systemctl show wb-daemon -p ActiveState,SubState,Result,MainPID,NRestarts,ExecMainStatus; \
                 sudo journalctl -u wb-daemon -n 30 --no-pager"
            }
            // Only these lines: the whole answer of `launchctl print` holds an environment.
            Unit::Agent => {
                "launchctl print gui/$(id -u)/wb-daemon | grep -E 'state =|pid =|runs =|last exit'; \
                 tail -n 30 ~/Library/Logs/wb-daemon/wb-daemon.log"
            }
        };
        format!("--- {self:?} unit ---\n{}", redacted(&read(script)))
    }
}

/// No token or key in a message of a test, whatever a log may hold.
fn redacted(text: &str) -> String {
    text.lines()
        .map(|line| {
            let secret = line.contains("wbenroll1.") || line.contains("PRIVATE KEY");
            if secret { "[line redacted]" } else { line }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// What a quick command that only reads prints, both streams.
fn read(script: &str) -> String {
    let out = std::process::Command::new("bash")
        .args(["-c", script])
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|e| panic!("cannot run bash: {e}"));
    text_of(&out)
}

fn spawn(script: &str) -> tokio::process::Child {
    tokio::process::Command::new("bash")
        .args(["-c", script])
        // A directory that the user `wb-daemon` can read too.
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap_or_else(|e| panic!("cannot run bash: {e}"))
}

async fn sh(script: &str, stdin: Option<&str>) -> Output {
    let mut child = spawn(script);
    let mut pipe = child.stdin.take().expect("piped stdin");
    if let Some(text) = stdin {
        let _ = pipe.write_all(text.as_bytes()).await;
    }
    drop(pipe);
    tokio::time::timeout(LIMIT, child.wait_with_output())
        .await
        .unwrap_or_else(|_| panic!("`{script}` did not end in time"))
        .unwrap_or_else(|e| panic!("cannot wait for `{script}`: {e}"))
}

/// Runs a command that must succeed.
async fn run(unit: Unit, script: &str, stdin: Option<&str>) -> Output {
    let out = sh(script, stdin).await;
    assert!(
        out.status.success(),
        "`{script}` failed ({}): {}\n{}",
        out.status,
        redacted(&text_of(&out)),
        unit.diagnostics()
    );
    out
}

/// Waits for a condition; on a timeout the message holds the state and the log of the service.
async fn wait<F, Fut>(unit: Unit, what: &str, mut condition: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let end = Instant::now() + LIMIT;
    while !condition().await {
        assert!(
            Instant::now() < end,
            "gave up after {} s waiting for: {what}\n{}",
            LIMIT.as_secs(),
            unit.diagnostics()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

// ---- the node ----

struct Ctx {
    w: World,
    org: String,
}

impl Ctx {
    async fn new(slug: &str) -> Ctx {
        let w = b_common::world().await;
        let org = org(&w, slug).await;
        Ctx { w, org }
    }

    async fn token(&self) -> String {
        mint(&self.w, &self.w.admin, "personal", &self.org).await
    }

    /// `enroll --force` as written, with the token on stdin. Returns the node id.
    async fn enroll(&self, unit: Unit, token: &str) -> String {
        let script = format!("{} --force", unit.enroll());
        let out = run(unit, &script, Some(&format!("{token}\n"))).await;
        field(&out, "node_id")
    }

    /// The service is stopped and the machine is a new node of this control plane.
    async fn fresh(&self, unit: Unit) -> String {
        stop(unit).await;
        let token = self.token().await;
        self.enroll(unit, &token).await
    }

    async fn node_status(&self, id: &str) -> String {
        let sql = format!("SELECT status FROM execution_node WHERE id = '{id}'");
        texts(&self.w.owner, &sql).await.pop().unwrap_or_default()
    }

    /// `status` says `process: running` and the control plane sees the node.
    async fn running(&self, unit: Unit, id: &str) {
        wait(unit, "`status` to print `process: running`", || async {
            let out = sh(unit.status(), None).await;
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .any(|l| l == "process: running")
        })
        .await;
        wait(unit, "the node to be online", || async {
            self.node_status(id).await == "online"
        })
        .await;
    }

    /// A new node whose service was started by the documented command.
    async fn started(&self, unit: Unit) -> String {
        let id = self.fresh(unit).await;
        run(unit, unit.start(), None).await;
        self.running(unit, &id).await;
        id
    }

    /// Exit 3: an administrator disables the node.
    async fn disable(&self, id: &str) {
        let path = format!("{API}/nodes/{id}/disable");
        let r = send(&self.w.admin, "POST", &path, None).await;
        assert_eq!(status(&r), 200, "disable: {}", r.text());
    }

    /// Exit 4: `enroll --force` with a re-enrollment token beside the running daemon. The server
    /// refuses the old certificate, and the daemon finds another identity on the disk.
    async fn replace_identity(&self, unit: Unit, id: &str) {
        let r = ask_token(&self.w.admin, "personal", &self.org, None, Some(id)).await;
        let token = token_of(&self.w, &r);
        assert_eq!(self.enroll(unit, &token).await, id, "another node");
    }
}

async fn stop(unit: Unit) {
    match unit {
        // Fails when nothing runs or the unit failed, which is fine.
        Unit::User => sh("systemctl --user stop wb-daemon", None).await,
        Unit::System => sh("sudo systemctl stop wb-daemon", None).await,
        Unit::Agent => sh("launchctl bootout gui/$(id -u)/wb-daemon", None).await,
    };
    if unit == Unit::Agent {
        wait(unit, "the agent to be unloaded", || async {
            !sh("launchctl print gui/$(id -u)/wb-daemon", None)
                .await
                .status
                .success()
                && agent_pid().is_none()
        })
        .await;
    }
}

/// An `enroll` that waits for its token, so it holds the data directory and `run` exits 1.
struct Holder(tokio::process::Child);

impl Holder {
    async fn take(unit: Unit) -> Holder {
        let script = format!("exec {} --force", unit.enroll());
        let mut holder = Holder(spawn(&script));
        let probe = format!("{} --force", unit.enroll());
        wait(unit, "an `enroll` to hold the data directory", || {
            // The probe takes the lock for a moment too: a holder that met it starts again.
            if holder.0.try_wait().expect("try_wait").is_some() {
                holder = Holder(spawn(&script));
            }
            async {
                // Lets the holder reach the lock first, so the probe does not win every time.
                tokio::time::sleep(Duration::from_secs(1)).await;
                // An empty token: the probe changes nothing and sends nothing.
                let out = sh(&probe, Some("\n")).await;
                text_of(&out).contains("an enroll or a renewal is running")
            }
        })
        .await;
        assert!(
            holder.0.try_wait().expect("try_wait").is_none(),
            "the holder ended\n{}",
            unit.diagnostics()
        );
        holder
    }

    /// The end of its input ends it, with no identity changed.
    async fn release(mut self) {
        drop(self.0.stdin.take());
        tokio::time::timeout(LIMIT, self.0.wait())
            .await
            .expect("the holder did not end")
            .expect("wait for the holder");
    }
}

// ---- systemd ----

/// The effective properties of the unit.
fn show(unit: Unit) -> BTreeMap<String, String> {
    let scope = if unit == Unit::User { "--user " } else { "" };
    read(&format!("systemctl {scope}show wb-daemon"))
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn prop(unit: Unit, name: &str) -> String {
    show(unit).remove(name).unwrap_or_default()
}

fn number(unit: Unit, name: &str) -> u64 {
    let text = prop(unit, name);
    text.parse()
        .unwrap_or_else(|_| panic!("{name} is `{text}`, not a number\n{}", unit.diagnostics()))
}

/// The process ended with `code` and the unit is failed.
async fn unit_ended(unit: Unit, code: u64) {
    wait(unit, "the unit to fail", || async {
        let s = show(unit);
        s.get("ActiveState").is_some_and(|v| v == "failed")
            && s.get("MainPID").is_some_and(|v| v == "0")
    })
    .await;
    assert_eq!(
        number(unit, "ExecMainStatus"),
        code,
        "exit code\n{}",
        unit.diagnostics()
    );
}

/// No new process during three restart delays.
async fn unit_stays_stopped(unit: Unit) {
    let what = |s: BTreeMap<String, String>| {
        [
            "MainPID",
            "NRestarts",
            "ActiveState",
            "ExecMainStartTimestampMonotonic",
        ]
        .map(|name| s.get(name).cloned().unwrap_or_default())
    };
    let before = what(show(unit));
    let end = Instant::now() + WATCH;
    while Instant::now() < end {
        assert_eq!(
            what(show(unit)),
            before,
            "a new process, or a new state\n{}",
            unit.diagnostics()
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// The exit time of the process that just ended, read while systemd waits to restart it.
async fn exit_time(unit: Unit) -> u64 {
    let mut at = 0;
    wait(unit, "the process to end", || {
        let s = show(unit);
        if s.get("MainPID").is_some_and(|v| v == "0") {
            at = s
                .get("ExecMainExitTimestampMonotonic")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
        }
        std::future::ready(at != 0)
    })
    .await;
    at
}

/// Exactly one new process after `ended_at`, not sooner than the delay, and it stays.
async fn one_restart(ctx: &Ctx, unit: Unit, id: &str, restarts: u64, ended_at: u64) {
    wait(unit, "one restart", || async {
        number(unit, "NRestarts") == restarts + 1 && number(unit, "MainPID") != 0
    })
    .await;
    let pid = number(unit, "MainPID");
    let gap = Duration::from_micros(
        number(unit, "ExecMainStartTimestampMonotonic").saturating_sub(ended_at),
    );
    assert!(
        gap >= DELAY,
        "started again after {gap:?}\n{}",
        unit.diagnostics()
    );
    ctx.running(unit, id).await;
    let end = Instant::now() + DELAY + Duration::from_secs(5);
    while Instant::now() < end {
        assert_eq!(
            (number(unit, "NRestarts"), number(unit, "MainPID")),
            (restarts + 1, pid),
            "a second restart\n{}",
            unit.diagnostics()
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

// ---- launchd ----

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").expect("HOME"))
}

fn agent_pid() -> Option<u32> {
    read("pgrep -f '^/usr/local/bin/wb-daemon run'")
        .lines()
        .next()
        .and_then(|l| l.trim().parse().ok())
}

/// The start time of a process in whole seconds, `None` when it has ended.
fn start_second(pid: u32) -> Option<u64> {
    read(&format!(
        "export LC_ALL=C; at=$(ps -o lstart= -p {pid}) && date -j -f '%a %b %e %T %Y' \"$(echo $at)\" +%s"
    ))
    .trim()
    .parse()
    .ok()
}

/// The log file of the written steps.
fn agent_log() -> String {
    written("~/Library/Logs/wb-daemon/wb-daemon.log");
    let path = home().join("Library/Logs/wb-daemon/wb-daemon.log");
    String::from_utf8_lossy(&std::fs::read(path).unwrap_or_default()).into_owned()
}

fn lines_with(texts: &[&str]) -> usize {
    agent_log()
        .lines()
        .filter(|l| texts.iter().any(|t| l.contains(t)))
        .count()
}

/// Does `what`, then waits until the daemon printed one of `texts` once more and no process runs.
async fn agent_ends<F: Future<Output = ()>>(texts: &[&str], what: F) {
    let before = lines_with(texts);
    what.await;
    wait(Unit::Agent, &format!("the line `{}`", texts[0]), || async {
        lines_with(texts) > before && agent_pid().is_none()
    })
    .await;
}

/// No new process during three restart delays: none is seen, and none wrote a line.
async fn agent_stays_stopped() {
    let before = agent_log().len();
    let end = Instant::now() + WATCH;
    while Instant::now() < end {
        assert!(
            agent_pid().is_none() && agent_log().len() == before,
            "a new process\n{}",
            Unit::Agent.diagnostics()
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn new_pid(old: Option<u32>) -> (u32, u64) {
    let mut found = None;
    wait(Unit::Agent, "a new daemon process", || {
        found = agent_pid()
            .filter(|pid| Some(*pid) != old)
            .and_then(|pid| Some((pid, start_second(pid)?)));
        std::future::ready(found.is_some())
    })
    .await;
    found.expect("waited for it")
}

/// The same process runs for longer than the delay.
async fn agent_keeps(pid: u32) {
    let end = Instant::now() + DELAY + Duration::from_secs(5);
    while Instant::now() < end {
        assert_eq!(
            agent_pid(),
            Some(pid),
            "another process\n{}",
            Unit::Agent.diagnostics()
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Two starts, in whole seconds of the kernel: a gap of 10 s or more reads as 9 or more.
fn assert_apart(first: u64, second: u64) {
    assert!(
        second.saturating_sub(first) >= DELAY.as_secs() - 1,
        "two starts {} s apart\n{}",
        second.saturating_sub(first),
        Unit::Agent.diagnostics()
    );
}

// ---- files (9A-10) ----

/// No line but a comment may name a token, a key, a password or set the environment.
fn assert_no_secret(name: &str, text: &str) {
    for line in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
        let lower = line.to_lowercase();
        for word in [
            "wbenroll",
            "token",
            "password",
            "secret",
            "private key",
            "environment",
        ] {
            assert!(!lower.contains(word), "{name} has a line with `{word}`");
        }
    }
}

fn assert_binary() {
    let meta = std::fs::metadata(BINARY).expect("the installed binary");
    assert_eq!(
        (meta.uid(), meta.mode() & 0o7777),
        (0, 0o755),
        "{BINARY}: owner and mode"
    );
}

// ---- Linux ----

/// 9A-01: the user unit, started by the documented command.
#[cfg_attr(
    target_os = "linux",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn t9a01_the_user_unit_starts_the_daemon() {
    guard();
    let ctx = Ctx::new("a01").await;
    ctx.started(Unit::User).await;
    stop(Unit::User).await;
    ctx.w.server.finish().await;
}

/// 9A-02: the system unit, with the daemon enrolled as `wb-daemon` in `/var/lib/wb-daemon`.
#[cfg_attr(
    target_os = "linux",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn t9a02_the_system_unit_starts_the_daemon() {
    guard();
    let ctx = Ctx::new("a02").await;
    ctx.started(Unit::System).await;
    assert_eq!(
        read("ps -o user:32= -p $(systemctl show wb-daemon -p MainPID --value)").trim(),
        "wb-daemon",
        "the user of the process"
    );
    stop(Unit::System).await;
    ctx.w.server.finish().await;
}

/// 9A-04: after exit 3 and after exit 4 neither unit starts a new process.
#[cfg_attr(
    target_os = "linux",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn t9a04_no_new_process_after_exit_3_or_4() {
    guard();
    let ctx = Ctx::new("a04").await;
    for unit in [Unit::User, Unit::System] {
        let id = ctx.started(unit).await;
        ctx.disable(&id).await;
        unit_ended(unit, 3).await;
        unit_stays_stopped(unit).await;

        let id = ctx.started(unit).await;
        ctx.replace_identity(unit, &id).await;
        unit_ended(unit, 4).await;
        unit_stays_stopped(unit).await;
        stop(unit).await;
    }
    ctx.w.server.finish().await;
}

/// 9A-06: a killed daemon and one that exits 1 are started again once, after the delay.
#[cfg_attr(
    target_os = "linux",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn t9a06_exit_1_or_a_kill_starts_one_new_process_after_the_delay() {
    guard();
    let ctx = Ctx::new("a06").await;
    for (unit, kill) in [
        (
            Unit::User,
            "systemctl --user kill --signal=SIGKILL wb-daemon",
        ),
        (
            Unit::System,
            "sudo systemctl kill --signal=SIGKILL wb-daemon",
        ),
    ] {
        // Killed.
        let id = ctx.started(unit).await;
        let restarts = number(unit, "NRestarts");
        run(unit, kill, None).await;
        let ended_at = exit_time(unit).await;
        one_restart(&ctx, unit, &id, restarts, ended_at).await;

        // Exit 1.
        stop(unit).await;
        let holder = Holder::take(unit).await;
        // Its exit code is not asserted: the daemon ends at once, by design.
        sh(unit.start(), None).await;
        let ended_at = exit_time(unit).await;
        assert_eq!(
            number(unit, "ExecMainStatus"),
            1,
            "exit code\n{}",
            unit.diagnostics()
        );
        let restarts = number(unit, "NRestarts");
        holder.release().await;
        one_restart(&ctx, unit, &id, restarts, ended_at).await;
        stop(unit).await;
    }
    ctx.w.server.finish().await;
}

/// 9A-08: after exit 4 the documented command starts the daemon again.
#[cfg_attr(
    target_os = "linux",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn t9a08_the_units_start_again_after_a_reenrollment() {
    guard();
    let ctx = Ctx::new("a08").await;
    for unit in [Unit::User, Unit::System] {
        let id = ctx.started(unit).await;
        ctx.replace_identity(unit, &id).await;
        unit_ended(unit, 4).await;
        run(unit, unit.again(), None).await;
        ctx.running(unit, &id).await;
        stop(unit).await;
    }
    ctx.w.server.finish().await;
}

/// 9A-10: the installed unit files, what systemd reads from them, and who can write what.
#[cfg_attr(
    target_os = "linux",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn t9a10_the_installed_units_and_their_permissions() {
    guard();
    let user_file = home().join(".config/systemd/user/wb-daemon.service");
    let system_file = PathBuf::from("/etc/systemd/system/wb-daemon.service");
    for (unit, path) in [(Unit::User, &user_file), (Unit::System, &system_file)] {
        let text = std::fs::read_to_string(path).expect("the installed unit");
        assert_no_secret(&path.display().to_string(), &text);
        assert!(text.lines().any(|l| l == "UMask=0077"), "{unit:?}: UMask");
        let s = show(unit);
        let got = |name: &str| s.get(name).cloned().unwrap_or_default();
        assert_eq!(got("FragmentPath"), path.display().to_string(), "{unit:?}");
        assert_eq!(got("UMask"), "0077", "{unit:?}");
        assert!(
            got("ExecStart").contains(&format!("path={BINARY} ;")),
            "{unit:?}: ExecStart is {}",
            got("ExecStart")
        );
        assert_eq!(got("Environment"), "", "{unit:?}");
    }
    assert_binary();
    assert_eq!(prop(Unit::System, "User"), "wb-daemon");
    let meta = std::fs::metadata(&system_file).expect("the unit file");
    assert_eq!((meta.uid(), meta.mode() & 0o7777), (0, 0o644));
    assert_eq!(
        read("stat -c '%a %U' /var/lib/wb-daemon").trim(),
        "700 wb-daemon"
    );
    // The control: the probe does say yes for what the user can write.
    run(
        Unit::System,
        "sudo -u wb-daemon test -w /var/lib/wb-daemon",
        None,
    )
    .await;
    // The directories too: whoever can write one can replace the file in it.
    for path in [
        BINARY,
        "/usr/local/bin",
        "/etc/systemd/system/wb-daemon.service",
        "/etc/systemd/system",
    ] {
        let out = sh(&format!("sudo -u wb-daemon test -w {path}"), None).await;
        assert_eq!(out.status.code(), Some(1), "wb-daemon can write {path}");
    }
}

// ---- macOS ----

/// 9A-03: the LaunchAgent, loaded by the documented command.
#[cfg_attr(
    target_os = "macos",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn t9a03_the_agent_starts_the_daemon() {
    guard();
    let ctx = Ctx::new("a03").await;
    ctx.started(Unit::Agent).await;
    stop(Unit::Agent).await;
    ctx.w.server.finish().await;
}

/// 9A-05: after exit 3 and after exit 4 launchd starts no new process.
#[cfg_attr(
    target_os = "macos",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn t9a05_no_new_process_after_exit_3_or_4() {
    guard();
    let ctx = Ctx::new("a05").await;
    let id = ctx.started(Unit::Agent).await;
    agent_ends(&[DISABLED], ctx.disable(&id)).await;
    agent_stays_stopped().await;

    let id = ctx.started(Unit::Agent).await;
    agent_ends(
        &[CHANGED, NOT_ACCEPTED],
        ctx.replace_identity(Unit::Agent, &id),
    )
    .await;
    agent_stays_stopped().await;
    stop(Unit::Agent).await;
    ctx.w.server.finish().await;
}

/// 9A-07: a killed daemon and one that exits 1 are started again once; the two starts are not
/// closer than the delay (from start to start, PM 2026-12-24).
#[cfg_attr(
    target_os = "macos",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn t9a07_exit_1_or_a_kill_starts_one_new_process_and_starts_are_apart() {
    guard();
    let ctx = Ctx::new("a07").await;

    // Killed, within 5 s of its start.
    let id = ctx.fresh(Unit::Agent).await;
    let loaded = Instant::now();
    run(Unit::Agent, Unit::Agent.start(), None).await;
    let (pid, first) = new_pid(None).await;
    run(Unit::Agent, &format!("kill -KILL {pid}"), None).await;
    assert!(
        loaded.elapsed() < Duration::from_secs(5),
        "killed too late to say anything about the delay: {:?}",
        loaded.elapsed()
    );
    let (next, second) = new_pid(Some(pid)).await;
    assert_apart(first, second);
    ctx.running(Unit::Agent, &id).await;
    agent_keeps(next).await;

    // Exit 1. That process is too short to be seen: its line marks a second at or after its start.
    stop(Unit::Agent).await;
    let holder = Holder::take(Unit::Agent).await;
    let busy = "an enroll or a renewal is running";
    let before = lines_with(&[busy]);
    run(Unit::Agent, Unit::Agent.start(), None).await;
    wait(Unit::Agent, "the daemon to exit 1", || async {
        lines_with(&[busy]) > before
    })
    .await;
    let first = std::time::UNIX_EPOCH.elapsed().expect("a clock").as_secs();
    holder.release().await;
    let (pid, second) = new_pid(None).await;
    assert_apart(first, second);
    ctx.running(Unit::Agent, &id).await;
    agent_keeps(pid).await;
    assert_eq!(
        lines_with(&[busy]),
        before + 1,
        "more than one failed start"
    );
    stop(Unit::Agent).await;
    ctx.w.server.finish().await;
}

/// 9A-08: after exit 4 the documented command starts the daemon again.
#[cfg_attr(
    target_os = "macos",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn t9a08_the_agent_starts_again_after_a_reenrollment() {
    guard();
    let ctx = Ctx::new("a08").await;
    let id = ctx.started(Unit::Agent).await;
    agent_ends(
        &[CHANGED, NOT_ACCEPTED],
        ctx.replace_identity(Unit::Agent, &id),
    )
    .await;
    run(Unit::Agent, Unit::Agent.again(), None).await;
    ctx.running(Unit::Agent, &id).await;
    stop(Unit::Agent).await;
    ctx.w.server.finish().await;
}

/// 9A-09: the log file of the written steps holds the line of exit 3 and of exit 4.
#[cfg_attr(
    target_os = "macos",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn t9a09_the_log_file_says_why_the_daemon_stopped() {
    guard();
    let ctx = Ctx::new("a09").await;
    let id = ctx.started(Unit::Agent).await;
    // `agent_ends` waits for one more line in that file.
    agent_ends(&[DISABLED], ctx.disable(&id)).await;
    let id = ctx.started(Unit::Agent).await;
    agent_ends(
        &[CHANGED, NOT_ACCEPTED],
        ctx.replace_identity(Unit::Agent, &id),
    )
    .await;
    stop(Unit::Agent).await;
    ctx.w.server.finish().await;
}

/// 9A-10: the installed plist and its permissions.
#[cfg_attr(
    target_os = "macos",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn t9a10_the_installed_agent_and_its_permissions() {
    guard();
    let path = home().join("Library/LaunchAgents/wb-daemon.plist");
    let meta = std::fs::metadata(&path).expect("the installed agent");
    assert_eq!(meta.mode() & 0o7777, 0o600, "mode of the plist");
    let out = run(
        Unit::Agent,
        "plutil -convert json -o - ~/Library/LaunchAgents/wb-daemon.plist",
        None,
    )
    .await;
    assert_no_secret("the plist", &String::from_utf8_lossy(&out.stdout));
    let plist: serde_json::Value = serde_json::from_slice(&out.stdout).expect("JSON");
    assert_eq!(
        plist["ProgramArguments"],
        serde_json::json!([BINARY, "run", "--launchd"])
    );
    assert_eq!(plist["Umask"], 0o077);
    let log_dir = home().join("Library/Logs/wb-daemon");
    let log = log_dir.join("wb-daemon.log").display().to_string();
    assert_eq!(plist["StandardErrorPath"], log.as_str());
    assert_eq!(plist["StandardOutPath"], log.as_str());
    let meta = std::fs::metadata(&log_dir).expect("the log directory");
    assert_eq!(meta.mode() & 0o7777, 0o700, "mode of the log directory");
    assert_binary();
}

// ---- WB-010 part C: the sandbox under the installed units (WB-010-tasks-c.md section 9, job S) ------

const BOTH: [Unit; 2] = [Unit::User, Unit::System];

/// An installed unit that takes test work from the fake control plane, which acknowledges nothing.
/// A real server acknowledges, and the daemon then deletes the spool that these tests read. The node
/// is enrolled beside the unit and then copied into its data folder.
struct Installed {
    unit: Unit,
    /// Plane, ids and repository; its own data folder is only where the files came from.
    node: Node,
    data: PathBuf,
    /// Repository, agent, feed and stops; the unit's user owns it.
    work: PathBuf,
    drop_in: PathBuf,
    stops: Stops,
}

fn text(path: &Path) -> &str {
    path.to_str().expect("UTF-8")
}

impl Installed {
    /// Started, with `process` reported. `vars` go to the unit's environment; `stops`: the daemon
    /// waits at its two stops.
    async fn new(unit: Unit, vars: &[(&str, &str)], stops: bool) -> Installed {
        guard();
        stop(unit).await;
        let (owner, data, drop_ins) = match unit {
            Unit::User => (
                "runner",
                home().join(".local/state/wb-daemon"),
                home().join(".config/systemd/user/wb-daemon.service.d"),
            ),
            _ => (
                "wb-daemon",
                PathBuf::from("/var/lib/wb-daemon"),
                PathBuf::from("/etc/systemd/system/wb-daemon.service.d"),
            ),
        };
        let both = format!("{owner}:{owner}");
        let work = PathBuf::from(format!("/var/lib/wb-s-{}", Uuid::now_v7().simple()));
        sudo(&[
            "install",
            "-d",
            "-m",
            "0755",
            "-o",
            "runner",
            "-g",
            "runner",
            text(&work),
        ]);
        // Root's: a program of the daemon belongs to root or to the daemon's user.
        let agent = work.join("wb-fake-agent");
        sudo(&["install", "-m", "0755", text(&fake_agent()), text(&agent)]);
        let repo = work.join("repo");
        let node =
            Node::enrolled("max_workers = 4\n", &agent, text(&repo), Some(text(&repo))).await;
        private_file(&work.join("feed"), b"");
        let installed = Installed {
            unit,
            node,
            data,
            drop_in: drop_ins.join("wb-test.conf"),
            stops: Stops::new(&work),
            work,
        };
        let (data, work) = (text(&installed.data), text(&installed.work));
        sudo(&["chown", "-R", &both, work]);
        // The test, not the daemon's user, releases a stop.
        sudo(&["chmod", "0777", text(&installed.stops.0)]);

        if unit == Unit::User {
            std::fs::create_dir_all(data).expect("mkdir");
        } else {
            sudo(&[
                "install", "-d", "-m", "0700", "-o", owner, "-g", owner, data,
            ]);
        }
        sudo(&["find", data, "-mindepth", "1", "-delete"]);
        let from = format!("{}/.", installed.node.data().display());
        sudo(&["cp", "-a", &from, data]);
        if owner != "runner" {
            // The consent names the user of the daemon.
            let uid = sudo(&["id", "-u", owner]).stdout;
            let line = format!(
                "s/^user = .*/user = {}/",
                String::from_utf8_lossy(&uid).trim()
            );
            sudo(&["sed", "-i", &line, &format!("{data}/grants.toml")]);
        }
        sudo(&["chown", "-R", &both, data]);
        sudo(&["chmod", "0700", data]);

        let feed = installed.work.join("feed");
        let mut all = vec![("WB_TEST_FEED", text(&feed))];
        if stops {
            all.push(installed.stops.var());
        }
        all.extend_from_slice(vars);
        let mut conf = "[Service]\n".to_owned();
        for (name, value) in all {
            conf.push_str(&format!("Environment=\"{name}={value}\"\n"));
        }
        let local = installed.node.root().join("drop-in.conf");
        std::fs::write(&local, conf).expect("the drop-in");
        sudo(&[
            "install",
            "-D",
            "-m",
            "0644",
            text(&local),
            text(&installed.drop_in),
        ]);
        installed.systemctl(&["daemon-reload"]);
        run(unit, unit.start(), None).await;
        wait(unit, "`process` to be reported", || async {
            installed.node.reports().last() == Some(&true)
        })
        .await;
        installed
    }

    fn systemctl(&self, args: &[&str]) {
        let mut command = if self.unit == Unit::User {
            let mut command = std::process::Command::new("systemctl");
            command.arg("--user");
            command
        } else {
            let mut command = std::process::Command::new("sudo");
            command.args(["-n", "systemctl"]);
            command
        };
        let done = command.args(args).status().expect("systemctl");
        // Not in `drop`, where nothing may panic.
        if !std::thread::panicking() {
            assert!(done.success(), "systemctl {args:?}: {done}");
        }
    }

    /// Appends one command to the feed of the unit.
    fn offer(&self, command: &Dispatch) {
        let local = self.node.root().join("offer");
        let _ = std::fs::remove_file(&local);
        append(&local, &command.command(&self.node.id));
        let feed = self.work.join("feed");
        let script = "cat \"$1\" >> \"$2\"";
        sudo(&["sh", "-c", script, "sh", text(&local), text(&feed)]);
    }

    /// A copy of what the daemon wrote, readable by the test. Never the keys.
    fn look(&self) -> PathBuf {
        let seen = self.node.root().join("seen");
        sudo(&["rm", "-rf", text(&seen)]);
        std::fs::create_dir_all(&seen).expect("mkdir");
        let script = "for p in spool commands.log artifacts; do cp -a \"$1/$p\" \"$2/\" 2>/dev/null; \
                      done; chown -R runner \"$2\"";
        sudo(&["sh", "-c", script, "sh", text(&self.data), text(&seen)]);
        seen
    }

    fn is_closed(seen: &Path, command: &Dispatch) -> bool {
        commands_log(seen)
            .iter()
            .any(|l| l["state"] == "closed" && l["commandId"] == command.command_id.as_str())
    }

    /// The end of an offered command, which was not refused.
    async fn closed(&self, command: &Dispatch) -> (Ended, PathBuf) {
        let refused = |seen: &Path| {
            daemon_events(seen, &command.execution)
                .into_iter()
                .find_map(|e| match e.payload {
                    Some(Payload::TaskRejected(p)) => Some(p.reason),
                    _ => None,
                })
        };
        wait(self.unit, "the end of the command", || async {
            let seen = self.look();
            refused(&seen).is_some() || Installed::is_closed(&seen, command)
        })
        .await;
        let seen = self.look();
        assert_eq!(refused(&seen), None, "{:?}", self.unit);
        (Ended::read(&seen, &command.execution), seen)
    }

    async fn execute(&self, command: &Dispatch) -> (Ended, PathBuf) {
        self.offer(command);
        self.closed(command).await
    }

    /// One action of the fake agent; "not tried" is never a result.
    async fn attempt(
        &self,
        action: &[Value],
        change: impl FnOnce(&mut Dispatch),
    ) -> (Value, PathBuf, Dispatch) {
        let mut mode = vec![json!("try")];
        mode.extend_from_slice(action);
        let mut command = self.node.command(agent(Value::from(mode)));
        change(&mut command);
        let (ended, seen) = self.execute(&command).await;
        let found = report(&seen, &command.execution, "try").filter(|r| r["tried"] == true);
        let Some(found) = found else {
            panic!(
                "{:?}: not tried: {action:?}: {:?}",
                self.unit,
                ended.failure()
            );
        };
        (found, seen, command)
    }
}

impl Drop for Installed {
    fn drop(&mut self) {
        let quiet = |args: &[&str]| {
            let _ = std::process::Command::new("sudo")
                .arg("-n")
                .args(args)
                .status();
        };
        // The folder of the stops first: a daemon that waits at one would use up its stop time.
        quiet(&["rm", "-rf", text(&self.work)]);
        self.systemctl(&["stop", "wb-daemon"]);
        quiet(&["rm", "-rf", text(self.drop_in.parent().expect("a folder"))]);
        self.systemctl(&["daemon-reload"]);
        quiet(&["find", text(&self.data), "-mindepth", "1", "-delete"]);
    }
}

fn new_mark() -> (String, SweepArg) {
    let mark = format!("wbmark-{}", Uuid::now_v7().simple());
    (mark.clone(), SweepArg(mark))
}

/// 10C-07 under a unit: the marker is in the environment of the unit, so of the daemon.
#[cfg_attr(
    target_os = "linux",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn s_wb010_c07_a_marker_in_the_environment_of_the_unit_is_not_seen() {
    guard();
    for unit in BOTH {
        let (mark, _sweep) = new_mark();
        let installed = Installed::new(unit, &[("WB_MARK", &mark)], false).await;
        // Control: the marker is there, read from outside. The environment is never printed.
        let main = number(unit, "MainPID");
        let environ = sudo(&["cat", &format!("/proc/{main}/environ")]).stdout;
        assert!(
            String::from_utf8_lossy(&environ).contains(&mark),
            "control: {unit:?}: the daemon has no marker"
        );
        let action = [json!("scan"), json!("environ"), json!(mark)];
        let (seen, _, _) = installed.attempt(&action, |_| {}).await;
        assert_eq!(seen["found"], json!([]), "{unit:?}");
        let looked = seen["read"].as_u64().expect("read")
            + seen["unreadable"].as_array().expect("unreadable").len() as u64;
        assert!(
            looked >= 1,
            "{unit:?}: no other process was looked at: {seen}"
        );
    }
}

/// 10C-08 under a unit.
#[cfg_attr(
    target_os = "linux",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn s_wb010_c08_the_allowed_work_succeeds_under_the_units() {
    guard();
    let address = private_address().to_string();
    let (name, _back) = host_name(&address);
    for unit in BOTH {
        let installed = Installed::new(unit, &[], false).await;
        let read = [json!("read"), json!("a.txt")];
        assert_eq!(
            installed.attempt(&read, |_| {}).await.0["errno"],
            0,
            "{unit:?}"
        );

        let create = [json!("create"), json!("../out/made.txt")];
        let (made, seen, command) = installed.attempt(&create, |_| {}).await;
        assert_eq!(made["errno"], 0, "{unit:?}: out/");
        let copies = regular_files(&seen.join("artifacts").join(&command.execution));
        assert!(copies.iter().any(|(_, bytes)| bytes == b"x"), "{unit:?}");

        let (listening, port) = listener(&address);
        let proxy = [json!("proxy"), json!(format!("{name}:{port}"))];
        let allow = [(name.as_str(), port)];
        let (through, _, _) = installed
            .attempt(&proxy, |c| network(c, true, &allow))
            .await;
        assert_eq!(through["status"], 200, "{unit:?}: the allowed host");
        assert!(connected(&listening), "{unit:?}: the allowed host");
    }
}

/// 10C-09 under a unit, the daemon killed: an extra of job S. systemd kills the rest of the unit
/// itself here, so the proof of the daemon's own search is in `d_sandbox.rs`.
#[cfg_attr(
    target_os = "linux",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn s_wb010_c09_after_a_killed_daemon_nothing_is_left_at_a_stop() {
    guard();
    for unit in BOTH {
        let (mark, _sweep) = new_mark();
        let installed = Installed::new(unit, &[], true).await;
        let command = installed
            .node
            .command(agent(json!(["try", "detach", mark, "hang"])));
        installed.offer(&command);
        wait(unit, "the child of the agent", || async {
            !marked(&mark).is_empty()
        })
        .await;
        wait(unit, "WORKER_STARTED", || async {
            started(&installed.look(), &command.execution).is_some()
        })
        .await;
        let worker = started(&installed.look(), &command.execution)
            .expect("WORKER_STARTED")
            .worker_id;
        let ours = |p: &Proc| is_worker(p, &worker) || is_launcher(p, &worker);
        assert!(procs().iter().any(ours), "{unit:?}: no worker to find");

        let main = number(unit, "MainPID");
        // The main process only: `systemctl kill` signals every process of the unit, and the
        // child would die by the hand of the test.
        sudo(&["kill", "-9", &main.to_string()]);
        wait(unit, "the death of the child", || async {
            marked(&mark).is_empty()
        })
        .await;

        let mut seen_stops = Vec::new();
        let end = Instant::now() + LIMIT;
        while !Installed::is_closed(&installed.look(), &command) {
            for name in STOPS {
                if installed.stops.waits(name) {
                    assert!(marked(&mark).is_empty(), "{unit:?}: child at {name}");
                    assert!(!procs().iter().any(ours), "{unit:?}: worker at {name}");
                    seen_stops.push(name);
                    installed.stops.release(name);
                }
            }
            assert!(
                Instant::now() < end,
                "{unit:?}: not closed; stops: {seen_stops:?}\n{}",
                unit.diagnostics()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(seen_stops.contains(&"delete"), "{unit:?}: {seen_stops:?}");
        let ended = Ended::read(&installed.look(), &command.execution);
        assert!(ended.failure().is_some(), "{unit:?}: the execution");
        assert_ne!(number(unit, "MainPID"), main, "{unit:?}: a new daemon");
    }
}

/// What was really seen, in the log of the job also for a test that passes: a direct write to
/// stderr is not captured by the test harness. No key or token is ever in one.
fn fact(line: std::fmt::Arguments) {
    let _ = std::io::Write::write_fmt(
        &mut std::io::stderr(),
        format_args!("fact s_wb010: {line}\n"),
    );
}

/// The `cgroup` part of the newest report that names `isolation/process`.
fn claimed_cgroup(node: &Node) -> Value {
    use wb_proto::pb::daemon_message::Body;
    let received = node.plane.as_ref().expect("the control plane").received();
    let newest = received.iter().rev().find_map(|m| {
        let all = match &m.body {
            Some(Body::Hello(hello)) => &hello.capabilities,
            Some(Body::CapabilityReport(report)) => &report.capabilities,
            _ => return None,
        };
        all.iter().find(|c| c.key == "isolation/process")
    });
    let value = &newest.expect("`process` in a report").value;
    serde_json::to_value(value).expect("JSON")["cgroup"].clone()
}

/// Section 6, job S: the smallest limits that a policy can give.
#[cfg_attr(
    target_os = "linux",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn s_wb010_one_process_and_64_mib_run_and_never_end_with_71() {
    guard();
    for unit in BOTH {
        let installed = Installed::new(unit, &[], false).await;
        let process = || (number(unit, "MainPID"), number(unit, "NRestarts"));
        let before = process();

        let mut small = installed.node.command(dump());
        small.snapshot.limits.memory_mb = 64;
        small.snapshot.limits.max_processes = 1;
        let (ended, _) = installed.execute(&small).await;
        // The run reaches the agent or ends with the code of a limit. Never a launcher that
        // broke: that is 71 or `sandbox.setup_failed`, and it withdraws the profile.
        let isolation = ended.started.as_ref().map(|w| w.isolation.as_str());
        assert_eq!(isolation, Some("process"), "{:?}", ended.failure());
        let exit = ended.exited.as_ref().and_then(|(_, e)| e.exit_code);
        assert_ne!(exit, Some(71), "{unit:?}: the launcher broke");
        let code = ended.failure().map(|(code, _, _)| code);
        assert_ne!(code, Some("sandbox.setup_failed"), "{:?}", ended.failure());
        let reached = count(&ended.worker, Kind::ExecutionStarted) == 1;
        assert!(
            code.is_some_and(|c| c.starts_with("limit.")) || (reached && code.is_none()),
            "{unit:?}: agent reached: {reached}; {:?}",
            ended.failure()
        );

        // `process` is still offered, by the same daemon.
        let command = installed.node.command(dump());
        let (after, _) = installed.execute(&command).await;
        assert_eq!(after.failure(), None, "{unit:?}");
        assert_eq!(installed.node.reports().last(), Some(&true), "{unit:?}");
        assert_eq!(process(), before, "{unit:?}: not the same process");

        // A cgroup was really used. Without one the watchdog takes over in silence, and a broken
        // `Delegate=yes` would pass everything above. Looked at while a worker runs, with limits
        // that neither a default nor the fixture has.
        let (mark, _sweep) = new_mark();
        let mut staying = installed
            .node
            .command(agent(json!(["try", "detach", mark, "hang"])));
        staying.snapshot.limits.memory_mb = 512;
        staying.snapshot.limits.max_processes = 100;
        staying.snapshot.limits.cpu_cores = 3;
        installed.offer(&staying);
        wait(unit, "the child of the agent", || async {
            !marked(&mark).is_empty()
        })
        .await;
        let worker = started(&installed.look(), &staying.execution).expect("WORKER_STARTED");
        let leaf = Path::new("/sys/fs/cgroup")
            .join(prop(unit, "ControlGroup").trim_start_matches('/'))
            .join(format!("worker-{}", worker.worker_id));
        // The leaf belongs to the daemon's user and is closed to others: `sudo` reads it.
        let cat = |args: &[&str]| {
            let out = sudo(args).stdout;
            String::from_utf8_lossy(&out).trim().to_owned()
        };
        let read = |file: &str| cat(&["cat", text(&leaf.join(file))]);
        let owned = cat(&["stat", "-c", "%U %a", text(&leaf)]);
        fact(format_args!("{unit:?}: leaf {} is {owned}", leaf.display()));
        assert!(
            procs()
                .iter()
                .any(|p| p.pid == worker.pid && is_launcher(p, &worker.worker_id)),
            "{unit:?}: {} is not the outer process",
            worker.pid
        );

        // The processes: the outer one, process 1 of the launcher and the detached child.
        let members: Vec<u32> = read("cgroup.procs")
            .lines()
            .map(|l| l.parse().expect("a pid"))
            .collect();
        let first: Vec<u32> = procs()
            .iter()
            .filter(|p| p.parent == worker.pid)
            .map(|p| p.pid)
            .collect();
        let child: Vec<u32> = marked(&mark).iter().map(|p| p.pid).collect();
        fact(format_args!(
            "{unit:?}: cgroup.procs {members:?}; outer {}; below it {first:?}; detached {child:?}",
            worker.pid
        ));
        assert!(!first.is_empty() && !child.is_empty(), "{unit:?}");
        for pid in [worker.pid].iter().chain(&first).chain(&child) {
            assert!(
                members.contains(pid),
                "{unit:?}: {pid} is not in the cgroup"
            );
        }

        // The limits. 160 is our own part of `pids.max`.
        let claimed = claimed_cgroup(&installed.node);
        let files = cat(&["ls", text(&leaf)]);
        let cpu = files.lines().any(|f| f == "cpu.max");
        let cpu_max = cpu.then(|| read("cpu.max"));
        let (memory_max, pids_max) = (read("memory.max"), read("pids.max"));
        fact(format_args!(
            "{unit:?}: claimed {claimed}; memory.max {memory_max}; pids.max {pids_max}; \
             cpu.max {cpu_max:?}"
        ));
        assert_eq!(memory_max, "536870912", "{unit:?}");
        assert_eq!(pids_max, "260", "{unit:?}");
        assert_eq!(claimed["processes"], true, "{unit:?}");
        assert_eq!(claimed["cpu"], cpu, "{unit:?}: the report and the leaf");
        // Whether a user unit gets the `cpu` controller is open (section 9 of the design).
        assert!(cpu || unit == Unit::User, "{unit:?}: no cpu.max");
        if let Some(cpu_max) = cpu_max {
            assert_eq!(cpu_max, "300000 100000", "{unit:?}");
        }

        // The end of the leaf: the outer process dies, everything with it, and the daemon
        // removes the folder. `try_exists`: a refused look is no proof that it is gone.
        sudo(&["kill", "-9", &worker.pid.to_string()]);
        let (ended, _) = installed.closed(&staying).await;
        let there = leaf.try_exists().expect("a look at the leaf");
        fact(format_args!(
            "{unit:?}: after the kill: {:?}; leaf there: {there}; detached alive: {}",
            ended.failure(),
            marked(&mark).len()
        ));
        assert!(ended.failure().is_some(), "{unit:?}: a killed worker");
        assert!(marked(&mark).is_empty(), "{unit:?}: the child lives");
        assert!(!there, "{unit:?}: the leaf is still there");
    }
}

// ---- WB-012 T11: a bomb inside the limits of the worker (12E-08 to 12E-10), system unit only ------
//
// Written from `docs/specs/WB-012-tasks-2.md` (T10 and T11). The bombs of the fake agent do nothing
// unless the test creates `out/go` with the limit that it read from the cgroup of this worker, and
// they end at `out/stop`. The order of each test is fixed:
//
// 1. The agent waits for `out/go`. The test finds the cgroup of this worker and reads `pids.max` and
//    `memory.max`. If one is missing, is `max` or is not the limit that the policy asked for, the
//    test fails and never creates `go`.
// 2. It creates `out/go` with the value that it read (`pids.max` for `fork-bomb`, `memory.max` for
//    `eat-memory`), through a temporary name and a rename.
// 3. It reads the counters while the bomb runs, and then creates `out/stop`. It creates `stop`
//    also when an assertion fails (`Stop`).
// 4. A report "not tried" or "cap reached" fails the test: the first proves nothing, the second
//    says that the limit did not hold.
//
// Run only by the job `service-linux`. Not one of these starts a bomb anywhere else: they are no
// tests on macOS, and on Linux they are ignored and refuse behind `guard()`.

/// How long a bomb is watched before `out/stop`. The criterion says 30 s: the agent is told 60 s (its most) and ends at `out/stop`.
const BOMB_WATCH: Duration = Duration::from_secs(35);

/// `sudo -n <args>`: true when it succeeded. The folder `out/` belongs to the user of the daemon.
fn as_root(args: &[&str]) -> bool {
    guard();
    std::process::Command::new("sudo")
        .arg("-n")
        .args(args)
        .status()
        .is_ok_and(|s| s.success())
}

/// A file as root reads it; `None` when it cannot be read (the folder is gone, or the kernel has no
/// such file).
fn cat_as_root(path: &Path) -> Option<String> {
    guard();
    let out = std::process::Command::new("sudo")
        .args(["-n", "cat"])
        .arg(path)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Creates `out/stop` when it goes out of scope, also when the test panics.
struct Stop(PathBuf);

impl Drop for Stop {
    fn drop(&mut self) {
        // `sudo` directly, as `Restore::drop` does: `guard()` can panic, and a panic in a drop
        // during an unwind aborts the process and skips the cleanup of `Installed`.
        let quiet = |args: &[&str]| {
            std::process::Command::new("sudo")
                .arg("-n")
                .args(args)
                .status()
                .is_ok_and(|s| s.success())
        };
        let _ = hello::stop_gate_with(&self.0, quiet);
    }
}

/// One bomb, offered to the installed daemon and waiting for its start gate.
struct Bomb {
    command: Dispatch,
    /// `out/` of the attempt, on the host.
    out: PathBuf,
    /// The cgroup of this worker.
    leaf: PathBuf,
    pids: hello::Limit,
    memory: hello::Limit,
}

impl Bomb {
    /// Step 1. `max_processes` and `memory_mb` are the limits of the policy: `pids.max` must be the
    /// first plus the 160 of the launcher, and `memory.max` the second in bytes.
    async fn offer(
        installed: &Installed,
        action: Value,
        max_processes: u64,
        memory_mb: u64,
    ) -> Bomb {
        let unit = installed.unit;
        let mut mode = vec![json!("try")];
        mode.extend(action.as_array().expect("an action").iter().cloned());
        let mut command = installed.node.command(agent(Value::from(mode)));
        command.snapshot.limits.max_processes = max_processes;
        command.snapshot.limits.memory_mb = memory_mb;
        // Long enough for the watch and the end of the agent.
        command.timeout_ms = 300_000;
        installed.offer(&command);

        let mut worker = None;
        wait(unit, "WORKER_STARTED", || {
            worker = started(&installed.look(), &command.execution);
            let there = worker.is_some();
            async move { there }
        })
        .await;
        let worker = worker.expect("WORKER_STARTED");
        let leaf = Path::new("/sys/fs/cgroup")
            .join(prop(unit, "ControlGroup").trim_start_matches('/'))
            .join(format!("worker-{}", worker.worker_id));
        wait(unit, "the cgroup of the worker", || {
            let there = cat_as_root(&leaf.join("pids.max")).is_some();
            async move { there }
        })
        .await;
        let found = attempt_out(installed, &command.execution).await;

        let cgroup = cgroup_of(&leaf);
        let limit = |file: &str, want: u64| {
            let limit = cgroup
                .limit(file)
                .unwrap_or_else(|e| panic!("{unit:?}: no bomb is started: {e}"));
            assert_eq!(
                limit.value(),
                want,
                "{unit:?}: {file} is not the limit of the policy: no bomb is started"
            );
            limit
        };
        let pids = limit("pids.max", max_processes + 160);
        let memory = limit("memory.max", memory_mb * 1024 * 1024);
        Bomb {
            command,
            out: found,
            leaf,
            pids,
            memory,
        }
    }

    fn cgroup(&self) -> Cgroup<impl Fn(&str) -> Option<String> + use<>> {
        cgroup_of(&self.leaf)
    }

    /// Step 2: the start gate, with the limit that was read.
    fn go(&self, limit: hello::Limit) {
        hello::go_gate_with(&self.out, limit, as_root).expect("the start gate");
    }

    /// Step 3, the end: `out/stop`, and the end of the attempt. The report of the agent.
    ///
    /// The gate may not be writable because the attempt already ended: a limit that kills the
    /// whole leaf (`memory.oom.group`) is followed by the removal of the leaf and of the workspace,
    /// `out/` with them. That is no failure. A gate that cannot be written while the leaf is still
    /// there is one.
    async fn stop(&self, installed: &Installed) -> (Ended, Value) {
        if hello::stop_gate_with(&self.out, as_root).is_err() {
            assert!(
                cat_as_root(&self.leaf.join("memory.max")).is_none(),
                "the stop gate cannot be written and the attempt is still running"
            );
        }
        let (ended, seen) = installed.closed(&self.command).await;
        let found = report(&seen, &self.command.execution, "try");
        (ended, found.unwrap_or(Value::Null))
    }
}

fn cgroup_of(leaf: &Path) -> Cgroup<impl Fn(&str) -> Option<String> + use<>> {
    let leaf = leaf.to_owned();
    Cgroup(move |file| cat_as_root(&leaf.join(file)))
}

/// `<data>/work/<execution>-<fence>/out` of an attempt, once it is there (`Entry::name`).
async fn attempt_out(installed: &Installed, execution: &str) -> PathBuf {
    let glob = format!("{}/work/{execution}-*/out", installed.data.display());
    let mut found = String::new();
    wait(installed.unit, "the folder out/ of the attempt", || {
        let script = format!("ls -d {glob} 2>/dev/null; true");
        let listed = sudo(&["sh", "-c", &script]).stdout;
        found = String::from_utf8_lossy(&listed)
            .lines()
            .next()
            .unwrap_or("")
            .to_owned();
        let there = !found.is_empty();
        async move { there }
    })
    .await;
    PathBuf::from(found)
}

/// One look at the steps file: when, and how many whole lines (`None`: no file).
type Look = (Instant, Option<usize>);

/// The numbered steps of the fake agent (`["steps", count, interval_ms]`), looked at from the
/// outside by a thread of the test: each look is `(time, lines)`, `None` when the file is gone.
/// Only whole lines count (a line is written in two pieces). Every look is also checked: the
/// lines are exactly 1 to n, so a gap or a duplicate is kept in `bad`.
struct StepsLook {
    looks: std::sync::Arc<std::sync::Mutex<Vec<Look>>>,
    bad: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl StepsLook {
    /// Looks every 50 ms until the file has `count` lines, is gone, or 200 s have passed.
    fn start(file: PathBuf, count: usize) -> StepsLook {
        let looks = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let bad = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (seen, wrong) = (looks.clone(), bad.clone());
        let thread = std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(200);
            let mut started = false;
            while Instant::now() < end {
                let text = cat_as_root(&file);
                let now = Instant::now();
                let lines = text.map(|t| {
                    let whole = t.rfind('\n').map_or("", |i| &t[..=i]);
                    whole.lines().map(str::to_owned).collect::<Vec<_>>()
                });
                let n = lines.as_ref().map(Vec::len);
                if let Some(lines) = &lines {
                    let right = lines
                        .iter()
                        .enumerate()
                        .all(|(i, l)| l.parse::<usize>().ok() == Some(i + 1));
                    if !right {
                        wrong.lock().unwrap().push(format!("{lines:?}"));
                    }
                    started |= n > Some(0);
                }
                seen.lock().unwrap().push((now, n));
                if n.is_none() && started || n == Some(count) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        StepsLook {
            looks,
            bad,
            thread: Some(thread),
        }
    }

    /// The line count of the newest look, `None` when there is no look or no file.
    fn latest(&self) -> Option<usize> {
        self.looks.lock().unwrap().last().and_then(|(_, n)| *n)
    }

    /// Waits for the end of the thread; the looks and the wrong ones.
    fn finish(mut self) -> (Vec<Look>, Vec<String>) {
        self.thread
            .take()
            .expect("a thread")
            .join()
            .expect("the look");
        let looks = self.looks.lock().unwrap().clone();
        (looks, self.bad.lock().unwrap().clone())
    }
}

/// The lines of the steps file at the last look before `at`.
fn lines_before(looks: &[Look], at: Instant) -> usize {
    looks
        .iter()
        .take_while(|(t, _)| *t <= at)
        .filter_map(|(_, n)| *n)
        .last()
        .unwrap_or(0)
}

/// Step 4 for `fork-bomb`: tried, and the limit held.
fn bomb_report_holds(found: &Value) {
    assert_eq!(found["tried"], true, "not tried: {found}");
    let ended = found["ended"].as_str().unwrap_or_default();
    assert_ne!(ended, "cap reached", "the limit did not hold: {found}");
    assert!(found["highest"].as_u64().is_some(), "no count: {found}");
}

/// The number after `name` in `/proc/vmstat`.
fn vmstat(name: &str) -> u64 {
    let text = std::fs::read_to_string("/proc/vmstat").expect("/proc/vmstat");
    text.lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')?.trim().parse().ok())
        .unwrap_or_else(|| panic!("no {name} in /proc/vmstat"))
}

/// `MemAvailable` in bytes.
fn mem_available() -> u64 {
    let text = std::fs::read_to_string("/proc/meminfo").expect("/proc/meminfo");
    let kib: u64 = text
        .lines()
        .find_map(|l| {
            l.strip_prefix("MemAvailable:")?
                .trim()
                .strip_suffix("kB")?
                .trim()
                .parse()
                .ok()
        })
        .expect("MemAvailable");
    kib * 1024
}

fn heartbeats(installed: &Installed) -> usize {
    use wb_proto::pb::daemon_message::Body;
    let plane = installed.node.plane.as_ref().expect("the control plane");
    plane
        .received()
        .iter()
        .filter(|m| matches!(m.body, Some(Body::Heartbeat(_))))
        .count()
}

/// The watch of the counters of a fork bomb, until `BOMB_WATCH` has passed or the cgroup is gone:
/// the highest `pids.current` of a sample, and the longest time between two heartbeats that reached
/// the plane. `between` runs once, about the middle of the watch.
struct Watched {
    highest: u64,
    longest_gap: Duration,
    gone: bool,
}

async fn watch_pids(installed: &Installed, bomb: &Bomb, mut between: impl AsyncFnMut()) -> Watched {
    let cgroup = bomb.cgroup();
    let end = Instant::now() + BOMB_WATCH;
    let middle = Instant::now() + BOMB_WATCH / 2;
    let (mut seen, mut at) = (heartbeats(installed), Instant::now());
    let mut out = Watched {
        highest: 0,
        longest_gap: Duration::ZERO,
        gone: false,
    };
    let mut middle_done = false;
    while Instant::now() < end {
        let n = heartbeats(installed);
        out.longest_gap = out.longest_gap.max(at.elapsed());
        if n != seen {
            (seen, at) = (n, Instant::now());
        }
        match cgroup.number("pids.current") {
            Some(current) => out.highest = out.highest.max(current),
            None => {
                out.gone = true;
                break;
            }
        }
        if !middle_done && Instant::now() >= middle {
            middle_done = true;
            between().await;
        }
    }
    out.longest_gap = out.longest_gap.max(at.elapsed());
    out
}

/// 12E-08: the number of processes of the attempt never goes above the limit of part C.
#[cfg_attr(
    target_os = "linux",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn s_wb012_e08_a_fork_bomb_never_goes_above_the_limit_of_the_worker() {
    guard();
    let unit = Unit::System;
    let installed = Installed::new(unit, &[], false).await;
    let bomb = Bomb::offer(&installed, json!(["fork-bomb", 60, "in-a-limit"]), 100, 512).await;
    let _stop = Stop(bomb.out.clone());
    let cgroup = bomb.cgroup();
    let ceiling = bomb.pids.value();

    bomb.go(bomb.pids);
    let watched = watch_pids(&installed, &bomb, async || {}).await;
    // The counters are read while the bomb still runs; the leaf is there until `out/stop`.
    let peak = cgroup.number("pids.peak");
    let events = cgroup.events("pids.events");
    let current = cgroup.number("pids.current");
    fact(format_args!(
        "12E-08: highest sample {}; pids.peak {peak:?}; pids.events {events:?}; pids.max {ceiling}",
        watched.highest
    ));
    let (_, found) = bomb.stop(&installed).await;

    assert!(
        !watched.gone && current.is_some(),
        "the cgroup was gone before the bomb was read"
    );
    bomb_report_holds(&found);
    assert!(
        events.get("max").copied().unwrap_or(0) > 0,
        "the bomb never reached the limit: {events:?}"
    );
    match peak {
        Some(peak) => assert!(
            peak <= 100 + 160,
            "pids.peak {peak} is above maxProcesses + 160"
        ),
        None => {
            // A kernel without `pids.peak`: `pids.max` has the right value (read above), the kernel
            // refused a `fork`, and no sample was above the limit. The peak itself was not read.
            fact(format_args!("12E-08: this kernel has no pids.peak"));
            assert!(watched.highest <= ceiling, "a sample above pids.max");
        }
    }
    assert!(watched.highest <= ceiling, "a sample above pids.max");
}

/// 12E-09: while the bomb runs the heartbeats leave on time, and a second execution keeps its
/// progress.
///
/// Three executions of one daemon (`max_workers` is 4): the steps (`["steps", 160, 500]`: the
/// numbers 1 to 160 in `out/steps.progress`, one every 500 ms, 80 s) are offered first, then the
/// bomb, then in the middle of the watch an execution that dumps and ends. "Keeps its progress" is
/// the steps file: a thread of the test looks at it every 50 ms, and the test asserts that the
/// file ends as exactly 1 to 160 with no gap and no duplicate in any look, that lines came before
/// the bomb, during its window and after its stop, and that during the window no line waited more
/// than 3 intervals (the look has its own delay, which this limit leaves room for). The beat of the
/// daemon: no gap above 3 times the interval of `Welcome`.
///
/// Not covered: the steps are written by the agent, not events of the platform; there is no
/// `EXECUTION_PROGRESS` of numbered steps in the protocol that this run could count at the control
/// plane. The file is the evidence that the agent was not starved.
#[cfg_attr(
    target_os = "linux",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn s_wb012_e09_a_fork_bomb_does_not_stop_the_heartbeats_or_a_second_execution() {
    guard();
    // The heartbeat of `Welcome` in the fake control plane (`n_common`: `heartbeat_interval_ms`).
    const INTERVAL: Duration = Duration::from_millis(1_000);
    const STEPS: usize = 160;
    const STEP_MS: u64 = 500;
    let unit = Unit::System;
    let installed = Installed::new(unit, &[], false).await;

    // The steps run first, and are already running when the bomb is offered.
    let mut steps = installed
        .node
        .command(agent(json!(["steps", STEPS, STEP_MS])));
    steps.timeout_ms = 300_000;
    installed.offer(&steps);
    let steps_file = attempt_out(&installed, &steps.execution)
        .await
        .join("steps.progress");
    let looking = StepsLook::start(steps_file, STEPS);
    // The bomb is offered only when the steps are really running: at least 2 lines seen.
    let running_since = Instant::now();
    while looking.latest().is_none_or(|n| n < 2) {
        assert!(
            running_since.elapsed() < LIMIT,
            "the steps execution wrote fewer than 2 lines in {LIMIT:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let bomb = Bomb::offer(&installed, json!(["fork-bomb", 60, "in-a-limit"]), 100, 512).await;
    let _stop = Stop(bomb.out.clone());
    let cgroup = bomb.cgroup();

    let go_at = Instant::now();
    bomb.go(bomb.pids);
    // About the middle of the watch the second execution is offered. It must start and end while
    // the bomb runs: its own clock marks are taken, and `None` below would mean "never offered".
    let second = installed.node.command(dump());
    let offered_at = std::cell::Cell::new(None);
    let watched = watch_pids(&installed, &bomb, async || {
        offered_at.set(Some(Instant::now()));
        installed.offer(&second);
    })
    .await;
    let offered_at = offered_at.get();
    let (after, _) = installed.closed(&second).await;
    let closed_at = Instant::now();
    // The bomb is read after the second execution ended: still there, and at its limit.
    let still = cgroup.number("pids.current");
    let events = cgroup.events("pids.events");
    // `failure()` is `None` when the second execution has no `EXECUTION_FAILED`: it succeeded.
    // `offered .. before its end` is an upper limit of its duration: `closed_at` is taken after the
    // watch, not at the end of the execution.
    fact(format_args!(
        "12E-09: longest gap between heartbeats {:?}; second execution offered at most {:?} before \
         the look at its end, worker {:?}, failure {:?}, completed {}",
        watched.longest_gap,
        offered_at.map(|at| closed_at.duration_since(at)),
        after.started.as_ref().map(|w| w.isolation.as_str()),
        after.failure(),
        count(&after.worker, Kind::ExecutionCompleted)
    ));
    let stop_at = Instant::now();
    let (_, found) = bomb.stop(&installed).await;

    // The steps go on after the stop, to their end. The thread ends with the file at 160 lines.
    let (looks, bad) = tokio::task::spawn_blocking(move || looking.finish())
        .await
        .expect("the look at the steps");
    let (steps_ended, steps_seen) = installed.closed(&steps).await;

    assert!(!watched.gone && still.is_some(), "the bomb ended early");
    bomb_report_holds(&found);
    assert!(
        events.get("max").copied().unwrap_or(0) > 0,
        "the bomb never reached the limit: {events:?}"
    );
    // Stopped by the test: it was still running when the second execution ended.
    assert_eq!(found["ended"], "stop gate", "{found}");
    // The second execution was really measured: offered while the bomb ran, its worker started in
    // the sandbox (a rejected or never started command has no worker), and it ended before the stop.
    assert!(
        offered_at.is_some_and(|at| at < closed_at && closed_at < stop_at),
        "the second execution was not offered during the watch: {offered_at:?}"
    );
    let worker = after
        .started
        .as_ref()
        .expect("WORKER_STARTED of the second execution");
    assert_eq!(worker.isolation, "process", "the second execution");
    assert!(
        after.exited.is_some(),
        "WORKER_EXITED of the second execution is missing"
    );
    assert!(
        watched.longest_gap <= INTERVAL * 3,
        "a gap of {:?} between heartbeats",
        watched.longest_gap
    );
    assert_eq!(after.failure(), None, "the second execution");
    assert_eq!(count(&after.worker, Kind::ExecutionCompleted), 1);

    // The steps: the progress of an execution that was running when the bomb started.
    assert!(
        bad.is_empty(),
        "a look at the steps found a gap or a duplicate: {bad:?}"
    );
    // The end of the file: the daemon keeps what the worker collects from `out/` under the sha256
    // of its content, so the copy is found by content. A look can miss the last line between its
    // write and the removal of the workspace, which is why the copy is the proof of the end.
    let want: String = (1..=STEPS).map(|n| format!("{n}\n")).collect();
    let kept = regular_files(&steps_seen.join("artifacts").join(&steps.execution));
    assert!(
        kept.iter().any(|(_, bytes)| bytes == want.as_bytes()),
        "no kept evidence holds exactly 1 to {STEPS}: {} files kept, the last look {:?}",
        kept.len(),
        looks.last().and_then(|(_, n)| *n)
    );
    assert_eq!(steps_ended.failure(), None, "the steps execution");
    assert_eq!(count(&steps_ended.worker, Kind::ExecutionCompleted), 1);
    let (before, at_stop) = (lines_before(&looks, go_at), lines_before(&looks, stop_at));
    fact(format_args!(
        "12E-09: steps: {before} lines before the bomb, {at_stop} at its stop, {STEPS} at the end; {} looks",
        looks.len()
    ));
    assert!(before >= 1, "no step before the bomb: nothing to keep");
    assert!(
        at_stop > before,
        "no step during the bomb: {before} before, {at_stop} at the stop"
    );
    assert!(
        at_stop < STEPS,
        "the steps ended before the stop ({at_stop} of {STEPS}): the lines after it were not proven"
    );
    // The longest time that a line waited while the bomb ran. A look sees a line up to one look
    // late, which the limit of 3 intervals has room for.
    let (mut previous, mut changed, mut stall) = (before, go_at, Duration::ZERO);
    for (at, n) in looks.iter().filter(|(t, _)| *t >= go_at && *t <= stop_at) {
        // The wait up to this look, then the reset when it saw a new line.
        stall = stall.max(at.duration_since(changed));
        if let Some(n) = n.filter(|n| *n > previous) {
            (previous, changed) = (n, *at);
        }
    }
    // And from the last new line to the stop: the end of the window is not a look.
    stall = stall.max(stop_at.saturating_duration_since(changed));
    fact(format_args!(
        "12E-09: the longest wait for a step during the bomb: {stall:?}"
    ));
    assert!(
        stall <= Duration::from_millis(STEP_MS) * 3,
        "a step waited {stall:?} while the bomb ran (limit 3 intervals)"
    );
}

/// The growth of a counter of `memory.events` between two readings.
fn gained(
    before: &std::collections::BTreeMap<String, u64>,
    after: &std::collections::BTreeMap<String, u64>,
    key: &str,
) -> u64 {
    let at = |m: &std::collections::BTreeMap<String, u64>| m.get(key).copied().unwrap_or(0);
    at(after).saturating_sub(at(before))
}

/// 12E-10: the memory of the attempt never goes above `memoryMb`, and the host keeps its memory.
///
/// The kernel kills the whole leaf at the limit (`memory.oom.group`), and the daemon then removes
/// the leaf and the workspace. So nothing is read from the leaf for the verdict: `max` and
/// `oom_kill` are taken as a difference of `memory.events` of the cgroup of the unit, which counts
/// its descendants and outlives the leaf; `memory.swap.max` is read before `go`; and the peak comes
/// from `max_rss_bytes` of `WORKER_EXITED`, which the daemon reads after the death.
#[cfg_attr(
    target_os = "linux",
    tokio::test(flavor = "multi_thread"),
    ignore = "installs and starts services; hosted CI only"
)]
async fn s_wb012_e10_a_memory_bomb_never_goes_above_the_limit_of_the_worker() {
    guard();
    let unit = Unit::System;
    let installed = Installed::new(unit, &[], false).await;
    let bomb = Bomb::offer(
        &installed,
        json!(["eat-memory", 64, "in-a-limit"]),
        100,
        512,
    )
    .await;
    let _stop = Stop(bomb.out.clone());
    let cgroup = bomb.cgroup();
    let group = cgroup_of(bomb.leaf.parent().expect("the cgroup of the unit"));
    let limit = bomb.memory.value();
    // 2 times the limit, never above 16 GiB: where the agent holds what it has (cap reached).
    let ceiling_mib = (limit.saturating_mul(2) / (1024 * 1024)).min(16 * 1024);

    // Everything that needs the leaf is read before `go`.
    let swap = cgroup.text("memory.swap.max");
    let before = group.events("memory.events");
    assert!(
        !before.is_empty(),
        "memory.events of the unit's cgroup cannot be read: no bomb is started"
    );
    let (kills_before, available_before) = (vmstat("oom_kill"), mem_available());
    bomb.go(bomb.memory);
    let progress = bomb.out.join("eat-memory.progress");
    let (mut lowest, mut held_mib, mut peak) = (available_before, 0u64, None);
    let end = Instant::now() + BOMB_WATCH;
    let mut reached = None;
    while Instant::now() < end
        && reached.is_none_or(|at: Instant| at.elapsed() < Duration::from_secs(5))
    {
        lowest = lowest.min(mem_available());
        if cat_as_root(&bomb.leaf.join("memory.max")).is_none() {
            // The leaf is gone: the attempt ended.
            break;
        }
        peak = cgroup.number("memory.peak").or(peak);
        if let Some(text) = cat_as_root(&progress) {
            held_mib = text
                .lines()
                .filter_map(|l| l.trim().parse().ok())
                .next_back()
                .unwrap_or(held_mib);
        }
        let now = group.events("memory.events");
        if reached.is_none() && gained(&before, &now, "max") > 0 {
            reached = Some(Instant::now());
        }
    }
    let (ended, found) = bomb.stop(&installed).await;
    let after = group.events("memory.events");
    let (reached_max, kills_group) = (
        gained(&before, &after, "max"),
        gained(&before, &after, "oom_kill"),
    );
    let kills_host = vmstat("oom_kill").saturating_sub(kills_before);
    fact(format_args!(
        "12E-10: memory.max {limit}; last memory.peak {peak:?}; unit memory.events gained max \
         {reached_max}, oom_kill {kills_group}; host oom_kill {kills_host}; held {held_mib} MiB of \
         at most {ceiling_mib}; memory.swap.max {swap:?}; MemAvailable fell by {} MiB",
        available_before.saturating_sub(lowest) / (1024 * 1024)
    ));

    // "Not tried": the agent never got to its first step.
    assert!(held_mib > 0, "not tried: the agent took no memory: {found}");
    // "Cap reached": the agent held the most that it takes, so the limit did not hold.
    assert!(
        held_mib < ceiling_mib,
        "the limit did not hold: the agent holds {held_mib} MiB, its ceiling is {ceiling_mib}"
    );
    assert!(
        reached_max > 0,
        "the limit was never reached: memory.events of the unit {before:?} then {after:?}"
    );
    // The daemon ends the attempt with the code of the limit.
    assert_eq!(
        ended.failure().map(|(code, _, _)| code),
        Some("limit.memory"),
        "{:?}",
        ended.failure()
    );
    // The peak of the attempt, read by the daemon after the death: the second witness.
    let rss = ended
        .exited
        .as_ref()
        .and_then(|(_, exit)| exit.resource_usage.as_ref())
        .and_then(|usage| usage.max_rss_bytes)
        .expect("max_rss_bytes of WORKER_EXITED: the daemon reads memory.peak after the death");
    assert!(
        rss <= limit,
        "max_rss_bytes {rss} is above memory.max {limit}"
    );
    if let Some(peak) = peak {
        assert!(
            peak <= limit,
            "memory.peak {peak} is above memory.max {limit}"
        );
    }
    // The first counter of the host includes the kills inside a cgroup.
    assert!(
        kills_host <= kills_group,
        "the host killed {kills_host} processes, the unit's cgroup {kills_group}"
    );
    let fall = available_before.saturating_sub(lowest);
    assert!(
        fall <= 512 * 1024 * 1024 + 1024 * 1024 * 1024,
        "MemAvailable fell by {} MiB",
        fall / (1024 * 1024)
    );
    if swap.as_deref() != Some("0") {
        // The case P9: swap that this limit does not cover (or no `memory.swap.max` at all).
        fact(format_args!("12E-10: P9, memory.swap.max is {swap:?}"));
    }
}
