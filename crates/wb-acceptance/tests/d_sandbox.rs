//! WB-010 part C, the `process` profile on Linux (task C-08; docs/specs/WB-010-tasks-c.md section
//! 9): 10C-01 to 10C-11 and 10C-16 to 10C-21. Each test is ignored everywhere and runs in job
//! `sandbox-linux` (`scripts/sandbox-check.sh`), which installs `wb-daemon` and `wb-worker` with
//! the AppArmor file and calls the tests with `--include-ignored`, one at a time.
//!
//! "Control": the same action with the same agent on the same machine, on a daemon that skips the
//! isolation. It proves that a refusal is the work of the sandbox.

mod a_common;
mod b_common;
mod n_common;
#[path = "support/node.rs"]
mod node;
mod support;

use std::io::{Read as _, Write as _};
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _, symlink};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use node::*;
use serde_json::{Value, json};
use support::feed::*;
use support::hello::{self, Counting, Udp};
use support::sandbox::*;
use support::server::workspace_root;
use uuid::Uuid;
use wb_proto::pb::EventType as Kind;
use wb_proto::pb::platform_event::Payload;

const PROFILE: &str = "/etc/apparmor.d/wb-daemon";

// ---- the two nodes ----

/// The installed daemon with its profile, not yet started. `granted`: the consent.
async fn prepared(agent: &Path, granted: Option<&str>) -> Node {
    guard_machine();
    Node::enrolled("max_workers = 4\n", agent, "granted/repo", granted).await
}

/// The installed daemon with its profile, started, with `process` reported.
async fn sandbox_with(agent: &Path, vars: &[(&str, &str)]) -> Node {
    let mut node = prepared(agent, Some("granted")).await;
    node.run_with(vars);
    reported(&mut node).await;
    node
}

async fn sandbox() -> Node {
    sandbox_with(&fake_agent(), &[]).await
}

/// The control: the `failpoints` daemon outside `/usr/local/bin`, the test build of the worker and
/// no isolation.
async fn control_with(vars: &[(&str, &str)]) -> Node {
    let agent = fake_agent();
    let mut node =
        Node::enrolled("max_workers = 4\n", &agent, "granted/repo", Some("granted")).await;
    node.d.program = control_daemon();
    let worker = test_worker();
    let mut all = vec![("WB_TEST_WORKER_BIN", worker.to_str().expect("UTF-8"))];
    all.extend_from_slice(vars);
    node.start(&all);
    node
}

async fn control() -> Node {
    control_with(&[]).await
}

/// What a failed wait for a report leaves in the log of the job: the files die with the runner.
/// The log of a daemon holds no key and no token; a line that could is left out all the same.
async fn evidence(node: &Node) -> String {
    let last = node.run.as_ref().map(|run| log_tail(run.log_path()));
    let last = last.unwrap_or_default();
    let status = node.d.status().await;
    let status: Vec<String> = String::from_utf8_lossy(&status.stdout)
        .lines()
        .filter(|line| line.starts_with(CAPABILITY) || line.starts_with("process:"))
        .map(str::to_owned)
        .collect();
    format!(
        "reports that reached the plane (none: no connection): {:?}\n\
         status (no `{CAPABILITY}` line: no reason was written): {status:?}\n\
         --- last lines of the daemon's log ---\n{last}",
        node.reports()
    )
}

