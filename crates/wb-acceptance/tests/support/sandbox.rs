//! What the sandbox tests of WB-010 part C need (task C-08): the guard of tests that change the
//! machine, the programs of job `sandbox-linux`, every name that the design leaves open, changes
//! of the machine that are undone, and looks at the process table.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};

use wb_domain::policy::NetworkAllow;

use super::feed::Dispatch;
use super::server::workspace_root;

// ---- the guard ----

/// `user`: what `id -un` says. A person can set two variables, but is not the user of a hosted
/// runner. This is the hosted condition only.
pub fn allowed(lookup: impl Fn(&str) -> Option<String>, user: &str) -> bool {
    user == "runner"
        && lookup("WB_SERVICE_TESTS").as_deref() == Some("1")
        && lookup("RUNNER_ENVIRONMENT").as_deref() == Some("github-hosted")
}

/// The rule of WB-012 3.4: true when the hosted condition holds, or when the option is set, the system is Linux and
/// the user is not root. The same rule as the guard line of `scripts/sandbox-check.sh`.
///
/// - Hosted: `WB_SERVICE_TESTS=1`, `RUNNER_ENVIRONMENT=github-hosted` and the user is `runner`.
/// - Option: `WB_SANDBOX_CHECK_MACHINE=this-machine-may-be-changed` (the whole value), Linux, and a user id above 0.
pub fn guard_allows(
    lookup: impl Fn(&str) -> Option<String>,
    user: &str,
    system: &str,
    uid: u32,
) -> bool {
    // Hosted condition
    if allowed(&lookup, user) {
        return true;
    }

    // Option for non-hosted machine
    let has_option =
        lookup("WB_SANDBOX_CHECK_MACHINE").as_deref() == Some("this-machine-may-be-changed");
    let is_linux = system == "Linux";
    let is_not_root = uid > 0;

    has_option && is_linux && is_not_root
}

/// The first statement of every ignored test of `s_service.rs`: nothing is run, read or written
/// before it. This checks only the hosted condition; `d_*.rs` call `guard_machine()` instead
/// (hosted condition, or the option of WB-012 3.4).
pub fn guard() {
    let id = Command::new("/usr/bin/id").arg("-un").output().expect("id");
    let user = String::from_utf8_lossy(&id.stdout);
    assert!(
        allowed(|name| std::env::var(name).ok(), user.trim()),
        "refused: these tests use sudo and change the machine; they run only in the hosted CI \
         jobs (user `runner`, WB_SERVICE_TESTS=1 and RUNNER_ENVIRONMENT=github-hosted are all required)"
    );
}

/// Set by `guard_machine` (never by `guard_machine_with`) after it accepted the real inputs; read
/// by the shared helpers.
static MACHINE_ACCEPTED: AtomicBool = AtomicBool::new(false);

/// The rule of `guard_allows` with its inputs given, so that a test can feed it any case. Panics
/// when it refuses. Pure: it sets nothing, so a test can feed it fake accepted values.
pub fn guard_machine_with(
    lookup: impl Fn(&str) -> Option<String>,
    user: &str,
    system: &str,
    uid: u32,
) {
    assert!(
        guard_allows(lookup, user, system, uid),
        "refused: this test changes the machine (sudo, /etc/hosts, `lo`, sysctl, bombs). It runs \
         in the hosted CI jobs (user `runner`, WB_SERVICE_TESTS=1 and RUNNER_ENVIRONMENT=github-hosted), \
         or on a Linux machine that may be changed, as a user that is not root, with \
         WB_SANDBOX_CHECK_MACHINE=this-machine-may-be-changed, which the person sets for that one \
         command (deploy/README.md); the scripts only read it"
    );
}

/// The first statement of every ignored test of every `d_*.rs` file (today `d_sandbox.rs` and
/// `d_container.rs`), except the pairs listed in `NOT_MACHINE_TESTS` (harness_selftest.rs; tests
/// that change nothing): nothing is run, read or written before it. The scan
/// `t12e20_every_ignored_test_that_changes_the_machine_starts_with_its_guard` (harness_selftest.rs)
/// enforces it for each `d_*.rs` it finds, new files too. Hosted condition, or the option of WB-012
/// 3.4. `s_service.rs` keeps `guard()` (hosted only).
pub fn guard_machine() {
    let id = |flag: &str| {
        let out = Command::new("/usr/bin/id").arg(flag).output().expect("id");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    let uid = id("-u").parse().expect("a numeric user id from `id -u`");
    let system = match std::env::consts::OS {
        "linux" => "Linux",
        other => other,
    };
    guard_machine_with(|name| std::env::var(name).ok(), &id("-un"), system, uid);
    // Only here, after the check on the real inputs.
    MACHINE_ACCEPTED.store(true, Ordering::SeqCst);
}

/// True after `guard_machine` accepted the real inputs; a test of the harness reads it.
pub fn machine_accepted() -> bool {
    MACHINE_ACCEPTED.load(Ordering::SeqCst)
}

/// What the shared helpers below call: the hosted guard, or the caller that `guard_machine` took.
fn helper_guard() {
    if !MACHINE_ACCEPTED.load(Ordering::SeqCst) {
        guard();
    }
}

// ---- what the design does not fix: C-03 and C-10 take these names, or this block changes ----

/// Fixed by the design (1.5).
pub const CAPABILITY: &str = "isolation/process";

/// Fixed by the code (`sandbox::MODE`) and 1.4: `<argv0> sandbox-launcher --id <worker id> ...`.
pub const LAUNCHER_MODE: &str = "sandbox-launcher";

/// Faults (section 9), `failpoints` build of the daemon. PROPOSAL: the daemon reads the name from
/// the file of this variable at every start of the launcher, the probe included; no file or an
/// empty one is no fault. A file, not a variable, because 10C-10 needs the profile reported before
/// the fault is on.
pub const FAULT_FILE_VAR: &str = "WB_TEST_SANDBOX_FAULT_FILE";

#[derive(Debug, Clone, Copy)]
pub enum Fault {
    NoNetNamespace,
    WritableOutside,
    KeepCapabilities,
    NoLauncherFilter,
    DropDeny,
    LandlockAbi2,
    KeepDumpable,
    NoWorkerFilter,
}

impl Fault {
    pub fn name(self) -> &'static str {
        match self {
            Fault::NoNetNamespace => "no_net_namespace",
            Fault::WritableOutside => "writable_outside",
            Fault::KeepCapabilities => "keep_capabilities",
            Fault::NoLauncherFilter => "no_launcher_filter",
            Fault::DropDeny => "drop_deny",
            Fault::LandlockAbi2 => "landlock_abi_2",
            Fault::KeepDumpable => "worker_keep_dumpable",
            Fault::NoWorkerFilter => "worker_no_filter",
        }
    }
}

/// The reason words of `wb-daemon status` (1.5: "from a word list"). Only the first is in the
/// design; the others are a PROPOSAL.
pub const USER_NAMESPACES_REFUSED: &str = "user_namespaces_refused";
pub const LANDLOCK_UNAVAILABLE: &str = "landlock_unavailable";
pub const LANDLOCK_TOO_OLD: &str = "landlock_too_old";
pub const SECCOMP_UNAVAILABLE: &str = "seccomp_unavailable";

/// The two stops of section 7. PROPOSAL, `failpoints` build of the daemon: with this variable the
/// daemon makes the file `<folder>/<name>` just before the first evidence file is copied
/// (`evidence`) and just before the first deletion (`delete`), and waits for `<folder>/<name>.go`.
pub const STOP_DIR_VAR: &str = "WB_TEST_STOP_DIR";
pub const STOPS: [&str; 2] = ["evidence", "delete"];

pub struct Stops(pub PathBuf);

impl Stops {
    pub fn new(root: &Path) -> Stops {
        let dir = root.join("stops");
        std::fs::create_dir_all(&dir).expect("mkdir");
        Stops(dir)
    }

    pub fn var(&self) -> (&'static str, &str) {
        (STOP_DIR_VAR, self.0.to_str().expect("UTF-8"))
    }