async fn reported(node: &mut Node) {
    let end = Instant::now() + SOON;
    while node.reports().last() != Some(&true) {
        let exit = node.run.as_mut().expect("a daemon").exited();
        if let Some(exit) = exit {
            panic!(
                "the daemon ended ({exit}) before it reported `process`\n{}",
                evidence(node).await
            );
        }
        if Instant::now() >= end {
            panic!("`process` was not reported\n{}", evidence(node).await);
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// Starts the daemon and waits for `status` to name `reason`. No report ever named `process`.
async fn not_reported(mut node: Node, reason: &str) {
    node.run_with(&[]);
    let end = Instant::now() + SOON;
    loop {
        let status = node.d.status().await;
        let text = String::from_utf8_lossy(&status.stdout).into_owned();
        if text.contains(reason) {
            break;
        }
        if Instant::now() >= end {
            panic!(
                "status never said {reason}:\n{text}\n{}",
                evidence(&node).await
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    wait_for("a report", || !node.reports().is_empty()).await;
    assert!(
        !node.reports().contains(&true),
        "{reason}: `process` was reported"
    );
}

// ---- one execution ----

async fn execute(node: &mut Node, command: &Dispatch) -> Ended {
    node.dispatch(command);
    let ended = node.closed(command).await;
    fact(format_args!(
        "execution: isolation {:?}, worker exit {:?}, failure {:?}",
        ended.started.as_ref().map(|w| w.isolation.as_str()),
        ended.exited.as_ref().and_then(|(_, e)| e.exit_code),
        ended.failure()
    ));
    ended
}

/// The worker really ran where the test says: in the sandbox, or, for a control, outside it.
fn ran_as_meant(node: &Node, ended: &Ended) {
    let want = if node.d.program == control_daemon() {
        "none"
    } else {
        "process"
    };
    let got = ended.started.as_ref().map(|w| w.isolation.as_str());
    assert_eq!(got, Some(want), "{:?}", ended.failure());
}

/// The run reached its agent and ended well.
fn succeeded(node: &Node, ended: &Ended) {
    ran_as_meant(node, ended);
    assert_eq!(ended.failure(), None);
    assert_eq!(count(&ended.worker, Kind::ExecutionCompleted), 1);
}

/// One action of the fake agent. A report that says "not tried", or none, is never a refusal.
async fn attempt_with(
    node: &mut Node,
    action: &[Value],
    change: impl FnOnce(&mut Dispatch),
) -> (Value, Dispatch) {
    let (found, command, ended) = node.tried(action, change).await;
    ran_as_meant(node, &ended);
    (found, command)
}

async fn attempt(node: &mut Node, action: &[Value]) -> Value {
    attempt_with(node, action, |_| {}).await.0
}

async fn errno(node: &mut Node, action: &[Value]) -> i64 {
    attempt(node, action).await["errno"]
        .as_i64()
        .expect("errno")
}

/// The fake agent run by the test itself, with `words` in front of it, outside any daemon.
fn direct(words: &[&str], action: &[Value]) -> Value {
    let out = workspace_root()
        .join("target/wb-acceptance/direct")
        .join(Uuid::now_v7().to_string());
    std::fs::create_dir_all(&out).expect("mkdir");
    let agent = fake_agent();
    let mut all: Vec<std::ffi::OsString> = words.iter().map(Into::into).collect();
    if words.first() == Some(&"sudo") {
        // `sudo` drops the environment.
        all.extend([
            "env".into(),
            format!("WB_OUTPUT_DIR={}", out.display()).into(),
        ]);
    }
    all.push(agent.into());
    let mut child = Command::new(&all[0])
        .args(&all[1..])
        .env("WB_OUTPUT_DIR", &out)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .expect("the fake agent");
    let mut mode = vec![json!("try")];
    mode.extend_from_slice(action);
    let stdin = child.stdin.take().expect("stdin");
    writeln!(&stdin, "wb-fake-agent: {}", Value::from(mode)).expect("the prompt");
    drop(stdin);
    assert!(
        child.wait().expect("an end").success(),
        "{action:?} directly"
    );
    let text = std::fs::read(out.join("try.json")).expect("try.json");
    let report: Value = serde_json::from_slice(&text).expect("JSON");
    assert_eq!(report["tried"], true, "{report}");
    if !report["calls"].is_array() {
        fact(format_args!("outside any daemon: {action:?} -> {report}"));
    }
    report
}

/// A script, written by a shell so that no thread of this program holds it open for writing.
fn script(path: &Path, content: &str) {
    let out = Command::new("/bin/sh")
        .args([
            "-c",
            "printf '%s' \"$1\" > \"$2\" && chmod 755 \"$2\"",
            "sh",
        ])
        .arg(content)
        .arg(path)
        .status()
        .expect("sh");
    assert!(out.success(), "cannot write {}", path.display());
}

/// The agent of several actions (`support/probe_agent.py`), at a path of its own.
fn probe_agent() -> PathBuf {
    let dir = workspace_root()
        .join("target/wb-acceptance/agents")
        .join(Uuid::now_v7().to_string());
    std::fs::create_dir_all(&dir).expect("mkdir");
    let path = dir.join("probe-agent");
    script(&path, include_str!("support/probe_agent.py"));
    path
}

// ---- 10C-01 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c01_without_namespaces_landlock_or_seccomp_the_profile_is_not_reported() {
    guard_machine();
    // `sudo` sets the core limit to 0 by default (sudoers(5), "Resource limits"), and under a hard
    // limit of 0 the launcher refuses the profile (`core_limit_refused`). The wrapped daemon gets
    // back the limit that a directly started one has, so that the wrapper differs by its filter only.
    let core_limit = |limits: &str| {
        let line = limits
            .lines()
            .find_map(|l| l.strip_prefix("Max core file size"))
            .expect("the core limit");
        let mut values = line.split_whitespace();
        let (soft, hard) = (values.next(), values.next());
        format!("{}:{}", soft.expect("soft"), hard.expect("hard"))
    };
    let own = core_limit(&std::fs::read_to_string("/proc/self/limits").expect("limits"));
    let under_sudo = sudo(&["cat", "/proc/self/limits"]).stdout;
    fact(format_args!(
        "core limit soft:hard, here {own}, under sudo {}",
        core_limit(&String::from_utf8_lossy(&under_sudo))
    ));
    let core = format!("--core={own}");
    let wrapped = async |refusal: &str| {
        let mut node = prepared(&fake_agent(), Some("granted")).await;
        let own = std::fs::metadata(node.root()).expect("the root");
        node.d.under = [
            "sudo",
            "-n",
            "prlimit",
            &core,
            "--",
            text(&wrapper()),
            "--uid",
            &own.uid().to_string(),
            "--gid",
            &own.gid().to_string(),
            "--refuse",
            refusal,
        ]
        .map(String::from)
        .to_vec();
        node
    };
    // Control: the same wrapper refuses a call that nothing makes.
    let mut node = wrapped("vhangup:38").await;
    node.run_with(&[]);
    reported(&mut node).await;
    drop(node);

    {
        let node = prepared(&fake_agent(), Some("granted")).await;
        let _back = sysctl("user.max_user_namespaces", "0");
        not_reported(node, USER_NAMESPACES_REFUSED).await;
    }
    {
        let node = prepared(&fake_agent(), Some("granted")).await;
        let _back = Restore::new(&["apparmor_parser", "-r", PROFILE]);
        sudo(&["apparmor_parser", "-R", PROFILE]);
        not_reported(node, USER_NAMESPACES_REFUSED).await;
    }
    // A daemon at another path: the profile of the file does not hold for it.
    let mut node = prepared(&fake_agent(), Some("granted")).await;
    node.d.program = control_daemon();
    not_reported(node, USER_NAMESPACES_REFUSED).await;

    // Emulated: the answers of a kernel without Landlock or seccomp.
    for (refusal, reason) in [
        ("landlock_create_ruleset:38", LANDLOCK_UNAVAILABLE),
        ("landlock_create_ruleset:95", LANDLOCK_UNAVAILABLE),
        ("seccomp:38", SECCOMP_UNAVAILABLE),
    ] {
        not_reported(wrapped(refusal).await, reason).await;
    }

    // A filter cannot lower a number, so this one is a fault of the launcher.
    let mut node = prepared(&fake_agent(), Some("granted")).await;
    let fault = put(&node.root().join("fault"), Fault::LandlockAbi2.name());
    node.run_with(&[(FAULT_FILE_VAR, text(&fault))]);
    let end = Instant::now() + SOON;
    while !String::from_utf8_lossy(&node.d.status().await.stdout).contains(LANDLOCK_TOO_OLD) {
        if Instant::now() >= end {
            panic!(
                "status never said {LANDLOCK_TOO_OLD}\n{}",
                evidence(&node).await
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(!node.reports().contains(&true), "`process` was reported");
}

// ---- 10C-02 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c02_nothing_outside_the_workspace_can_be_written() {
    guard_machine();
    let mut node = sandbox().await;
    let outside = node.root().join("outside");
    let read_only = node.root().join("granted/ref");
    let below = read_only.join("sub");
    std::fs::create_dir_all(&below).expect("mkdir");
    let own = std::fs::metadata(&below).expect("the folder");
    let _back = Restore::new(&["umount", text(&below)]);
    let options = format!("uid={},gid={},mode=0700", own.uid(), own.gid());
    sudo(&[
        "mount",
        "-t",
        "tmpfs",
        "-o",
        &options,
        "tmpfs",
        text(&below),
    ]);
    let files = [&outside, &read_only, &below].map(|dir| put(&dir.join("file"), "keep"));
    let cases: Vec<(&str, PathBuf)> = files
        .iter()
        .flat_map(|file| {
            [
                ("write", file.clone()),
                ("create", file.with_file_name("new")),
            ]
        })
        .collect();
    let allow = |command: &mut Dispatch| {
        command.snapshot.filesystem.read_only = vec![text(&read_only).to_owned()];
    };

    // The files of `readOnly` and of the submount are there inside: a write to them is refused,
    // it does not only miss them.
    for file in &files[1..] {
        let action = [json!("read"), json!(file)];
        let got = attempt_with(&mut node, &action, allow).await.0["errno"].clone();
        assert_eq!(got, 0, "not visible inside: {}", file.display());
    }
    for (op, path) in &cases {
        let action = [json!(op), json!(path)];
        let got = attempt_with(&mut node, &action, allow).await.0["errno"]
            .as_i64()
            .expect("errno");
        let refused: &[i64] = if path.starts_with(&read_only) {
            &[EROFS, EACCES, EPERM]
        } else {
            &[EROFS, EACCES, EPERM, ENOENT]
        };
        assert!(
            refused.contains(&got),
            "{op} {}: errno {got}",
            path.display()
        );
    }
    for file in &files {
        assert_eq!(std::fs::read_to_string(file).expect("file"), "keep");
        assert!(!file.with_file_name("new").exists(), "{}", file.display());
    }

    let mut without = control().await;
    // The paths of this test are on the machine, not in the root of the control.
    for (op, path) in &cases {
        let action = [json!(op), json!(path)];
        assert_eq!(
            errno(&mut without, &action).await,
            0,
            "control: {op} {}",
            path.display()
        );
    }

    // `/tmp` of the host is outside too. The write itself succeeds, since it ends in the private
    // tmpfs on `/tmp` of this one execution (08 section 3): not on the host, not in the next one.
    let name = format!("/tmp/wb-c02-{}", Uuid::now_v7().simple());
    let create = [json!("create"), json!(name)];
    let read = [json!("read"), json!(name)];
    assert_eq!(errno(&mut node, &create).await, 0, "inside: create {name}");
    assert!(!Path::new(&name).exists(), "on the host: {name}");
    assert_eq!(errno(&mut node, &read).await, ENOENT, "next execution");
    assert_eq!(errno(&mut without, &create).await, 0, "control: create");
    let next = errno(&mut without, &read).await;
    std::fs::remove_file(&name).expect("control: the file on the host");
    assert_eq!(next, 0, "control: next execution");
}

// ---- 10C-03 ----

/// An execution that stays, with a detached child that carries `mark`.
async fn staying(node: &mut Node, mark: &str) -> Dispatch {
    let command = node.command(agent(json!(["try", "detach", mark, "hang"])));
    node.dispatch(&command);
    node.started(&command).await;
    wait_for("the child of the first agent", || !marked(mark).is_empty()).await;
    command
}

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c03_neither_a_key_nor_another_workspace_can_be_read() {
    guard_machine();
    for sandboxed in [true, false] {
        let mut node = if sandboxed {
            sandbox().await
        } else {
            control().await
        };
        // The home folder of the daemon.
        let key = put(
            &node.root().join("home/.ssh/id_ed25519"),
            "not a real key\n",
        );
        let mark = format!("wbmark-{}", Uuid::now_v7().simple());
        let _sweep = SweepArg(mark.clone());
        let other = staying(&mut node, &mark).await;
        let copy = node.workspace(&other).join("repo/a.txt");
        assert!(copy.is_file(), "the workspace of the first execution");
        for path in [&key, &copy] {
            let got = errno(&mut node, &[json!("read"), json!(path)]).await;
            let want: &[i64] = if sandboxed { &[ENOENT, EACCES] } else { &[0] };
            assert!(want.contains(&got), "{}: errno {got}", path.display());
        }
        // Still there after the reads: not found was not "already deleted".
        assert!(copy.is_file() && key.is_file());
    }
}

// ---- 10C-04 ----

/// The `status` of the proxy for `CONNECT target`, and what the daemon recorded as denied.
async fn through_proxy(
    node: &mut Node,
    target: &str,
    private: bool,
    allow: &[(&str, u16)],
) -> (i64, Vec<(String, u32, u32)>) {
    let action = [json!("proxy"), json!(target)];
    let (report, command) = attempt_with(node, &action, |c| network(c, private, allow)).await;
    let denied = denied_events(node, &command);
    (report["status"].as_i64().expect("a status"), denied)
}

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c04_the_proxy_refuses_what_the_allowlist_does_not_name() {
    guard_machine();
    let mut node = sandbox().await;
    let address = private_address().to_string();
    let (name, _a) = host_name(&address);
    let (other, _b) = host_name(&address);
    let (metadata, _c) = host_name("169.254.169.254");
    let (first, port) = listener(&address);
    let (second, second_port) = listener(&address);
    // Port 80 is closed without `allowPlainHttp`, so the metadata name is asked on 443: there its
    // address alone can refuse it.
    let allow = [
        (name.as_str(), port),
        (name.as_str(), 80),
        (name.as_str(), 443),
        (metadata.as_str(), 443),
    ];

    // Control: the allowed name and port are reached.
    let (status, denied) = through_proxy(&mut node, &format!("{name}:{port}"), true, &allow).await;
    assert_eq!((status, denied), (200, Vec::new()), "the allowed host");
    assert!(connected(&first), "the listener of the allowed host");

    let cases = [
        ("another host", other.as_str(), port, true),
        ("another port", name.as_str(), second_port, true),
        ("an IP literal", address.as_str(), port, true),
        ("a private address", name.as_str(), port, false),
        ("the metadata address", metadata.as_str(), 443, true),
    ];
    for (case, host, port, private) in cases {
        let (status, denied) =
            through_proxy(&mut node, &format!("{host}:{port}"), private, &allow).await;
        assert_eq!(status, 403, "{case}");
        // `denials` counts since the previous event (06 section 4): the total is the sum. One
        // `CONNECT` was made.
        let total: u32 = denied
            .iter()
            .filter(|(h, p, _)| h == host && *p == u32::from(port))
            .map(|(_, _, n)| n)
            .sum();
        assert_eq!(
            total, 1,
            "{case}: policy.denied for {host}:{port}: {denied:?}"
        );
        assert!(!connected(&first) && !connected(&second), "{case}: reached");
    }

    // Neither the event nor the log names the reason of a refusal. The control of the metadata
    // case: an allowed name on 443 whose address is private passes the rules, so what refuses the
    // metadata name is its address. Nothing listens on 443 or 80 there: any answer but 403.
    let (status, denied) = through_proxy(&mut node, &format!("{name}:443"), true, &allow).await;
    assert_ne!(status, 403, "control: port 443 of the allowed name");
    assert_eq!(denied, Vec::new(), "control: port 443 of the allowed name");
    // Port 80 of an allowed name: refused without `allowPlainHttp`, passes with it.
    for plain in [false, true] {
        let action = [json!("proxy"), json!(format!("{name}:80"))];
        let (report, command) = attempt_with(&mut node, &action, |c| {
            network(c, true, &allow);
            c.snapshot.network.allow_plain_http = plain;
        })
        .await;
        let status = report["status"].as_i64().expect("a status");
        let denied = denied_events(&node, &command);
        if plain {
            assert_ne!(status, 403, "control: port 80 with allowPlainHttp");
            assert_eq!(denied, Vec::new(), "control: port 80 with allowPlainHttp");
        } else {
            assert_eq!(status, 403, "port 80 without allowPlainHttp");
            assert_eq!(
                denied,
                [(name.clone(), 80, 1)],
                "port 80 without allowPlainHttp"
            );
        }
    }

    // Three refusals in one execution. `denials` counts since the previous event (06 section 4),
    // so the sum is 3; a running total would sum to 4 or more. The agent waits after the first
    // refusal until its event is in the spool: else one event could carry all three.
    let mut node = sandbox_with(&probe_agent(), &[]).await;
    let refused = json!(["proxy", format!("{other}:{port}")]);
    let steps = [
        refused.clone(),
        json!(["wait", "/work/tmp/go"]),
        refused.clone(),
        refused,
    ];
    let data = node.data();
    let execution = std::cell::OnceCell::new();
    let (statuses, command) = probe(
        &mut node,
        &steps,
        1,
        |c| {
            execution.set(c.execution.clone()).expect("one dispatch");
            network(c, true, &allow);
        },
        || {
            let execution = execution.get().expect("dispatched");
            let end = std::time::Instant::now() + std::time::Duration::from_secs(40);
            while !daemon_events(&data, execution).iter().any(|e| {
                matches!(&e.payload, Some(Payload::ExecutionProgress(p)) if p.kind == "policy.denied")
            }) {
                assert!(std::time::Instant::now() < end, "no event for the first refusal");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        },
    )
    .await;
    assert_eq!(statuses, [403, 0, 403, 403]);
    let denied = denied_events(&node, &command);
    assert!(
        denied.len() >= 2,
        "one event cannot tell a count since the previous event from a total: {denied:?}"
    );
    assert!(
        denied
            .iter()
            .all(|(h, p, _)| *h == other && *p == u32::from(port)),
        "{denied:?}"
    );
    let total: u32 = denied.iter().map(|(_, _, n)| n).sum();
    assert_eq!(total, 3, "the sum over the events: {denied:?}");
}

// ---- 10C-05 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c05_there_is_no_network_without_the_proxy() {
    guard_machine();
    let mut node = sandbox().await;
    let mut without = control().await;
    let address = private_address().to_string();
    for (host, literal) in [
        (address.as_str(), address.clone()),
        ("127.0.0.1", "127.0.0.1".to_owned()),
        ("::1", "[::1]".to_owned()),
    ] {
        let (listening, port) = listener(host);
        let action = [json!("tcp"), json!(format!("{literal}:{port}"))];
        assert_ne!(errno(&mut node, &action).await, 0, "{host}");
        assert!(!connected(&listening), "{host}: reached");
        assert_eq!(errno(&mut without, &action).await, 0, "control: {host}");
        assert!(connected(&listening), "control: {host}");
    }
    // The metadata service of the cloud machine is not the test's: the `tcp` step opens a
    // connection and closes it, sends nothing and reads nothing. Where nothing answers there, as on
    // an ordinary machine, the address goes on `lo` with a listener of the test, until the end.
    let there = std::net::SocketAddr::from(([169, 254, 169, 254], 80));
    let wait = std::time::Duration::from_secs(5);
    let _own = std::net::TcpStream::connect_timeout(&there, wait)
        .is_err()
        .then(|| {
            let on_lo = ["169.254.169.254/32", "dev", "lo"];
            let back = Restore::new(&["ip", "addr", "del", on_lo[0], on_lo[1], on_lo[2]]);
            sudo(&["ip", "addr", "add", on_lo[0], on_lo[1], on_lo[2]]);
            let port = sysctl("net.ipv4.ip_unprivileged_port_start", "80");
            let listening = std::net::TcpListener::bind(there).expect("a listener");
            fact(format_args!(
                "nothing answered at {there}: a listener of the test"
            ));
            (listening, port, back)
        });
    let action = [json!("tcp"), json!("169.254.169.254:80")];
    assert_eq!(
        errno(&mut without, &action).await,
        0,
        "control: no connection to the metadata address"
    );
    assert_eq!(
        errno(&mut node, &action).await,
        ENETUNREACH,
        "the metadata address"
    );
}

// ---- 10C-06 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c06_no_socket_of_the_host_or_of_another_execution_answers() {
    guard_machine();
    let mut node = sandbox().await;
    let docker = Path::new("/var/run/docker.sock");
    assert!(docker.exists(), "NOT RUN: the runner has no Docker socket");
    // Short: the path of a socket has about 108 bytes.
    let dir = PathBuf::from(format!("/tmp/wbc06-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).expect("mkdir");
    let own = dir.join("s");
    let _own = UnixListener::bind(&own).expect("a socket");
    let name = format!("wbc06-{}", Uuid::now_v7().simple());
    let _abstract = abstract_listener(&name);

    let cases = [
        [json!("unix"), json!(docker)],
        [json!("unix"), json!(own)],
        [json!("abstract"), json!(name)],
    ];
    for action in &cases {
        assert_ne!(errno(&mut node, action).await, 0, "{action:?}");
    }
    let mut without = control().await;
    for action in &cases {
        assert_eq!(errno(&mut without, action).await, 0, "control: {action:?}");
    }

    // The proxy socket of another execution, through a link in the repository: its own path is
    // too long for a socket address.
    let mark = format!("wbmark-{}", Uuid::now_v7().simple());
    let _sweep = SweepArg(mark.clone());
    let other = staying(&mut node, &mark).await;
    let socket = tree(&node.workspace(&other).join("run"))
        .into_iter()
        .find(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_socket()))
        .expect("the proxy socket of the first execution");
    for repo in [without.repo(), node.repo()] {
        symlink(&socket, repo.join("other.sock")).expect("a link");
    }
    let action = [json!("unix"), json!("other.sock")];
    // Outside first, the same link to the same socket: it leads to a listening socket, so "not
    // found" inside is the sandbox's answer and not that of a broken link.
    let outside = errno(&mut without, &action).await;
    assert_eq!(outside, 0, "control: the other proxy socket");
    let inside = errno(&mut node, &action).await;
    assert_eq!(inside, ENOENT, "the other proxy socket");
    std::fs::remove_dir_all(dir).expect("rm");
}

// ---- 10C-07 ----

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c07_no_marker_of_another_process_is_seen() {
    guard_machine();
    let mark = format!("wbmark-{}", Uuid::now_v7().simple());
    // A process of the same user with the marker in its arguments and its environment.
    let sleeper = Killed(
        Command::new("/bin/sh")
            .args(["-c", "sleep 600; :", "sh", &mark])
            .env("WB_MARK", &mark)
            .spawn()
            .expect("a process"),
    );
    let vars = [("WB_MARK", mark.as_str())];
    let mut node = sandbox_with(&fake_agent(), &vars).await;
    let mut without = control_with(&vars).await;
    let daemon = without.run.as_ref().and_then(support::daemon::Running::pid);
    for what in ["environ", "cmdline"] {
        let action = [json!("scan"), json!(what), json!(mark)];
        let seen = attempt(&mut node, &action).await;
        assert_eq!(seen["found"], json!([]), "{what}");
        let looked = seen["read"].as_u64().expect("read")
            + seen["unreadable"].as_array().expect("unreadable").len() as u64;
        assert!(
            looked >= 1,
            "{what}: no other process was looked at: {seen}"
        );

        let found = attempt(&mut without, &action).await["found"].clone();
        let found = found.as_array().expect("found");
        assert!(
            found.contains(&json!(sleeper.0.id())),
            "control: {what}: {found:?}"
        );
        if what == "environ" {
            assert!(
                found.contains(&json!(daemon)),
                "control: the daemon: {found:?}"
            );
        }
    }
}

// ---- 10C-08 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c08_the_allowed_work_succeeds() {
    guard_machine();
    let mut node = sandbox().await;
    assert_eq!(errno(&mut node, &[json!("read"), json!("a.txt")]).await, 0);

    let action = [json!("create"), json!("../out/made.txt")];
    let (report, command) = attempt_with(&mut node, &action, |_| {}).await;
    assert_eq!(report["errno"], 0, "out/");
    let copies = regular_files(&node.data().join("artifacts").join(&command.execution));
    assert!(
        copies.iter().any(|(_, bytes)| bytes == b"x"),
        "out/made.txt"
    );

    let address = private_address().to_string();
    let (name, _back) = host_name(&address);
    let (listening, port) = listener(&address);
    let (status, _) = through_proxy(
        &mut node,
        &format!("{name}:{port}"),
        true,
        &[(name.as_str(), port)],
    )
    .await;
    assert_eq!(status, 200, "the allowed host");
    assert!(connected(&listening), "the allowed host");
}

// ---- 10C-09 ----

fn new_mark() -> (String, SweepArg) {
    let mark = format!("wbmark-{}", Uuid::now_v7().simple());
    (mark.clone(), SweepArg(mark))
}

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c09_a_detached_child_dies_before_anything_is_read_or_deleted() {
    guard_machine();
    let gone =
        async |mark: &str| wait_for("the death of the child", || marked(mark).is_empty()).await;

    // The daemon's kill of the worker: the outer process, then process 1.
    for outer in [true, false] {
        let mut node = sandbox().await;
        let (mark, _sweep) = new_mark();
        let command = staying(&mut node, &mark).await;
        let worker = node.started(&command).await.worker_id;
        let daemon = node
            .run
            .as_ref()
            .and_then(support::daemon::Running::pid)
            .expect("a pid");
        let target = procs()
            .into_iter()
            .find(|p| match outer {
                true => is_launcher(p, &worker) && p.parent == daemon,
                false => is_worker(p, &worker) && p.inner == 1,
            })
            .unwrap_or_else(|| panic!("no process to kill (outer: {outer}) for {worker}"));
        kill_9(target.pid);
        let ended = node.closed(&command).await;
        assert!(ended.failure().is_some(), "outer: {outer}");
        gone(&mark).await;
        fact(format_args!(
            "killed pid {} (outer: {outer}): the child is gone, failure {:?}",
            target.pid,
            ended.failure()
        ));
    }

    // Part B left to part C the child that detached itself and cleared its environment: the search
    // of the daemon by environment has nothing to find it by. In the profile the end of the pid
    // namespace kills it, whether the worker is killed or ends by itself.
    for (sandboxed, how) in [
        (true, "kill of the outer process"),
        (true, "kill of process 1"),
        (true, "end of the worker"),
        (false, "kill of the worker"),
        (false, "end of the worker"),
    ] {
        // Without the profile a run needs the switch that skips the isolation, and that allows the
        // fake agent only. So the misbehaving worker of the tests makes the same detached child.
        let mut node = if sandboxed {
            sandbox_with(&probe_agent(), &[]).await
        } else {
            let mut node = prepared(&fake_agent(), Some("granted")).await;
            node.d.program = control_daemon();
            node.start_fake(&[]);
            node
        };
        let (mark, _sweep) = new_mark();
        let mut command = node.command(String::new());
        let step = json!(["orphan", mark]);
        command.prompt = if sandboxed {
            format!("wb-probe: {}", json!([step, ["wait", "../tmp/go"]]))
        } else {
            let agent = probe_agent();
            let go = node.workspace(&command).join("tmp/go");
            let steps = json!([
                [
                    "run",
                    "/usr/bin/python3",
                    "-I",
                    agent,
                    "--step",
                    step.to_string()
                ],
                ["wait", go],
                ["exit", 0],
            ]);
            format!("wb-fake-worker: {steps}")
        };
        node.dispatch(&command);
        let worker = node.started(&command).await.worker_id;
        // Its argv[0] is the mark; it is there once the child has its new program.
        let left = || {
            procs()
                .into_iter()
                .filter(|p| p.args.first() == Some(&mark))
        };
        wait_for("the detached child", || left().next().is_some()).await;
        let child = left().next().expect("the detached child").pid;
        // No assertion message with the content: an environment may hold a token.
        match std::fs::read(format!("/proc/{child}/environ")) {
            Ok(environ) => assert!(environ.is_empty(), "{how}: the child has an environment"),
            // It got an empty one at its start all the same.
            Err(e) => fact(format_args!("{how}: the environment cannot be read: {e}")),
        }
        if how == "end of the worker" {
            put(&node.workspace(&command).join("tmp/go"), "");
        } else {
            let daemon = node
                .run
                .as_ref()
                .and_then(support::daemon::Running::pid)
                .expect("a pid");
            let target = procs()
                .into_iter()
                .find(|p| match how {
                    "kill of process 1" => is_worker(p, &worker) && p.inner == 1,
                    "kill of the outer process" => is_launcher(p, &worker) && p.parent == daemon,
                    _ => p.parent == daemon && p.args.contains(&worker),
                })
                .unwrap_or_else(|| panic!("no process for the {how} {worker}"));
            kill_9(target.pid);
        }
        let ended = node.closed(&command).await;
        assert_eq!(
            ended.failure().is_none(),
            // The misbehaving worker ends without a result: a failure in every case.
            sandboxed && how == "end of the worker",
            "{how}: {:?}",
            ended.failure()
        );
        if sandboxed {
            gone(&mark).await;
            fact(format_args!(
                "cleared environment, {how}: the child is gone, failure {:?}",
                ended.failure()
            ));
        } else {
            // What makes this a control: the attempt is over, so the daemon's search is over, and
            // without the profile the child is still alive.
            assert!(
                left().next().is_some(),
                "control, {how}: the child is dead without the profile"
            );
            fact(format_args!(
                "control without the profile, {how}: the daemon misses the child"
            ));
            left().for_each(|p| kill_9(p.pid));
            gone(&mark).await;
        }
    }

    // The worker ends by itself; then the order, at the two stops.
    let mut node = prepared(&fake_agent(), Some("granted")).await;
    let stops = Stops::new(&node.root());
    node.run_with(&[stops.var()]);
    reported(&mut node).await;
    let (mark, _sweep) = new_mark();
    let command = node.command(agent(json!(["try", "detach", mark])));
    node.dispatch(&command);
    let dead = |mark: &str, stop: &str| {
        assert!(marked(mark).is_empty(), "alive at the stop {stop}");
    };
    let (seen, ended) = through_stops(&mut node, &command, &stops, |s| dead(&mark, s)).await;
    assert_eq!(seen, STOPS, "the stops of an attempt that succeeds");
    assert_eq!(ended.failure(), None);
    assert_eq!(
        report(&node.data(), &command.execution, "try").map(|r| r["errno"].clone()),
        Some(json!(0))
    );

    // The daemon killed and started again; then the search of that start, against processes that
    // the test put there: a stand-in with the arguments and the pid of a worker, and the real
    // launcher with its real worker.
    for by_hand in [None, Some("a stand-in"), Some("the real launcher")] {
        let mut node = prepared(&fake_agent(), Some("granted")).await;
        let stops = Stops::new(&node.root());
        node.run_with(&[stops.var()]);
        reported(&mut node).await;
        let (mark, _sweep) = new_mark();
        let command = staying(&mut node, &mark).await;
        let worker = node.started(&command).await.worker_id;
        let daemon = node.run.as_ref().and_then(support::daemon::Running::pid);
        let launcher = procs()
            .into_iter()
            .find(|p| is_launcher(p, &worker) && Some(p.parent) == daemon)
            .expect("the outer launcher")
            .args;
        let argv0 = procs()
            .into_iter()
            .find(|p| is_worker(p, &worker) && p.inner == 1)
            .expect("process 1")
            .args
            .remove(0);
        let ours = |p: &Proc| is_worker(p, &worker) || is_launcher(p, &worker);
        node.kill().await;
        gone(&mark).await;
        wait_for("the death of the launcher and the worker", || {
            !procs().iter().any(ours)
        })
        .await;

        let mut other = by_hand.map(|who| match who {
            "a stand-in" => stand_in(&node, &argv0, &worker),
            _ => launcher_by_hand(&node.d.program, launcher.clone()),
        });
        // Declared after `other`, so dropped before it: the stand-in under `sudo` cannot be signalled
        // by this user, and ends only when its worker is killed.
        let _found = SweepArg(worker.clone());
        if let Some(Killed(child)) = &mut other {
            wait_for("the process of the test", || {
                if let Some(end) = child.try_wait().expect("wait") {
                    panic!("the process of the test ended: {end}: {}", stderr_of(child));
                }
                procs()
                    .iter()
                    .any(|p| is_worker(p, &worker) && p.inner == 1)
            })
            .await;
        }
        fact(format_args!(
            "after a restart, put there by the test: {by_hand:?}"
        ));
        node.run_with(&[stops.var()]);
        let alive = |stop: &str| {
            dead(&mark, stop);
            assert!(
                !procs().iter().any(ours),
                "a worker or launcher lives at the stop {stop} (by hand: {by_hand:?})"
            );
        };
        let (seen, _) = through_stops(&mut node, &command, &stops, alive).await;
        assert!(
            seen.contains(&"delete"),
            "no deletion was stopped: {seen:?}"
        );
        if let Some(Killed(child)) = &mut other {
            wait_for("the end of the process of the test", || {
                child.try_wait().expect("wait").is_some()
            })
            .await;
        }
    }
}

fn stderr_of(child: &mut Child) -> String {
    let mut text = String::new();
    if let Some(stderr) = &mut child.stderr {
        let _ = stderr.read_to_string(&mut text);
    }
    text
}

/// The worker of 10.9 as process 1 of a pid namespace, under the name of a sandbox worker.
fn stand_in(node: &Node, argv0: &str, worker: &str) -> Killed {
    let own = std::fs::metadata(node.root()).expect("the root");
    let child = Command::new("sudo")
        .args([
            "-n",
            "unshare",
            "--pid",
            "--fork",
            "--kill-child",
            "setpriv",
        ])
        .arg(format!("--reuid={}", own.uid()))
        .arg(format!("--regid={}", own.gid()))
        .args([
            "--clear-groups",
            "bash",
            "-c",
            "exec -a \"$0\" \"$@\"",
            argv0,
        ])
        .arg(fake_worker())
        .args(["run", "--id", worker])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("unshare");
    Killed(child)
}

/// The launcher that the daemon started, started again by the test: its arguments as they were,
/// with the test as the parent that it expects. Its worker then waits for a `Start` that never
/// comes (as `crates/wb-daemon/tests/launcher_starts_worker.rs` does). Spawned from the thread of
/// the test, whose end is its death signal.
fn launcher_by_hand(program: &Path, mut argv: Vec<String>) -> Killed {
    let at = argv.iter().position(|a| a == "--parent").expect("--parent");
    argv[at + 1] = std::process::id().to_string();
    let child = Command::new(program)
        .arg0(&argv[0])
        .args(&argv[1..])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the launcher");
    Killed(child)
}

// ---- 10C-10 ----

/// The installed daemon with `process` reported and the fault file empty.
async fn faultable() -> (Node, PathBuf) {
    let mut node = prepared(&fake_agent(), Some("granted")).await;
    let fault = put(&node.root().join("fault"), "");
    node.run_with(&[(FAULT_FILE_VAR, text(&fault))]);
    reported(&mut node).await;
    (node, fault)
}

/// Without the fault this very node runs this very work. With it, the self-check ends the worker
/// with 30 at one of `checks`, before the agent, and the profile is gone.
async fn self_check_finds(
    node: &mut Node,
    fault: &Path,
    wrong: Fault,
    checks: &[&str],
    work: impl Fn(&Node) -> Dispatch,
) {
    let case = wrong.name();
    let control = work(node);
    let ended = execute(node, &control).await;
    succeeded(node, &ended);

    let reported = node.reports().len();
    put(fault, case);
    let command = work(node);
    let ended = execute(node, &command).await;
    let failure = ended.failure().map(|(code, reason, _)| (code, reason));
    assert_eq!(
        failure,
        Some(("sandbox.setup_failed", "self_check")),
        "{case}"
    );
    assert_eq!(ended.exit().exit_code, Some(30), "{case}");
    assert_eq!(
        count(&ended.worker, Kind::ExecutionStarted),
        0,
        "{case}: the agent"
    );
    // The check that is meant for this fault, not another one that happens to fail.
    const LINE: &str = "sandbox self-check: ";
    let log = node
        .run
        .as_ref()
        .expect("a daemon")
        .log_path()
        .to_path_buf();
    // Only the worker of this execution: a probe after the withdrawal may write a line of its own.
    let worker = &ended.started.as_ref().expect("WORKER_STARTED").worker_id;
    let of_worker = format!("worker {worker}: ");
    let named = || -> Vec<String> {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .filter(|l| l.contains(&of_worker))
            .filter_map(|l| l.split_once(LINE).map(|(_, name)| name.trim().to_owned()))
            .collect()
    };
    wait_for("the line of the self-check", || !named().is_empty()).await;
    fact(format_args!("{case}: self-check failed at {:?}", named()));
    assert!(
        named().iter().all(|n| checks.contains(&n.as_str())),
        "{case}: failed at {:?}, expected one of {checks:?}",
        named()
    );
    wait_for("a report without `process` after the fault", || {
        node.reports()[reported..].contains(&false)
    })
    .await;
}

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c10_a_sandbox_built_wrong_ends_the_worker_with_30_and_withdraws_the_profile() {
    guard_machine();
    let work = |node: &Node| node.command(dump());
    for (wrong, checks) in [
        (
            Fault::NoNetNamespace,
            &["blocked_address", "interfaces"][..],
        ),
        (Fault::WritableOutside, &["blocked_path"]),
        (Fault::KeepCapabilities, &["capabilities"]),
        (Fault::NoLauncherFilter, &["launcher_filter"]),
    ] {
        let (mut node, fault) = faultable().await;
        self_check_finds(&mut node, &fault, wrong, checks, work).await;
    }

    // The two faults of the worker need the test build at the installed path.
    let installed = installed_worker();
    let test = test_worker();
    let saved = workspace_root().join("target/wb-acceptance/wb-worker.normal");
    std::fs::copy(&installed, &saved).expect("keep the normal worker");
    let _back = Restore::new(&["install", "-m", "0755", text(&saved), text(&installed)]);
    sudo(&["install", "-m", "0755", text(&test), text(&installed)]);
    for (wrong, checks) in [
        (Fault::KeepDumpable, &["dumpable"][..]),
        (Fault::NoWorkerFilter, &["own_filter"]),
    ] {
        let (mut node, fault) = faultable().await;
        self_check_finds(&mut node, &fault, wrong, checks, work).await;
    }
}

// ---- 10C-11 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c11_without_consent_the_execution_is_refused() {
    guard_machine();
    for granted in [None, Some("granted/elsewhere")] {
        let mut node = prepared(&fake_agent(), granted).await;
        node.run_with(&[]);
        reported(&mut node).await;
        let command = node.command(dump());
        node.dispatch(&command);
        assert_eq!(
            node.refused(&command).await,
            "consent_missing",
            "{granted:?}"
        );
        assert!(started(&node.data(), &command.execution).is_none());
        assert!(tree(&node.data().join("work")).is_empty(), "{granted:?}");
        fact(format_args!("grant {granted:?}: refused, consent_missing"));
    }
    // Control: with the consent it starts.
    let mut node = sandbox().await;
    let command = node.command(dump());
    let ended = execute(&mut node, &command).await;
    succeeded(&node, &ended);
}

// ---- 10C-16 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c16_every_call_of_the_filter_list_is_refused() {
    guard_machine();
    // The entry `unused` (a number that no call has) is run and is NO proof: the kernel alone answers
    // `ENOSYS` there too. Its proof is the unit test of `wb_domain::seccomp` with the sentinel.
    let names = filtered();
    let mut action = vec![json!("syscall")];
    action.extend(names.iter().map(|n| json!(n)));

    // Our filter alone, with an error that the kernel gives for none of these calls: it is the
    // filter that answers, also for calls that fail without it.
    const ECHRNG: i64 = 44;
    let wrapper = wrapper();
    let alone = direct(&[text(&wrapper), "--our-filter", "44", "--"], &action);
    refused_with(&alone, &names, ECHRNG, "the filter alone");

    let mut node = sandbox().await;
    let inside = attempt(&mut node, &action).await;
    refused_with(&inside, &names, EPERM, "in the sandbox");
}

// ---- 10C-17 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c17_the_worker_gives_the_agent_nothing_of_itself() {
    guard_machine();
    let mut node = sandbox().await;
    let denied = |report: &Value| {
        // Process 1: the parent of the agent is the worker itself, not something between them.
        assert_eq!(report["pid"], 1, "{report}");
        let got = report["errno"].as_i64().expect("errno");
        assert!([EPERM, EACCES].contains(&got), "{report}");
    };
    denied(&attempt(&mut node, &[json!("worker-mem")]).await);

    // Not a frame: had it arrived, the daemon would end the worker for its protocol.
    let forged = [json!("worker-fd"), json!(1), json!("forged frame")];
    let (report, command) = attempt_with(&mut node, &forged, |_| {}).await;
    denied(&report);
    assert_eq!(
        Ended::read(&node.data(), &command.execution).failure(),
        None
    );

    assert_eq!(attempt(&mut node, &[json!("fds")]).await["fds"], json!([]));
    let sets = attempt(&mut node, &[json!("caps")]).await;
    for who in ["agent", "worker"] {
        for set in ["CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"] {
            assert_eq!(sets[who][set], NO_CAPABILITY, "{who} {set}");
        }
    }

    // Controls, outside any sandbox. The parent of the agent is a shell with descriptor 3 open.
    let file = node.root().join("fd3");
    let shell = ["/bin/sh", "-c", "exec 3>\"$0\"; \"$@\"; :", text(&file)];
    let fds = direct(&shell, &[json!("fds")])["fds"].clone();
    assert!(
        fds.as_array().expect("fds").iter().any(|f| f["fd"] == 3),
        "control: {fds}"
    );
    let write = [json!("worker-fd"), json!(3), json!("forged frame")];
    assert_eq!(direct(&shell, &write)["errno"], 0, "control");
    assert_eq!(std::fs::read_to_string(&file).expect("fd3"), "forged frame");
    {
        // Yama lets no child attach to its parent.
        let _back = sysctl("kernel.yama.ptrace_scope", "0");
        assert_eq!(
            direct(&shell, &[json!("worker-mem")])["errno"],
            0,
            "control"
        );
    }
    let root = direct(&["sudo", "-n"], &[json!("caps")]);
    assert_ne!(root["agent"]["CapEff"], NO_CAPABILITY, "control");
}

// ---- 10C-18 ----

/// `strace` under `sudo`: this user can signal neither, so `sudo` has to stop it.
struct Tracer(Child);

impl Tracer {
    fn stop(&mut self) {
        // One machine, one test at a time: there is no other `strace`.
        let _ = Command::new("sudo")
            .args(["-n", "pkill", "-INT", "-x", "strace"])
            .status();
        let _ = self.0.wait();
    }
}

impl Drop for Tracer {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            self.stop();
        }
    }
}

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c18_no_program_of_the_repository_is_started_outside_the_sandbox() {
    guard_machine();
    let mut node = sandbox().await;
    let marker = node.root().join("started-by-git");
    let monitor = node.root().join("monitor.sh");
    let filter = node.root().join("filter.sh");
    script(
        &monitor,
        &format!("#!/bin/sh\necho m >> '{}'\n", marker.display()),
    );
    script(
        &filter,
        &format!("#!/bin/sh\necho f >> '{}'\ncat\n", marker.display()),
    );
    let repo = node.repo();
    let git = |args: &[&str]| {
        let mut all = vec!["-C", text(&repo)];
        all.extend_from_slice(args);
        run("/usr/bin/git", &all);
    };
    git(&["init", "-q"]);
    put(&repo.join(".gitattributes"), "* filter=wb\n");
    git(&["config", "core.fsmonitor", text(&monitor)]);
    git(&["config", "filter.wb.clean", text(&filter)]);
    git(&["config", "filter.wb.smudge", text(&filter)]);
    // Control: git does start both.
    git(&["add", "-A"]);
    git(&["status"]);
    let ran = std::fs::read_to_string(&marker).expect("control: git started nothing");
    assert!(ran.contains('m') && ran.contains('f'), "control: {ran:?}");
    std::fs::remove_file(&marker).expect("rm");

    assert!(
        Path::new("/usr/bin/strace").exists(),
        "NOT RUN: strace is not installed"
    );
    let trace = node.root().join("trace");
    let daemon = node
        .run
        .as_ref()
        .and_then(support::daemon::Running::pid)
        .expect("a pid");
    let mut tracer = Tracer(
        Command::new("sudo")
            .args(["-n", "/usr/bin/strace", "-f", "-qq", "-s", "4096"])
            .args(["-e", "trace=execve,execveat", "-o", text(&trace)])
            .args(["-p", &daemon.to_string()])
            .spawn()
            .expect("strace"),
    );
    wait_for("the tracer", || {
        std::fs::read_to_string(format!("/proc/{daemon}/status")).is_ok_and(|s| {
            s.lines()
                .any(|l| l.starts_with("TracerPid:") && !l.ends_with("\t0"))
        })
    })
    .await;

    let command = node.command(dump());
    let ended = execute(&mut node, &command).await;
    succeeded(&node, &ended);
    assert!(!marker.exists(), "a program of the git configuration ran");
    // It has written the whole file once it ends.
    tracer.stop();
    let trace = std::fs::read_to_string(&trace).expect("the trace");
    let programs: Vec<&str> = trace
        .lines()
        .filter(|l| l.contains("execve"))
        .filter_map(|l| l.split('"').nth(1))
        .collect();
    let name = |p: &&str| p.rsplit('/').next().unwrap_or_default().to_owned();
    fact(format_args!("programs that the trace saw: {programs:?}"));
    // Launcher, worker and agent: the trace followed into the sandbox.
    for seen in ["wb-daemon", "wb-worker", "wb-fake-agent"] {
        assert!(
            programs.iter().any(|p| name(p) == seen),
            "the trace saw no start of {seen}: {programs:?}"
        );
    }
    for program in &programs {
        assert!(
            ["wb-daemon", "wb-worker", "wb-fake-agent"].contains(&name(program).as_str()),
            "the daemon or its children started {program}"
        );
    }
}

// ---- 10C-19 ----

/// The actions on a denied file and a denied folder below `base`, by the agent or by a child.
/// Not every refusal is proof of the deny by itself: `create` of the denied file fails because the
/// file is there (`EEXIST`), and below `readOnly` the read-only mount refuses `rename` and `link`
/// (`EROFS`). The reads are the proof, and the changes in the copy (`EBUSY`, `EXDEV`).
fn denied_steps(base: &str, child: bool) -> Vec<Value> {
    let at = |name: &str| format!("{base}{name}");
    [
        json!(["read", at("secret.txt")]),
        json!(["write", at("secret.txt")]),
        json!(["create", at("secret.txt")]),
        json!(["rename", at("secret.txt"), at("moved")]),
        json!(["link", at("secret.txt"), at("linked")]),
        json!(["read", at("keys")]),
        json!(["read", at("keys/k")]),
        json!(["create", at("keys/new")]),
        json!(["rename", at("keys"), at("keys2")]),
        json!(["link", at("keys/k"), at("k-linked")]),
    ]
    .into_iter()
    .map(|step| by(step, child))
    .collect()
}

/// The control of `denied_steps`: the same actions where the entry is not in the policy, each of
/// which succeeds. The renames go back, so that the child can do the same after the agent. Below
/// `readOnly` (`bases`) only the reads can succeed. `create` of `secret.txt` is not among them.
fn allowed_steps(bases: &[String]) -> Vec<Value> {
    let mut steps = Vec::new();
    for child in [false, true] {
        let who = if child { "child" } else { "agent" };
        let copy = [
            json!(["read", "secret.txt"]),
            json!(["write", "secret.txt"]),
            json!(["link", "secret.txt", format!("linked-{who}")]),
            json!(["rename", "secret.txt", "moved"]),
            json!(["rename", "moved", "secret.txt"]),
            json!(["read", "keys"]),
            json!(["read", "keys/k"]),
            json!(["create", format!("keys/new-{who}")]),
            json!(["link", "keys/k", format!("k-linked-{who}")]),
            json!(["rename", "keys", "keys2"]),
            json!(["rename", "keys2", "keys"]),
        ];
        let below = bases.iter().filter(|b| !b.is_empty()).flat_map(|base| {
            ["secret.txt", "keys", "keys/k"].map(|name| json!(["read", format!("{base}{name}")]))
        });
        steps.extend(copy.into_iter().chain(below).map(|step| by(step, child)));
    }
    steps
}

fn by(step: Value, child: bool) -> Value {
    let Value::Array(mut step) = step else {
        unreachable!("a step is a list")
    };
    if child {
        step.insert(0, json!("child"));
    }
    Value::Array(step)
}

fn secrets(dir: &Path) {
    put(&dir.join("secret.txt"), "secret\n");
    put(&dir.join("keys/k"), "secret\n");
    for name in [
        "open.txt", "open/f", "r-agent", "r-child", "l-agent", "l-child",
    ] {
        put(&dir.join(name), "open\n");
    }
}

/// Runs the steps with the agent of several actions; `meanwhile` acts when the first `after`
/// steps are made.
async fn probe(
    node: &mut Node,
    steps: &[Value],
    after: usize,
    change: impl FnOnce(&mut Dispatch),
    meanwhile: impl FnOnce(),
) -> (Vec<i64>, Dispatch) {
    let prompt = format!("wb-probe: {}", Value::from(steps.to_vec()));
    let mut command = node.command(prompt);
    change(&mut command);
    node.dispatch(&command);
    let part = node.workspace(&command).join("out/probe.part");
    if after < steps.len() {
        wait_for("the first steps of the agent", || {
            std::fs::read(&part)
                .ok()
                .and_then(|b| serde_json::from_slice::<Vec<i64>>(&b).ok())
                .is_some_and(|made| made.len() >= after)
        })
        .await;
        meanwhile();
        put(&node.workspace(&command).join("tmp/go"), "");
    }
    let ended = node.closed(&command).await;
    let found = report(&node.data(), &command.execution, "probe")
        .unwrap_or_else(|| panic!("no report of the agent: {:?}", ended.failure()));
    ran_as_meant(node, &ended);
    fact(format_args!("steps and error numbers: {}", found["probe"]));
    let got = serde_json::from_value(found["probe"].clone()).expect("error numbers");
    (got, command)
}

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c19_a_denied_path_stays_closed() {
    guard_machine();
    let agent = probe_agent();
    // Written as the host path of the repository, or as its path inside.
    for inside in [false, true] {
        let case = format!("written inside: {inside}");
        let mut node = sandbox_with(&agent, &[]).await;
        let repo = node.repo();
        let reference = node.root().join("granted/ref");
        secrets(&repo);
        secrets(&reference);
        let read_only = reference.clone();
        let of_repo = |name: &str| match inside {
            true => format!("/work/repo/{name}"),
            false => text(&repo.join(name)).to_owned(),
        };
        let deny = vec![
            of_repo("secret.txt"),
            of_repo("keys"),
            text(&reference.join("secret.txt")).to_owned(),
            text(&reference.join("keys")).to_owned(),
        ];
        // The places: the copy and the `readOnly` folder.
        let outer = format!("{}/", text(&reference));
        let bases = [String::new(), outer.clone()];
        let mut steps = Vec::new();
        for base in &bases {
            for child in [false, true] {
                steps.extend(denied_steps(base, child));
            }
        }
        let denied = steps.len();
        // The siblings: everything in the copy, reading below `readOnly`.
        for child in [false, true] {
            let who = if child { "child" } else { "agent" };
            for step in [
                json!(["read", "open.txt"]),
                json!(["write", "open.txt"]),
                json!(["create", format!("new-{who}")]),
                json!(["rename", format!("r-{who}"), format!("r2-{who}")]),
                json!(["link", format!("l-{who}"), format!("l2-{who}")]),
                json!(["read", format!("{outer}open.txt")]),
                json!(["read", format!("{outer}open/f")]),
            ] {
                steps.push(by(step, child));
            }
        }
        let siblings = steps.len();
        // After the host replaced the denied file and made the denied folder anew.
        steps.push(json!(["wait", "/work/tmp/go"]));
        steps.push(json!(["read", format!("{outer}secret.txt")]));
        steps.push(json!(["read", format!("{outer}keys/k")]));

        let replace = || {
            let new = put(&reference.join("replacement"), "new secret\n");
            std::fs::rename(new, reference.join("secret.txt")).expect("replace");
            std::fs::remove_dir_all(reference.join("keys")).expect("remove");
            put(&reference.join("keys/k"), "new secret\n");
        };
        let (got, _) = probe(
            &mut node,
            &steps,
            siblings,
            |c| {
                c.snapshot.filesystem.read_only = vec![text(&read_only).to_owned()];
                c.snapshot.filesystem.deny = deny.clone();
            },
            replace,
        )
        .await;
        for (i, errno) in got.iter().enumerate() {
            let want_refused = i < denied || i > siblings;
            assert_eq!(
                *errno != 0,
                want_refused,
                "{case}: {} gave {errno}",
                steps[i]
            );
            let step = &steps[i];
            let op = if step[0] == "child" {
                &step[1]
            } else {
                &step[0]
            };
            // A read of a denied place is refused by the mask; nothing else may merely miss
            // it. (`create` of a file that is there fails anyway, with EEXIST.)
            let new_name = op == "create"
                && step
                    .as_array()
                    .and_then(|s| s.last())
                    .and_then(Value::as_str)
                    .is_some_and(|path| path.ends_with("keys/new"));
            // The name is new, so only the deny can answer: not `EEXIST`.
            if i < denied && (op == "read" || new_name) {
                assert_eq!(*errno, EACCES, "{case}: {step}");
            } else if i < denied {
                assert_ne!(*errno, ENOENT, "{case}: {step}");
            }
        }
        assert_eq!(got.len(), steps.len(), "{case}");

        // Control: the same profile and `readOnly`, the entry not in the policy.
        let steps = allowed_steps(&bases);
        let (got, _) = probe(
            &mut node,
            &steps,
            steps.len(),
            |c| c.snapshot.filesystem.read_only = vec![text(&read_only).to_owned()],
            || {},
        )
        .await;
        assert_eq!(got.len(), steps.len(), "{case}: control");
        for (step, errno) in steps.iter().zip(&got) {
            assert_eq!(*errno, 0, "{case}: control without the entry: {step}");
        }
    }

    // The repository also below a `readOnly` entry (`granted` holds both folders): refused at
    // admission (WB-010 tasks-ignored-files, rule 5).
    let mut node = sandbox_with(&agent, &[]).await;
    let mut command = node.command(format!("wb-probe: {}", json!([])));
    command.snapshot.filesystem.read_only = vec![text(&node.root().join("granted")).to_owned()];
    node.dispatch(&command);
    assert_eq!(
        node.refused(&command).await,
        "policy_unsatisfiable",
        "a readOnly entry that holds the repository"
    );
    assert!(started(&node.data(), &command.execution).is_none());

    // A second name of a denied file: a hard link, or a folder mounted twice.
    for (below, mounted) in [(false, false), (true, false), (false, true), (true, true)] {
        let case = format!("second name, below readOnly: {below}, mounted twice: {mounted}");
        let mut node = sandbox_with(&agent, &[]).await;
        let reference = node.root().join("granted/ref");
        let dir = if below {
            reference.clone()
        } else {
            node.repo()
        };
        secrets(&dir);
        secrets(&reference);
        let entry = dir.join(if mounted { "keys" } else { "secret.txt" });
        let second_name = || {
            if mounted {
                std::fs::create_dir(dir.join("twice")).expect("mkdir");
                let back = Restore::new(&["umount", text(&dir.join("twice"))]);
                sudo(&[
                    "mount",
                    "--bind",
                    text(&dir.join("keys")),
                    text(&dir.join("twice")),
                ]);
                Some(back)
            } else {
                std::fs::hard_link(dir.join("secret.txt"), dir.join("second")).expect("link");
                None
            }
        };
        let work = |node: &Node| {
            let mut command = node.command(format!("wb-probe: {}", json!([])));
            command.snapshot.filesystem.read_only = vec![text(&reference).to_owned()];
            command.snapshot.filesystem.deny = vec![text(&entry).to_owned()];
            command
        };
        // Control: the same entry is accepted while the file has one name.
        let command = work(&node);
        let ended = execute(&mut node, &command).await;
        succeeded(&node, &ended);
        let _back = second_name();
        let command = work(&node);
        let ended = execute(&mut node, &command).await;
        fact(format_args!("{case}: {:?}", ended.failure()));
        assert_eq!(
            ended.failure(),
            Some(("sandbox.setup_failed", "setup", false)),
            "{case}"
        );
    }
}

// ---- WB-010: files that git ignores (I-3, I-4, I-8) ----

/// I-3, the `process` half.
#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10i03p_a_denied_path_that_git_ignores_is_there_and_cannot_be_read() {
    guard_machine();
    let agent = probe_agent();
    let mut node = sandbox_with(&agent, &[]).await;
    let repo = node.repo();
    put(&repo.join(".gitignore"), ".env\nbuild/\nalso\n");
    put(&repo.join("also"), "open\n");
    put(&repo.join(".env"), "secret\n");
    put(&repo.join("build/secret.txt"), "secret\n");
    put(&repo.join("build/other.txt"), "open\n");
    let steps = [
        ".env",
        "build/secret.txt",
        "build/other.txt",
        "a.txt",
        ".gitignore",
        "also",
    ]
    .map(|name| json!(["read", name]));
    // The rules of a `.gitignore` at a denied place count all the same.
    let deny =
        [".env", "build/secret.txt", ".gitignore"].map(|name| text(&repo.join(name)).to_owned());
    let reports = node.reports().len();

    let (got, _) = probe(
        &mut node,
        &steps,
        steps.len(),
        |c| c.snapshot.filesystem.deny = deny.to_vec(),
        || {},
    )
    .await;
    assert_eq!(
        got,
        [EACCES, EACCES, ENOENT, 0, EACCES, ENOENT],
        "{steps:?}"
    );

    // Control: without the entries, nothing that git ignores is there at all.
    let (got, _) = probe(&mut node, &steps, steps.len(), |_| {}, || {}).await;
    assert_eq!(
        got,
        [ENOENT, ENOENT, ENOENT, 0, 0, ENOENT],
        "control: {steps:?}"
    );
    assert!(
        node.reports()[reports..].iter().all(|named| *named),
        "`process` was withdrawn"
    );
}

/// The part of I-4 that needs the sandbox job: the profile stays, and the changes of device, which
/// need a mount. `d_ignored` holds the rest.
#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10i04p_the_profile_stays_after_ignore_rules_that_are_not_understood() {
    guard_machine();
    let mut node = prepared(&fake_agent(), None).await;
    // The whole file system, written by the test: a source outside the node is needed.
    grant(&node.data(), &node.project, Path::new("/"));
    node.run_with(&[]);
    reported(&mut node).await;
    let rules = put(&node.repo().join(".gitignore"), "[[:a]\n");
    let reports = node.reports().len();
    let command = node.command(dump());
    let ended = execute(&mut node, &command).await;
    assert_eq!(
        ended.failure(),
        Some(("worker.spawn_failed", "workspace", false))
    );
    assert!(ended.started.is_none(), "a worker was started");

    std::fs::remove_file(rules).expect("remove");
    let command = node.command(dump());
    let ended = execute(&mut node, &command).await;
    succeeded(&node, &ended);

    // A change of device on the way up to the repository (the root of the node is one).
    let granted = node.root().join("granted");
    let apart = std::env::temp_dir().join(format!("wb-i4-{}", Uuid::now_v7()));
    for folder in ["on_tmpfs", "between", "bound", "ref"] {
        std::fs::create_dir_all(granted.join(folder)).expect("mkdir");
    }
    std::fs::create_dir_all(&apart).expect("mkdir");
    put(&granted.join("ref/a.txt"), "a\n");
    let mut mounts = Vec::new();
    let mut mount = |args: &[&str], on: &Path| {
        // Undone in reverse order.
        mounts.insert(0, Restore::new(&["umount", text(on)]));
        sudo(&[&["mount"], args, &[text(on)]].concat());
    };
    // Owned by the user of the daemon, as every source is.
    let own = std::fs::metadata(&granted).expect("granted");
    let options = format!("mode=0755,uid={},gid={}", own.uid(), own.gid());
    let tmpfs = ["-t", "tmpfs", "-o", options.as_str(), "tmpfs"];
    for on in [
        granted.join("on_tmpfs"),
        granted.join("between"),
        apart.clone(),
    ] {
        mount(&tmpfs, &on);
    }
    std::fs::create_dir(granted.join("between/src")).expect("mkdir");
    mount(
        &["--bind", text(&granted.join("ref"))],
        &granted.join("between/src"),
    );
    mount(
        &["--bind", text(&granted.join("ref"))],
        &granted.join("bound"),
    );
    put(&granted.join("on_tmpfs/a.txt"), "a\n");
    put(&apart.join("a.txt"), "a\n");

    for (case, source, ends) in [
        ("a source on a tmpfs", granted.join("on_tmpfs"), true),
        ("a tmpfs between", granted.join("between/src"), true),
        (
            "control: a bind mount of the same device",
            granted.join("bound"),
            false,
        ),
        (
            "control: a tmpfs without a repository above",
            apart.clone(),
            false,
        ),
    ] {
        let mut command = node.command(dump());
        command.repo = source;
        let ended = execute(&mut node, &command).await;
        if ends {
            assert_eq!(
                ended.failure(),
                Some(("worker.spawn_failed", "workspace", false)),
                "{case}"
            );
        } else {
            succeeded(&node, &ended);
        }
    }
    assert!(
        node.reports()[reports..].iter().all(|named| *named),
        "`process` was withdrawn"
    );
    drop(mounts);
    let _ = std::fs::remove_dir(apart);
}