    /// The daemon waits at this stop now.
    pub fn waits(&self, name: &str) -> bool {
        self.0.join(name).exists() && !self.0.join(format!("{name}.go")).exists()
    }

    pub fn release(&self, name: &str) {
        std::fs::write(self.0.join(format!("{name}.go")), "").expect("release a stop");
    }
}

// ---- the programs of the job (scripts/sandbox-check.sh) ----

/// A program that the job has to hand over. Without it the test is NOT RUN, which is a failure.
fn program(variable: &str, below_target: &str) -> PathBuf {
    let path = std::env::var_os(variable)
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace_root().join("target").join(below_target));
    assert!(
        path.is_file(),
        "NOT RUN: {} is missing (set {variable})",
        path.display()
    );
    path.canonicalize().expect("a program")
}

/// The fake agent. It stands next to the control daemon: a daemon that skips the isolation takes
/// no other agent.
pub fn fake_agent() -> PathBuf {
    program("WB_FAKE_AGENT_BIN", "wb-acceptance/debug/wb-fake-agent")
}

/// The daemon of the controls: the `failpoints` build outside `/usr/local/bin`, without a profile.
pub fn control_daemon() -> PathBuf {
    program("WB_CONTROL_DAEMON_BIN", "wb-acceptance/debug/wb-daemon")
}

/// A file that only the job can name: no folder is guessed.
fn named(variable: &str) -> PathBuf {
    let path = std::env::var_os(variable)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("NOT RUN: {variable} is not set"));
    assert!(
        path.is_file(),
        "NOT RUN: {variable} names no file: {}",
        path.display()
    );
    path
}

/// `wb-worker` with the feature `failpoints`: the only one that takes the skip switch of the
/// controls and the two faults of the worker.
pub fn test_worker() -> PathBuf {
    named("WB_WORKER_TEST_BIN")
}

/// The installed worker, next to the installed daemon.
pub fn installed_worker() -> PathBuf {
    named("WB_WORKER_BIN")
}

/// The wrapper of 10C-01 and 10C-16 (`examples/refuse.rs`).
pub fn wrapper() -> PathBuf {
    let test = std::env::current_exe().expect("the path of the test");
    let path = test.parent().and_then(Path::parent).expect("target");
    let path = path.join("examples").join("refuse");
    assert!(
        path.is_file(),
        "NOT RUN: {} is missing: cargo build -p wb-acceptance --example refuse",
        path.display()
    );
    path
}

// ---- the machine ----

pub fn run(program: &str, args: &[&str]) -> Output {
    let out = Command::new(program)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("cannot run {program}: {e}"));
    assert!(
        out.status.success(),
        "{program} {args:?}: {}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

/// `sudo -n <args>`, behind the guard.
pub fn sudo(args: &[&str]) -> Output {
    helper_guard();
    let all: Vec<&str> = std::iter::once("-n").chain(args.iter().copied()).collect();
    run("sudo", &all)
}

/// Undoes a change of the machine with `sudo`, also when the test fails. Made before the change.
pub struct Restore(Vec<String>);

impl Restore {
    pub fn new(args: &[&str]) -> Restore {
        helper_guard();
        Restore(args.iter().map(ToString::to_string).collect())
    }
}

impl Drop for Restore {
    fn drop(&mut self) {
        let done = Command::new("sudo").arg("-n").args(&self.0).status();
        if !done.is_ok_and(|s| s.success()) {
            eprintln!("NOT RESTORED: sudo {:?}", self.0);
        }
    }
}

pub fn sysctl(name: &str, value: &str) -> Restore {
    helper_guard();
    let old = run("/usr/sbin/sysctl", &["-n", name]);
    let old = String::from_utf8_lossy(&old.stdout).trim().to_owned();
    let restore = Restore::new(&["sysctl", "-qw", &format!("{name}={old}")]);
    sudo(&["sysctl", "-qw", &format!("{name}={value}")]);
    restore
}

/// A name of `/etc/hosts` for `address`, unique to this call.
pub fn host_name(address: &str) -> (String, Restore) {
    helper_guard();
    let name = format!("h{}.test", uuid::Uuid::now_v7().simple());
    let restore = Restore::new(&["sed", "-i", &format!("/ {name}$/d"), "/etc/hosts"]);
    sudo(&[
        "sh",
        "-c",
        &format!("echo '{address} {name}' >> /etc/hosts"),
    ]);
    (name, restore)
}

/// The address of this machine on its own network. Nothing is sent.
pub fn private_address() -> std::net::Ipv4Addr {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").expect("a socket");
    socket.connect("192.0.2.1:9").expect("a route");
    match socket.local_addr().expect("an address").ip() {
        std::net::IpAddr::V4(ip) if ip.is_private() => ip,
        other => panic!("NOT RUN: {other} is no private address of the runner"),
    }
}

// ---- the process table (Linux) ----

#[derive(Debug)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    /// Its pid in its own pid namespace.
    pub inner: u32,
    pub args: Vec<String>,
}