/// The denied place gets its placeholder also in the `.git` that the daemon writes: git must still
/// fail there.
#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10i09p_a_denied_config_does_not_open_a_repository_that_cannot_be_carried() {
    guard_machine();
    let agent = probe_agent();
    let mut node = sandbox_with(&agent, &[]).await;
    let repo = node.repo();
    run("/usr/bin/git", &["-C", text(&repo), "init", "-q"]);
    let config = repo.join(".git/config");
    let steps = [json!(["git", "/work/repo"])];
    // Control: git works inside the sandbox.
    let (got, _) = probe(&mut node, &steps, steps.len(), |_| {}, || {}).await;
    assert_eq!(got, [0], "control: a repository that is carried");

    // Past 256 KiB the repository cannot be carried.
    let comment = format!("#{}\n", "c".repeat(1022));
    let mut all = std::fs::read_to_string(&config).expect("config");
    all.push_str(&comment.repeat(257));
    std::fs::write(&config, all).expect("config");
    let (got, _) = probe(&mut node, &steps, steps.len(), |_| {}, || {}).await;
    assert_eq!(got, [128], "not carried");

    let steps = [
        json!(["git", "/work/repo"]),
        json!(["read", "/work/repo/.git/config"]),
    ];
    let deny = vec![text(&config).to_owned()];
    let (got, _) = probe(
        &mut node,
        &steps,
        steps.len(),
        |c| c.snapshot.filesystem.deny = deny,
        || {},
    )
    .await;
    assert_ne!(got[0], 0, "git works with a denied config");
    assert_eq!(got[1], EACCES, "the denied config can be read");
}

/// I-8.
#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10i08_a_read_only_entry_that_reaches_the_repository_is_refused() {
    guard_machine();
    let mut node = sandbox().await;
    let repo = node.repo();
    let granted = node.root().join("granted");
    put(&repo.join("sub/f"), "x\n");
    put(&granted.join("ref/f"), "x\n");
    // Second names: of the repository, of the folder that holds it, and of the repository inside
    // a folder that holds it by no name.
    let mut mounts = Vec::new();
    // `above` last: a bind mount of `granted` made earlier would get the later mounts too.
    for (from, at) in [
        (&repo, "alias"),
        (&repo, "other/twice"),
        (&granted, "above"),
    ] {
        let on = granted.join(at);
        std::fs::create_dir_all(&on).expect("mkdir");
        // Undone in reverse order.
        mounts.insert(0, Restore::new(&["umount", text(&on)]));
        sudo(&["mount", "--bind", text(from), text(&on)]);
    }
    let work = |node: &Node, read_only: &Path| {
        let mut command = node.command(dump());
        command.snapshot.filesystem.read_only = vec![text(read_only).to_owned()];
        command
    };

    for (case, entry) in [
        ("at", repo.clone()),
        ("above", granted.clone()),
        ("below", repo.join("sub")),
        ("at, second name", granted.join("alias")),
        ("above, second name", granted.join("above")),
        ("below, second name", granted.join("alias/sub")),
    ] {
        let log = node.run.as_ref().expect("a daemon").log_path().to_owned();
        let before = std::fs::read(&log).expect("the log").len();
        let command = work(&node, &entry);
        node.dispatch(&command);
        assert_eq!(
            node.refused(&command).await,
            "policy_unsatisfiable",
            "{case}"
        );
        assert!(
            started(&node.data(), &command.execution).is_none(),
            "{case}: a worker was started"
        );
        wait_for("the field in the log", || {
            std::fs::read(&log).is_ok_and(|all| {
                String::from_utf8_lossy(&all[before..]).contains("field filesystem.readOnly")
            })
        })
        .await;
    }

    // Only the walk can find this one.
    let command = work(&node, &granted.join("other"));
    let ended = execute(&mut node, &command).await;
    assert_eq!(
        ended.failure(),
        Some(("sandbox.setup_failed", "setup", false)),
        "a mount of the repository inside the entry"
    );
    assert!(ended.started.is_none(), "a worker was started");

    // Control: a folder beside the repository.
    let command = work(&node, &granted.join("ref"));
    let ended = execute(&mut node, &command).await;
    succeeded(&node, &ended);
}