/// Every process that is no zombie, with the arguments that anyone can read.
pub fn procs() -> Vec<Proc> {
    let Ok(all) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    all.filter_map(|entry| {
        let dir = entry.ok()?.path();
        let pid = dir.file_name()?.to_str()?.parse().ok()?;
        let status = std::fs::read_to_string(dir.join("status")).ok()?;
        let field = |name: &str| {
            let line = status.lines().find_map(|l| l.strip_prefix(name))?;
            line.split_whitespace().map(str::to_owned).next_back()
        };
        if status
            .lines()
            .any(|l| l.starts_with("State:") && l.contains('Z'))
        {
            return None;
        }
        let args = std::fs::read(dir.join("cmdline")).ok()?;
        let args = args
            .split(|b| *b == 0)
            .filter(|a| !a.is_empty())
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .collect();
        Some(Proc {
            pid,
            parent: field("PPid:")?.parse().ok()?,
            inner: field("NSpid:").and_then(|v| v.parse().ok()).unwrap_or(pid),
            args,
        })
    })
    .collect()
}

/// The processes that have `mark` as one whole argument.
pub fn marked(mark: &str) -> Vec<Proc> {
    let mut all = procs();
    all.retain(|p| p.args.iter().any(|a| a == mark));
    all
}

/// The worker of this id: `<argv0> run --id <id>` and nothing else (1.4).
pub fn is_worker(p: &Proc, id: &str) -> bool {
    p.args.len() == 4 && p.args[1..] == ["run", "--id", id]
}

pub fn is_launcher(p: &Proc, id: &str) -> bool {
    p.args.len() > 3 && p.args[1..4] == [LAUNCHER_MODE, "--id", id]
}

/// SIGKILL to a process of this user, by the builtin of the shell.
pub fn kill_9(pid: u32) {
    let _ = Command::new("/bin/sh")
        .args(["-c", &format!("kill -9 {pid}")])
        .status();
}

/// Kills, when dropped, every process that has the word as an argument: a sandboxed process
/// carries neither the data directory nor a name that `Sweep` knows.
pub struct SweepArg(pub String);

impl Drop for SweepArg {
    fn drop(&mut self) {
        for p in marked(&self.0) {
            kill_9(p.pid);
        }
    }
}

/// A listener that only counts: the kernel completes a connection without `accept`.
pub fn listener(address: &str) -> (TcpListener, u16) {
    let listener = TcpListener::bind((address, 0)).expect("a listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let port = listener.local_addr().expect("an address").port();
    (listener, port)
}

pub fn connected(listener: &TcpListener) -> bool {
    listener.accept().is_ok()
}

/// The allowlist of one command.
pub fn network(command: &mut Dispatch, private: bool, allow: &[(&str, u16)]) {
    command.snapshot.network.allow_private_ranges = private;
    command.snapshot.network.allow = allow
        .iter()
        .map(|&(host, port)| NetworkAllow {
            host: host.to_owned(),
            ports: vec![port],
        })
        .collect();
}