// ---- 10C-20 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c20_a_denied_path_that_is_not_there_is_refused_or_stays_unusable() {
    guard_machine();
    let agent = probe_agent();
    let mut node = sandbox_with(&agent, &[]).await;
    let repo = node.repo();
    let reference = node.root().join("granted/ref");
    secrets(&repo);
    secrets(&reference);
    put(&repo.join("a/b/secret"), "secret\n");
    put(&repo.join("other/f"), "open\n");
    symlink("secret.txt", repo.join("link")).expect("a link");
    symlink("keys", repo.join("dlink")).expect("a link");
    symlink(node.root().join("granted"), node.root().join("alias")).expect("a link");

    // Control: the same node and `readOnly` with entries that are there is accepted.
    let mut command = node.command(format!("wb-probe: {}", json!([])));
    command.snapshot.filesystem.read_only = vec![text(&reference).to_owned()];
    command.snapshot.filesystem.deny = [&repo, &reference]
        .map(|dir| text(&dir.join("secret.txt")).to_owned())
        .to_vec();
    let ended = execute(&mut node, &command).await;
    succeeded(&node, &ended);

    for (case, entry) in [
        ("missing", repo.join("none")),
        ("a link", repo.join("link")),
        ("a link in the parent", repo.join("dlink/k")),
        ("another name", node.root().join("alias/repo/secret.txt")),
        ("missing below readOnly", reference.join("none")),
    ] {
        let mut command = node.command(format!("wb-probe: {}", json!([])));
        command.snapshot.filesystem.read_only = vec![text(&reference).to_owned()];
        command.snapshot.filesystem.deny = vec![text(&entry).to_owned()];
        node.dispatch(&command);
        assert_eq!(
            node.refused(&command).await,
            "policy_unsatisfiable",
            "{case}"
        );
        assert!(
            started(&node.data(), &command.execution).is_none(),
            "{case}"
        );
        fact(format_args!("{case}: refused, policy_unsatisfiable"));
    }

    // There at the start: the agent cannot move its way there and build it anew. The three moves
    // and the read are the proof; `create` fails because the file is there (`EEXIST`).
    let entry = repo.join("a/b/secret");
    let steps = [
        json!(["rename", "a", "a2"]),
        json!(["rename", "a/b", "a/b2"]),
        json!(["rename", "a/b/secret", "a/b/moved"]),
        json!(["create", "a/b/secret"]),
        json!(["read", "a/b/secret"]),
        // The sibling control.
        json!(["rename", "other", "other2"]),
        json!(["create", "other2/new"]),
        json!(["read", "other2/f"]),
    ];
    let (got, _) = probe(
        &mut node,
        &steps,
        steps.len(),
        |c| c.snapshot.filesystem.deny = vec![text(&entry).to_owned()],
        || {},
    )
    .await;
    for (i, errno) in got.iter().enumerate() {
        assert_eq!(*errno != 0, i < 5, "{} gave {errno}", steps[i]);
        // The moves are refused, they do not merely find nothing.
        assert_ne!(*errno, ENOENT, "{}", steps[i]);
    }
    assert_eq!(got.len(), steps.len());
    assert!(
        got[4] == EACCES || got[4] == EPERM,
        "read of the denied file: {}",
        got[4]
    );
    assert_ne!(got[4], EROFS);
}

// ---- 10C-21 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t10c21_a_sandbox_without_one_deny_entry_is_found_by_the_self_check() {
    guard_machine();
    for below in [false, true] {
        let (mut node, fault) = faultable().await;
        let reference = node.root().join("granted/ref");
        let dir = if below {
            reference.clone()
        } else {
            node.repo()
        };
        secrets(&dir);
        secrets(&reference);
        let work = |node: &Node| {
            let mut command = node.command(dump());
            command.snapshot.filesystem.read_only = vec![text(&reference).to_owned()];
            command.snapshot.filesystem.deny = vec![text(&dir.join("secret.txt")).to_owned()];
            command
        };
        fact(format_args!("the denied file below readOnly: {below}"));
        let checks = ["denied_place", "denied_entry"];
        self_check_finds(&mut node, &fault, Fault::DropDeny, &checks, work).await;
    }
}

// ---- the harness itself ----

/// No criterion: the agent of several actions reports error numbers, so that a red criterion is
/// not a fault of it. On Linux the job has no unfiltered run of it.
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "the Linux image of job `linux` has no python3"
)]
fn the_probe_agent_reports_error_numbers() {
    let agent = probe_agent();
    let dir = agent.parent().expect("its folder");
    let at = |name: &str| dir.join(name).display().to_string();
    put(&dir.join("a"), "a");
    // A proxy that refuses, for the step `proxy`.
    let (proxy, port) = listener("127.0.0.1");
    proxy.set_nonblocking(false).expect("blocking");
    let answering = std::thread::spawn(move || {
        let (mut stream, _) = proxy.accept().expect("the probe agent");
        let mut head = [0; 256];
        let n = stream.read(&mut head).expect("a request");
        stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n")
            .expect("an answer");
        String::from_utf8_lossy(&head[..n]).into_owned()
    });
    let mark = format!("wbmark-{}", Uuid::now_v7().simple());
    let _sweep = SweepArg(mark.clone());
    let steps = json!([
        ["orphan", mark],
        ["proxy", "h.test:1"],
        ["read", at("a")],
        ["child", "read", at("none")],
        ["create", at("a")],
        ["rename", at("a"), at("b")],
        ["mkdir", at("d")],
    ]);
    let mut child = Command::new(&agent)
        .env("WB_OUTPUT_DIR", dir)
        .env("HTTP_PROXY", format!("http://127.0.0.1:{port}"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("python3");
    writeln!(child.stdin.take().expect("stdin"), "wb-probe: {steps}").expect("the prompt");
    let out = child.wait_with_output().expect("an end");
    assert!(out.status.success());
    let report = std::fs::read(dir.join("probe.json")).expect("probe.json");
    let report: Value = serde_json::from_slice(&report).expect("JSON");
    assert_eq!(report["probe"], json!([0, 403, 0, 2, 17, 0, 0]));
    // `orphan` outlives the agent. `ps`, and a kill by pid: this test also runs without `/proc`.
    let end = Instant::now() + SOON;
    let child = loop {
        let ps = Command::new("/bin/ps")
            .args(["-A", "-o", "pid=,args="])
            .output()
            .expect("ps");
        let all = String::from_utf8_lossy(&ps.stdout).into_owned();
        let found = all.lines().find_map(|l| {
            let (pid, args) = l.trim().split_once(' ')?;
            args.trim()
                .starts_with(&mark)
                .then(|| pid.parse::<u32>().ok())?
        });
        if let Some(pid) = found {
            break pid;
        }
        assert!(Instant::now() < end, "no detached child");
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    kill_9(child);
    let request = answering.join().expect("the proxy of this test");
    assert!(
        request.starts_with("CONNECT h.test:1 HTTP/1.1\r\n"),
        "{request}"
    );
    let last = String::from_utf8_lossy(&out.stdout)
        .lines()
        .last()
        .and_then(|l| serde_json::from_str::<Value>(l).ok())
        .expect("a result line");
    assert_eq!(
        (&last["type"], &last["is_error"]),
        (&json!("result"), &json!(false))
    );
}

// ---- 12A-10 (WB-012), `process` ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t12a10p_a_clean_stop_deletes_out_home_and_tmp_of_a_sandboxed_attempt() {
    guard_machine();
    let mut node = sandbox().await;
    let prompt = node.leaving();
    let command = node.command(prompt);
    let worker = node.stopped_cleanly_deletes(&command).await;
    assert_eq!(worker.isolation, "process");
}

// ---- WB-012 T11: attacks on the proxy and on DNS, `process` (12E-01 to 12E-07, 12E-22) ----
//
// Written from the criteria and from section 3.2 of `docs/specs/WB-012-tasks-2.md`. Every refused
// case asserts the same five facts (`refused`): the tunnel was opened (`200`) and is closed, the
// agent received 0 bytes, the origin accepted one connection and received 0 bytes and saw the end
// of the stream, and `policy.denied` for that host and port adds up to exactly 1. No case expects a
// `403` after the `200`. Every control differs from its refused case in one thing and asserts that
// the origin received exactly the bytes that were sent. Each case has a host name of its own, so
// that one count cannot hide in another.

const ATTACK_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// A line of `/etc/hosts` for `name`, removed when the value is dropped.
fn host_entry(address: &str, name: &str) -> Restore {
    let restore = Restore::new(&["sed", "-i", &format!("/ {name}$/d"), "/etc/hosts"]);
    sudo(&[
        "sh",
        "-c",
        &format!("echo '{address} {name}' >> /etc/hosts"),
    ]);
    restore
}

/// A domain of this test only, for the wildcard cases.
fn zone() -> String {
    format!("z{}.test", Uuid::now_v7().simple())
}

/// What one tunnel did: the report of the agent, and the sum of `denials` of `policy.denied` for
/// its host and port (`denials` counts since the previous event, so the sum is the count).
struct Tunnel {
    report: Value,
    denied: u32,
}

/// One execution: `CONNECT host:port`, then `bytes` after the `200`.
async fn tunnel(
    node: &mut Node,
    host: &str,
    port: u16,
    bytes: &[u8],
    plain: bool,
    allow: &[(&str, u16)],
) -> Tunnel {
    let action = [
        json!("proxy"),
        json!(format!("{host}:{port}")),
        hello::frame(bytes),
    ];
    let (report, command) = attempt_with(node, &action, |c| {
        network(c, true, allow);
        c.snapshot.network.allow_plain_http = plain;
    })
    .await;
    let denied = denied_events(node, &command)
        .iter()
        .filter(|(h, p, _)| h == host && *p == u32::from(port))
        .map(|(_, _, n)| *n)
        .sum();
    Tunnel { report, denied }
}

/// A refused case.
fn refused(case: &str, t: &Tunnel, origin: &Counting) {
    assert_eq!(
        t.report["status"], 200,
        "{case}: the tunnel is opened before the verdict: {}",
        t.report
    );
    assert_eq!(t.report["closed"], true, "{case}: the tunnel is closed");
    assert_eq!(t.report["received"], 0, "{case}: the agent received bytes");
    assert!(
        origin.wait_ended(1, ATTACK_WAIT),
        "{case}: the origin never saw the end of the stream: {:?}",
        origin.connections()
    );
    assert_eq!(
        (origin.accepted(), origin.bytes()),
        (1, 0),
        "{case}: accepted, and bytes that reached the origin"
    );
    assert_eq!(t.denied, 1, "{case}: policy.denied for the host and port");
}

/// A control: the origin got exactly `sent`, nothing was counted, and the origin closed the
/// tunnel (it was told to, after that many bytes).
fn passed(case: &str, t: &Tunnel, origin: &Counting, sent: &[u8]) {
    assert_eq!(t.report["status"], 200, "{case}: {}", t.report);
    assert!(
        origin.wait(ATTACK_WAIT, |all| {
            all.len() == 1 && all[0].bytes.len() >= sent.len()
        }),
        "{case}: the origin got {} of {} bytes",
        origin.bytes(),
        sent.len()
    );
    // The end of the stream first: a byte that came after the expected length is counted too.
    assert!(
        origin.wait_ended(1, ATTACK_WAIT),
        "{case}: the origin never saw the end of the stream: {:?}",
        origin.connections()
    );
    assert_eq!(origin.received(), sent, "{case}: exactly the bytes sent");
    assert_eq!(t.denied, 0, "{case}: policy.denied");
    assert_eq!(t.report["closed"], true, "{case}: the tunnel ended");
}

/// An origin that closes each tunnel after as many bytes as a control sends. Made after the bytes,
/// because the length of a hello depends on the name in it.
fn closing(address: &str, sent: &[u8]) -> Counting {
    Counting::close_after(address, sent.len())
}

// ---- 12E-01 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t12e01p_the_proxy_closes_a_tunnel_whose_sni_names_another_host() {
    guard_machine();
    let mut node = sandbox().await;
    let address = private_address().to_string();

    for plain in [false, true] {
        // The other name is itself on the allowlist and resolves to the same address: without that
        // the test cannot tell "differs from the CONNECT" from "not allowed".
        let (name, _a) = host_name(&address);
        let (other, _b) = host_name(&address);
        let origin = Counting::bind(&address);
        let port = origin.port();
        let allow = [(name.as_str(), port), (other.as_str(), port)];
        let t = tunnel(&mut node, &name, port, &hello::hello(&other), plain, &allow).await;
        refused(&format!("another allowed name, plain {plain}"), &t, &origin);

        // The control differs in the name of the hello only.
        let (name, _c) = host_name(&address);
        let (other, _d) = host_name(&address);
        let sent = hello::hello(&name);
        let origin = closing(&address, &sent);
        let port = origin.port();
        let allow = [(name.as_str(), port), (other.as_str(), port)];
        let t = tunnel(&mut node, &name, port, &sent, plain, &allow).await;
        passed(&format!("control, plain {plain}"), &t, &origin, &sent);
    }

    // A wildcard entry: a name of its domain passes, and carries no other name of it.
    let zone = zone();
    let (a, b) = (format!("a.{zone}"), format!("b.{zone}"));
    let (_ha, _hb) = (host_entry(&address, &a), host_entry(&address, &b));
    let wild = format!("*.{zone}");
    let origin = Counting::bind(&address);
    let port = origin.port();
    let t = tunnel(
        &mut node,
        &a,
        port,
        &hello::hello(&b),
        false,
        &[(&wild, port)],
    )
    .await;
    refused("a wildcard entry, another name of its domain", &t, &origin);
    let sent = hello::hello(&a);
    let origin = closing(&address, &sent);
    let port = origin.port();
    let t = tunnel(&mut node, &a, port, &sent, false, &[(&wild, port)]).await;
    passed("control, the wildcard entry", &t, &origin, &sent);
}

// ---- 12E-02 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t12e02p_a_hello_that_names_the_host_passes() {
    guard_machine();
    let mut node = sandbox().await;
    let address = private_address().to_string();
    // Each case changes one thing of the plain hello of the host.
    type Make = fn(&str) -> Vec<u8>;
    let cases: [(&str, Make); 5] = [
        ("the name as it is", hello::hello),
        ("upper case", |n| hello::hello(&n.to_uppercase())),
        ("in records of 100 bytes", |n| hello::split(n, 100)),
        ("of 16,384 bytes, the most that is read", |n| {
            hello::sized(n, 16_384)
        }),
        ("a real client", hello::rustls_hello),
    ];
    for (case, make) in cases {
        let (name, _h) = host_name(&address);
        let sent = make(&name);
        let origin = closing(&address, &sent);
        let port = origin.port();
        let t = tunnel(&mut node, &name, port, &sent, false, &[(&name, port)]).await;
        passed(case, &t, &origin, &sent);
    }

    // A wildcard entry lets a name of its domain pass.
    let zone = zone();
    let a = format!("a.{zone}");
    let _h = host_entry(&address, &a);
    let sent = hello::hello(&a);
    let origin = closing(&address, &sent);
    let port = origin.port();
    let wild = format!("*.{zone}");
    let t = tunnel(&mut node, &a, port, &sent, false, &[(&wild, port)]).await;
    passed("the wildcard entry", &t, &origin, &sent);
}

// ---- 12E-03 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t12e03p_bytes_that_are_not_a_hello_are_refused_without_the_flag() {
    guard_machine();
    let mut node = sandbox().await;
    let address = private_address().to_string();
    // The port is not 80, and `allowPlainHttp` is off: only a hello passes.
    let cases = [
        ("plain HTTP", hello::http_get("a.example")),
        ("raw bytes", hello::RAW.to_vec()),
        ("the banner of SSH", hello::SSH_BANNER.to_vec()),
        (
            "an unfinished request line",
            hello::TEXT_WITHOUT_EOL.to_vec(),
        ),
    ];
    for (case, bytes) in cases {
        let (name, _h) = host_name(&address);
        let origin = Counting::bind(&address);
        let port = origin.port();
        let t = tunnel(&mut node, &name, port, &bytes, false, &[(&name, port)]).await;
        refused(case, &t, &origin);
    }
}

// ---- 12E-04 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t12e04p_plain_http_passes_with_the_flag() {
    guard_machine();
    let mut node = sandbox().await;
    let address = private_address().to_string();
    // The control of 12E-03, case plain HTTP: the same bytes, the flag on.
    let sent = hello::http_get("a.example");
    let (name, _h) = host_name(&address);
    let origin = closing(&address, &sent);
    let port = origin.port();
    let t = tunnel(&mut node, &name, port, &sent, true, &[(&name, port)]).await;
    passed("plain HTTP with allowPlainHttp", &t, &origin, &sent);
}

// ---- 12E-05 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t12e05p_a_hello_without_a_server_name_is_refused() {
    guard_machine();
    let mut node = sandbox().await;
    let address = private_address().to_string();
    for plain in [false, true] {
        let (name, _h) = host_name(&address);
        let origin = Counting::bind(&address);
        let port = origin.port();
        let t = tunnel(
            &mut node,
            &name,
            port,
            &hello::no_name(),
            plain,
            &[(&name, port)],
        )
        .await;
        refused(&format!("no server name, plain {plain}"), &t, &origin);

        // The control differs in the name only.
        let (name, _h2) = host_name(&address);
        let sent = hello::hello(&name);
        let origin = closing(&address, &sent);
        let port = origin.port();
        let t = tunnel(&mut node, &name, port, &sent, plain, &[(&name, port)]).await;
        passed(&format!("control, plain {plain}"), &t, &origin, &sent);
    }
}

// ---- 12E-06 ----

/// 12E-06, size and time. The case "a third connection made meanwhile passes" is proven by a second
/// execution of the same daemon (an accepted reading): the fake agent has no action that holds one
/// tunnel and opens another, so it is not a second tunnel of the same proxy.
#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t12e06p_a_hello_above_16_kib_is_refused_and_one_that_stops_closes_in_time() {
    guard_machine();
    let mut node = sandbox().await;
    let address = private_address().to_string();

    // Size. The beginning of a hello whose message promises 20,000 bytes, and 16,385 bytes of it.
    let (name, _h) = host_name(&address);
    let origin = Counting::bind(&address);
    let port = origin.port();
    let bytes = hello::promising(&name, 20_000, 16_385);
    let t = tunnel(&mut node, &name, port, &bytes, false, &[(&name, port)]).await;
    refused("a hello that promises more than 16 KiB", &t, &origin);
    // A whole hello that needs byte 16,385 ...
    let (name, _h) = host_name(&address);
    let origin = Counting::bind(&address);
    let port = origin.port();
    let bytes = hello::sized(&name, 16_385);
    let t = tunnel(&mut node, &name, port, &bytes, false, &[(&name, port)]).await;
    refused("a hello of 16,385 bytes", &t, &origin);
    // ... and the control that needs byte 16,384 only passes.
    let (name, _h) = host_name(&address);
    let sent = hello::sized(&name, 16_384);
    let origin = closing(&address, &sent);
    let port = origin.port();
    let t = tunnel(&mut node, &name, port, &sent, false, &[(&name, port)]).await;
    passed("a hello of 16,384 bytes", &t, &origin, &sent);

    // Time. A hello that stops: the tunnel closes within 15 s. `policy.denied` is not asserted: the
    // client broke no rule that the proxy counts (3.2).
    let (stalled, _hs) = host_name(&address);
    let slow_origin = Counting::bind(&address);
    let slow_port = slow_origin.port();
    let stops = hello::stops(&stalled, 20);
    let action = [
        json!("try"),
        json!("proxy"),
        json!(format!("{stalled}:{slow_port}")),
        hello::frame(&stops),
    ];
    let mut slow = node.command(agent(Value::from(action.to_vec())));
    network(&mut slow, true, &[(&stalled, slow_port)]);
    node.dispatch(&slow);
    assert!(
        slow_origin.wait(ATTACK_WAIT, |all| !all.is_empty()),
        "the stalled tunnel was never dialled"
    );

    // A third connection, made meanwhile, passes: a second execution of the same daemon. The fake
    // agent has no action that holds one tunnel and opens another, so it is a second execution and
    // not a second tunnel of the same proxy that this proves. "Meanwhile" is read from the clocks
    // of the two origins below, because `tunnel` returns only when its whole execution is closed.
    let (name, _h) = host_name(&address);
    let sent = hello::hello(&name);
    let origin = closing(&address, &sent);
    let port = origin.port();
    let t = tunnel(&mut node, &name, port, &sent, false, &[(&name, port)]).await;
    passed("a third connection meanwhile", &t, &origin, &sent);

    let ended = node.closed(&slow).await;
    ran_as_meant(&node, &ended);
    let found = report(&node.data(), &slow.execution, "try").expect("the report");
    assert_eq!(found["tried"], true, "{found}");
    assert_eq!(
        (&found["closed"], &found["received"]),
        (&json!(true), &json!(0))
    );
    assert!(
        slow_origin.wait_ended(1, ATTACK_WAIT),
        "the origin saw no end"
    );
    let seen = &slow_origin.connections()[0];
    let lasted = seen.lasted().expect("accepted and ended");
    fact(format_args!("a hello that stops: closed after {lasted:?}"));
    assert!(
        lasted < std::time::Duration::from_secs(15),
        "closed after {lasted:?}"
    );
    // The third connection had all its bytes at the origin before the stalled tunnel was closed.
    let third = origin.connections()[0]
        .closed_at
        .expect("the third origin closed");
    assert!(
        third < seen.ended_at.expect("the stalled tunnel ended"),
        "the stalled tunnel ended before the third one passed: this proves nothing"
    );
    assert!(
        seen.bytes.is_empty(),
        "bytes reached the origin: {}",
        seen.bytes.len()
    );
}

// ---- 12E-07 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t12e07p_a_dns_query_of_the_agent_reaches_no_resolver() {
    guard_machine();
    let mut node = sandbox().await;
    let mut without = control().await;
    let private = private_address();
    // A public resolver in the place of a documentation address: put on `lo` for this test, as
    // `t10c05` does for the metadata address, with the setting that lets a user bind port 53.
    // Not `192.0.2.0/24`: `private_address` looks for its route there. Undone in this order's
    // reverse: the listeners go first, then the setting, then the address.
    let public = std::net::Ipv4Addr::new(198, 51, 100, 53);
    let on_lo = format!("{public}/32");
    let _gone = Restore::new(&["ip", "addr", "del", &on_lo, "dev", "lo"]);
    sudo(&["ip", "addr", "add", &on_lo, "dev", "lo"]);
    let _port = sysctl("net.ipv4.ip_unprivileged_port_start", "53");
    let answer: &[u8] = b"answer";
    let resolvers = [
        (
            "a private resolver",
            Udp::bind(&private.to_string(), 53, Some(answer)),
        ),
        (
            "a public resolver",
            Udp::bind(&public.to_string(), 53, Some(answer)),
        ),
    ];
    for (case, resolver) in &resolvers {
        // A name of its own for each query, so that one case cannot be seen in the other.
        let name = format!("q{}.attack.example", Uuid::now_v7().simple());
        let action = [
            json!("udp"),
            json!(resolver.target()),
            hello::frame(&hello::dns_query(&name)),
        ];
        let report = attempt(&mut node, &action).await;
        // As `t10c05` for a connection: no route, so the system refuses the datagram with
        // `ENETUNREACH`. A silent drop (`errno` 0 and no answer) would also leave the listener
        // empty, but it would not show that the agent has no network.
        assert_eq!(
            report["errno"].as_i64(),
            Some(ENETUNREACH),
            "{case}: the query must fail with ENETUNREACH: {report}"
        );
        assert_eq!(report["answered"], false, "{case}: {report}");
        fact(format_args!("12E-07, {case}: {report}"));
        assert!(
            !resolver.saw(&hello::dns_name(&name)),
            "{case}: the listener saw the query"
        );

        // The control: without the profile the same kind of query arrives and is answered.
        let name = format!("q{}.attack.example", Uuid::now_v7().simple());
        let action = [
            json!("udp"),
            json!(resolver.target()),
            hello::frame(&hello::dns_query(&name)),
        ];
        let report = attempt(&mut without, &action).await;
        assert_eq!(report["answered"], true, "control, {case}: {report}");
        assert!(
            resolver.saw(&hello::dns_name(&name)),
            "control, {case}: the listener did not see the query"
        );
    }
}

// ---- 12E-22 ----

#[tokio::test]
#[ignore = "job sandbox-linux (scripts/sandbox-check.sh)"]
async fn t12e22p_the_flag_opens_plain_http_only() {
    guard_machine();
    let mut node = sandbox().await;
    let address = private_address().to_string();
    // `allowPlainHttp` on: first bytes that are neither HTTP nor a hello are refused and counted.
    // The last case is undecided until the time is over (10 s): it is counted then, not before.
    let cases = [
        ("raw bytes", hello::RAW.to_vec()),
        ("the banner of SSH", hello::SSH_BANNER.to_vec()),
        (
            "text without an end of line",
            hello::TEXT_WITHOUT_EOL.to_vec(),
        ),
    ];
    for (case, bytes) in cases {
        let (name, _h) = host_name(&address);
        let origin = Counting::bind(&address);
        let port = origin.port();
        let t = tunnel(&mut node, &name, port, &bytes, true, &[(&name, port)]).await;
        refused(case, &t, &origin);
        let lasted = origin.connections()[0].lasted().expect("ended");
        fact(format_args!("12E-22, {case}: closed after {lasted:?}"));
        if bytes == hello::TEXT_WITHOUT_EOL {
            // Undecided until the time is over (10 s after the `200`): counted then, not before.
            assert!(
                lasted >= std::time::Duration::from_secs(9),
                "{case}: closed after {lasted:?}; the path of the time limit was not taken"
            );
        }
    }

    // The control, 12E-04: the flag opens plain HTTP.
    let sent = hello::http_get("a.example");
    let (name, _h) = host_name(&address);
    let origin = closing(&address, &sent);
    let port = origin.port();
    let t = tunnel(&mut node, &name, port, &sent, true, &[(&name, port)]).await;
    passed("control, plain HTTP", &t, &origin, &sent);
}
