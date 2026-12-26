//! The installed launcher builds the sandbox around the installed worker (WB-010 tasks, part C,
//! sections 1.2, 1.3 and 3). It needs the AppArmor file of `deploy/service/` and the `failpoints`
//! build of the daemon, so it runs only through `scripts/sandbox-check.sh launcher_starts_worker`
//! on a hosted runner. What it prints is what the worker's mount table looks like.
//!
//! It also shows how the sandbox ends on a signal, what it does with a hard limit of its parent,
//! the limit of single mounts, the refusal of `prlimit64` on process 1, that the self-check sees
//! both faults of the worker, and the join of a cgroup. It uses `sudo`: for a delegated cgroup
//! through `systemd-run`, and to put a script or the `failpoints` build of the worker in the place
//! of the installed one, which it puts back.
#![cfg(target_os = "linux")]

use std::ffi::OsString;
use std::io::{BufRead as _, BufReader, Read, Write as _};
use std::net::TcpListener;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};
use wb_proto::Message as _;
use wb_proto::pb;

mod sandbox_guard;

const ID: &str = "0197a000-0000-7000-8000-000000000001";

/// Refuses on anything but a hosted runner or a Linux machine with the option set, before anything is made.
fn guard() {
    let user = Command::new("id").arg("-un").output().expect("id");
    let uid = Command::new("id").arg("-u").output().expect("id");
    let uid_str = String::from_utf8_lossy(&uid.stdout)
        .trim()
        .parse::<u32>()
        .unwrap_or(0);
    let system = Command::new("uname").arg("-s").output().expect("uname");
    let system_str = String::from_utf8_lossy(&system.stdout).trim().to_string();

    let allowed = sandbox_guard::guard_allows(
        |name| std::env::var(name).ok(),
        String::from_utf8_lossy(&user.stdout).trim(),
        &system_str,
        uid_str,
    );
    assert!(
        allowed,
        "refused: this test runs only on a hosted runner or a Linux machine with WB_SANDBOX_CHECK_MACHINE=this-machine-may-be-changed"
    );
}

struct Sandbox {
    daemon: PathBuf,
    dir: PathBuf,
    /// `--ro`, `--deny` and `--home-file`, in their order.
    lists: Vec<String>,
}

impl Sandbox {
    /// What follows `--parent <pid>`.
    fn rest(&self) -> Vec<OsString> {
        let mut out: Vec<OsString> = vec!["--dir".into(), self.dir.clone().into()];
        out.extend(self.lists.iter().map(OsString::from));
        out.extend(["--max-file-bytes", "1048576"].map(OsString::from));
        out
    }

    fn start(&self, parent: u32, tail: &[&str]) -> Child {
        let mut command = Command::new(&self.daemon);
        command
            .arg0("wb-sandbox-launcher")
            .args([
                "sandbox-launcher",
                "--id",
                ID,
                "--parent",
                &parent.to_string(),
            ])
            .args(self.rest())
            .args(tail)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.spawn().expect("the launcher starts")
    }

    /// The probe's way: one `Start`, then the exit code and stderr of a `--self-check` run.
    fn self_check(&self, target: &Path, address: &str, faults: &[&str]) -> (Option<i32>, String) {
        let tail = [&["--self-check"][..], faults].concat();
        let mut launcher = self.start(std::process::id(), &tail);
        let errors = said(launcher.stderr.take().expect("stderr"));
        let start = pb::IpcStart {
            ipc_version: 1,
            worker_id: ID.to_owned(),
            sandbox_check_paths: vec![target.display().to_string()],
            sandbox_check_address: address.to_owned(),
            ..Default::default()
        };
        let body = pb::WorkerIpc {
            frame: Some(pb::worker_ipc::Frame::Start(start)),
        }
        .encode_to_vec();
        let mut stdin = launcher.stdin.take().expect("stdin");
        // A launcher that already failed has closed the pipe.
        let _ = stdin.write_all(&(body.len() as u32).to_be_bytes());
        let _ = stdin.write_all(&body);
        drop(stdin);
        let status = end(&mut launcher);
        (status.code(), errors.join().expect("stderr"))
    }
}

fn said(mut from: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = from.read_to_string(&mut text);
        text
    })
}

fn end(child: &mut Child) -> ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(status) = child.try_wait().expect("wait") {
            return status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("the launcher did not end");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The pid in the `Hello` of the worker.
fn hello(from: &mut impl Read) -> Option<u32> {
    let mut length = [0; 4];
    from.read_exact(&mut length).ok()?;
    let mut body = vec![0; u32::from_be_bytes(length).min(1 << 20) as usize];
    from.read_exact(&mut body).ok()?;
    match pb::WorkerIpc::decode(body.as_slice()).ok()?.frame? {
        pb::worker_ipc::Frame::Hello(hello) => Some(hello.pid),
        _ => None,
    }
}

/// A run that reached `Hello`, with the pid of the worker as we see it.
fn running(mut launcher: Child) -> (Child, std::thread::JoinHandle<String>, u32) {
    let errors = said(launcher.stderr.take().expect("stderr"));
    let Some(pid) = hello(launcher.stdout.as_mut().expect("stdout")) else {
        let status = end(&mut launcher);
        panic!("no Hello, {status}: {}", errors.join().expect("stderr"));
    };
    assert_eq!(pid, 1, "the worker is process 1 of its pid namespace");
    let outer = launcher.id();
    let children = std::fs::read_to_string(format!("/proc/{outer}/task/{outer}/children"))
        .expect("the children of the launcher");
    let worker = children.split_whitespace().next().expect("a worker");
    (launcher, errors, worker.parse().expect("a pid"))
}

/// Gone, or ended and not yet collected.
fn ended(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat
            .rsplit_once(')')
            .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')),
        Err(_) => true,
    }
}

/// A signal to the launcher ends the whole sandbox.
fn ends_by_a_signal(sandbox: &Sandbox) {
    for signal in [Signal::TERM, Signal::KILL] {
        let (mut launcher, errors, worker) = running(sandbox.start(std::process::id(), &[]));
        assert!(!ended(worker));
        kill_process(Pid::from_child(&launcher), signal).expect("kill");
        let status = end(&mut launcher);
        assert_eq!(status.signal(), Some(signal.as_raw()), "{status}");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ended(worker) {
            assert!(
                Instant::now() < deadline,
                "{signal:?}: the worker is still alive"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        // Nothing holds a pipe of the sandbox any more.
        let mut stdout = launcher.stdout.take().expect("stdout");
        stdout
            .read_to_end(&mut Vec::new())
            .expect("the end of stdout");
        errors.join().expect("the end of stderr");
        let stdin = launcher.stdin.as_mut().expect("stdin").write_all(b"x");
        assert!(stdin.is_err(), "{signal:?}: someone still holds stdin");
    }
}

/// A hard limit of the parent cannot be raised: the file size takes the smaller value, and a core
/// limit of 0 stops the launcher.
fn keeps_a_hard_limit_of_its_parent(sandbox: &Sandbox) {
    let start = |limit: &str| {
        let parent = std::process::id().to_string();
        Command::new("/usr/bin/prlimit")
            .arg(limit)
            .arg(&sandbox.daemon)
            .args(["sandbox-launcher", "--id", ID, "--parent", &parent])
            .args(sandbox.rest())
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("prlimit")
    };
    let mut launcher = start("--core=0:0");
    let errors = said(launcher.stderr.take().expect("stderr"));
    assert_eq!(end(&mut launcher).code(), Some(71));
    let errors = errors.join().expect("stderr");
    assert!(errors.contains("sandbox: core_limit errno 1"), "{errors}");

    let (mut launcher, errors, worker) = running(start("--fsize=4096:4096"));
    let limits = std::fs::read_to_string(format!("/proc/{worker}/limits")).expect("limits");
    let file = limits.lines().find(|l| l.starts_with("Max file size"));
    let values: Vec<&str> = file.expect("a line").split_whitespace().collect();
    assert_eq!(values[3..5], ["4096", "4096"], "{limits}");
    drop(launcher.stdin.take());
    let status = end(&mut launcher);
    let errors = errors.join().expect("stderr");
    assert_eq!(status.code(), Some(20), "{errors}");
}

/// `--cgroup`: the launcher joins it, and the worker is born in it. The runner's own cgroup is not
/// delegated, so systemd makes a unit with one that is, and the launcher starts from there.
fn joins_its_cgroup(sandbox: &Sandbox) {
    // A cgroup that is not there: the step is named.
    let mut refused = sandbox.start(std::process::id(), &["--cgroup", "/sys/fs/cgroup/wb-none"]);
    let errors = said(refused.stderr.take().expect("stderr"));
    assert_eq!(end(&mut refused).code(), Some(71));
    let errors = errors.join().expect("stderr");
    assert!(errors.contains("sandbox: cgroup errno 2"), "{errors}");

    // The shell makes a leaf below the delegated cgroup and starts the launcher as its child, not
    // with `exec`: a service starts as the leader of its group, and the launcher must not be one.
    let script = format!(
        r#"c=/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/leaf
mkdir "$c" && echo "$c" >&2 && "$0" sandbox-launcher --id {ID} --parent $$ "$@" --cgroup "$c"
exit $?"#
    );
    let uid = format!("--uid={}", rustix::process::getuid().as_raw());
    let mut service = Command::new("sudo")
        .args([
            "-n",
            "systemd-run",
            "--pipe",
            "--wait",
            "--collect",
            "--quiet",
        ])
        // The script is not for systemd to expand.
        .args([
            &uid,
            "--expand-environment=no",
            "--property=Delegate=yes",
            "--",
        ])
        .args(["/bin/sh", "-c", &script])
        .arg(&sandbox.daemon)
        .args(sandbox.rest())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("systemd-run");
    let mut errors = BufReader::new(service.stderr.take().expect("stderr"));
    let mut leaf = String::new();
    errors.read_line(&mut leaf).expect("stderr");
    let Some(_) = hello(service.stdout.as_mut().expect("stdout")) else {
        let status = end(&mut service);
        panic!(
            "no Hello, {status}: {leaf}{}",
            said(errors).join().expect("stderr")
        );
    };
    let procs = format!("{}/cgroup.procs", leaf.trim_end());
    let inside: Vec<String> = std::fs::read_to_string(&procs)
        .unwrap_or_else(|e| panic!("{procs}: {e}"))
        .lines()
        .map(|pid| std::fs::read_to_string(format!("/proc/{pid}/cmdline")).expect("cmdline"))
        .collect();
    assert_eq!(inside.len(), 2, "the launcher and the worker: {inside:?}");
    let workers = inside
        .iter()
        .filter(|c| c.starts_with("wb-sandbox-worker\0"));
    assert_eq!(workers.count(), 1, "{inside:?}");
    drop(service.stdin.take());
    let errors = said(errors);
    let status = end(&mut service);
    assert_eq!(
        status.code(),
        Some(20),
        "{}",
        errors.join().expect("stderr")
    );
}

/// 10,000 single mounts in the rebuilt `readOnly` folders pass, one more is refused.
fn stops_at_the_mount_limit(sandbox: &Sandbox, many: &Path, target: &Path, address: &str) {
    std::fs::create_dir_all(many).expect("the folder");
    std::fs::write(many.join("secret"), "content").expect("the denied file");
    for number in 0..=10_000 {
        std::fs::write(many.join(format!("f{number}")), "").expect("a file");
    }
    let text = |p: &Path| p.display().to_string();
    let sandbox = Sandbox {
        daemon: sandbox.daemon.clone(),
        dir: sandbox.dir.clone(),
        lists: vec![
            "--ro".to_owned(),
            text(many),
            "--deny".to_owned(),
            text(&many.join("secret")),
        ],
    };
    let (code, errors) = sandbox.self_check(target, address, &[]);
    assert_eq!(code, Some(71), "{errors}");
    assert!(
        errors.contains("sandbox: rebuild_limit errno 0"),
        "{errors}"
    );
    std::fs::remove_file(many.join("f0")).expect("one less");
    let began = Instant::now();
    let (code, errors) = sandbox.self_check(target, address, &[]);
    assert_eq!(code, Some(0), "{errors}");
    let _ = writeln!(std::io::stdout(), "10,000 mounts: {:?}", began.elapsed());
    std::fs::remove_dir_all(many).expect("the folder goes");
}

/// The installed worker is replaced while this lives.
struct Swapped {
    installed: PathBuf,
    normal: PathBuf,
}

fn install(from: &Path, to: &Path) -> bool {
    Command::new("sudo")
        .args(["-n", "install", "-m", "0755", "-o", "root", "-g", "root"])
        .args([from, to])
        .status()
        .expect("sudo")
        .success()
}

impl Drop for Swapped {
    fn drop(&mut self) {
        // Not an assert: this may run while a failure unwinds.
        if !install(&self.normal, &self.installed) {
            let _ = writeln!(std::io::stdout(), "the normal wb-worker was not put back");
        }
    }
}

fn named(variable: &str) -> PathBuf {
    let value = std::env::var_os(variable);
    PathBuf::from(value.unwrap_or_else(|| panic!("{variable}")))
}

/// Puts `other` in the place of the installed worker until the value is dropped.
fn swap_worker(data: &Path, other: &Path) -> Swapped {
    let installed = named("WB_WORKER_BIN");
    let normal = data.join("wb-worker.normal");
    std::fs::copy(&installed, &normal).expect("a copy of the normal build");
    let swapped = Swapped { installed, normal };
    assert!(install(other, &swapped.installed), "install {other:?}");
    swapped
}

/// A script in the place of the worker is process 1 inside. What it asks of `prlimit64` for that
/// process is refused, and for itself it is not.
fn refuses_prlimit_of_process_1(sandbox: &Sandbox, data: &Path, target: &Path, address: &str) {
    let script = data.join("asks");
    let text = "#!/bin/sh\n\
                prlimit --core >&2; echo \"itself: $?\" >&2\n\
                prlimit --pid 1 --core >&2; echo \"process 1: $?\" >&2\n";
    std::fs::write(&script, text).expect("the script");
    let _swapped = swap_worker(data, &script);
    let cases: [(&[&str], i32, &str); 2] = [
        (&[], 0, "process 1: 1"),
        // Without the filter of the launcher the call passes, so the refusal above is its work.
        (&["--failpoint-no-launcher-filter"], 0, "process 1: 0"),
    ];
    check(sandbox, target, address, &cases);
    let (_, errors) = sandbox.self_check(target, address, &[]);
    assert!(errors.contains("itself: 0"), "{errors}");
}

/// The two faults that are switches of the worker: its self-check sees each of them.
fn sees_the_faults_of_the_worker(sandbox: &Sandbox, data: &Path, target: &Path, address: &str) {
    let _swapped = swap_worker(data, &named("WB_WORKER_TEST_BIN"));
    let cases: [(&[&str], i32, &str); 3] = [
        // The test build without a switch passes, so what follows is the switch.
        (&[], 0, ""),
        (&["--failpoint-worker-keep-dumpable"], 30, "dumpable"),
        (&["--failpoint-worker-no-filter"], 30, "own_filter"),
    ];
    check(sandbox, target, address, &cases);
}

/// Each case: the faults, the exit code and the name on stderr.
fn check(sandbox: &Sandbox, target: &Path, address: &str, cases: &[(&[&str], i32, &str)]) {
    let mut wrong = Vec::new();
    for (faults, expected, name) in cases {
        let (code, errors) = sandbox.self_check(target, address, faults);
        let _ = writeln!(
            std::io::stdout(),
            "self-check {faults:?}: {code:?} {errors}"
        );
        if code != Some(*expected) || !errors.contains(name) {
            wrong.push(format!(
                "{faults:?}: {code:?}, not {expected} {name}: {errors}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A run up to `Hello`: what the worker's mounts look like from outside.
fn look_at_a_run(sandbox: &Sandbox, read_only: &Path) {
    let (mut launcher, errors, worker) = running(sandbox.start(std::process::id(), &[]));
    let read = |file: &str| {
        std::fs::read_to_string(format!("/proc/{worker}/{file}"))
            .unwrap_or_else(|e| panic!("/proc/<worker>/{file}: {e}"))
    };
    let cmdline = read("cmdline");
    assert_eq!(cmdline, format!("wb-sandbox-worker\0run\0--id\0{ID}\0"));
    let status = read("status");
    let inside = status
        .lines()
        .find_map(|l| l.strip_prefix("NSpid:"))
        .and_then(|l| l.split_whitespace().last());
    assert_eq!(inside, Some("1"), "{status}");

    let interfaces = read("net/dev");
    let names: Vec<&str> = interfaces
        .lines()
        .filter_map(|l| l.split_once(':').map(|(name, _)| name.trim()))
        .collect();
    assert_eq!(names, ["lo"], "{interfaces}");

    let mounts = read("mountinfo");
    let _ = writeln!(std::io::stdout(), "mounts of the worker:\n{mounts}");
    // (mount point, options of the mount)
    let points: Vec<(&str, &str)> = mounts
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(' ').skip(4);
            Some((fields.next()?, fields.next()?))
        })
        .collect();
    let access = |point: &str| {
        let found = points.iter().rfind(|(p, _)| *p == point);
        let (_, options) = found.unwrap_or_else(|| panic!("{point} is not mounted"));
        options.split(',').next().expect("ro or rw")
    };
    let below = |name: &str| read_only.join(name).display().to_string();
    let read_only_points = [
        "/".to_owned(),
        "/usr".to_owned(),
        read_only.display().to_string(),
        below("open"),
        below("secret"),
        below("sub/key"),
        "/work/repo/secret".to_owned(),
        "/work/repo/sub/hidden".to_owned(),
        "/work/repo-agent-config".to_owned(),
        "/work/home/.agent/settings.json".to_owned(),
    ];
    for point in &read_only_points {
        assert_eq!(access(point), "ro", "{point}");
    }
    // The held folders are mounts of their own.
    for writable in [
        "/work",
        "/work/repo",
        "/work/repo/sub",
        "/work/home",
        "/work/home/.agent",
        "/tmp",
        "/proc",
    ] {
        assert_eq!(access(writable), "rw", "{writable}");
    }
    let second = below("sub/second");
    assert!(
        !points.iter().any(|(p, _)| *p == second),
        "{second} is shown"
    );
    for (point, _) in &points {
        let hidden = ["/home", "/run", "/sys", "/var", "/root"];
        let shows = hidden.iter().any(|h| Path::new(point).starts_with(h))
            // The programs are single files at their paths of the host, and the `readOnly` entry.
            && !point.ends_with("/wb-worker")
            && !Path::new(point).starts_with(read_only);
        assert!(!shows, "{point} of the host is visible");
    }

    // The daemon closes stdin before `Start`: the worker leaves with 20, and so does the launcher.
    drop(launcher.stdin.take());
    let status = end(&mut launcher);
    let errors = errors.join().expect("stderr");
    assert_eq!(status.code(), Some(20), "{errors}");
}

#[test]
#[ignore = "[L]: needs the installed daemon, worker and AppArmor file; scripts/sandbox-check.sh"]
fn launcher_starts_worker() {
    guard();
    let daemon = PathBuf::from(std::env::var_os("WB_DAEMON_BIN").expect("WB_DAEMON_BIN"));
    let base = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let data = base.join(format!("launcher-{}", std::process::id()));
    let read_only = base.join(format!("launcher-ro-{}", std::process::id()));
    let dir = data.join("work/attempt");
    for folder in ["repo/sub/hidden", "home", "tmp", "out", "run"] {
        std::fs::create_dir_all(dir.join(folder)).expect("the attempt directory");
    }
    std::fs::create_dir_all(read_only.join("sub")).expect("the readOnly folder");
    for file in [
        dir.join("repo/secret"),
        dir.join("repo/seen"),
        read_only.join("open"),
        read_only.join("secret"),
        read_only.join("sub/key"),
    ] {
        std::fs::write(file, "content").expect("a file");
    }
    std::os::unix::fs::symlink("open", read_only.join("link")).expect("a link");
    // A second name of a denied file, in another folder of the entry.
    std::fs::hard_link(read_only.join("secret"), read_only.join("sub/second"))
        .expect("a second name");

    let text = |p: &Path| p.display().to_string();
    let mut lists = vec!["--ro".to_owned(), text(&read_only)];
    for place in [
        "/work/repo/secret".to_owned(),
        "/work/repo/sub/hidden".to_owned(),
        text(&read_only.join("secret")),
        text(&read_only.join("sub/key")),
    ] {
        lists.extend(["--deny".to_owned(), place]);
    }
    lists.extend(["--home-file".to_owned(), ".agent/settings.json".to_owned()]);
    let sandbox = Sandbox { daemon, dir, lists };

    // A parent that is not ours: exit 71 with the name of the step.
    let mut refused = sandbox.start(1, &[]);
    let errors = said(refused.stderr.take().expect("stderr"));
    assert_eq!(end(&mut refused).code(), Some(71));
    let errors = errors.join().expect("stderr");
    assert!(
        errors.contains("wb-daemon: sandbox: parent errno 0"),
        "{errors}"
    );

    look_at_a_run(&sandbox, &read_only);

    // The whole self-check of the worker passes, and each fault of the launcher is seen by it.
    let target = data.join("probe");
    std::fs::write(&target, "outside").expect("the target");
    let listener = TcpListener::bind("127.0.0.1:0").expect("a listener");
    let address = listener.local_addr().expect("its address").to_string();
    let cases: [(&[&str], i32, &str); 7] = [
        (&[], 0, ""),
        (&["--failpoint-no-net-namespace"], 30, "blocked_address"),
        (&["--failpoint-writable-outside"], 30, "blocked_path"),
        (&["--failpoint-keep-capabilities"], 30, "capabilities"),
        (&["--failpoint-no-launcher-filter"], 30, "launcher_filter"),
        (&["--failpoint-drop-deny"], 30, "denied_place"),
        (&["--failpoint-landlock-abi-2"], 71, "landlock_too_old"),
    ];
    check(&sandbox, &target, &address, &cases);
    // Each scenario runs, so that one failure does not hide what the others show. The one that
    // asks most of the machine is the last.
    let many = base.join(format!("launcher-many-{}", std::process::id()));
    let scenarios: [(&str, &dyn Fn()); 6] = [
        ("signal", &|| ends_by_a_signal(&sandbox)),
        ("hard limits", &|| {
            keeps_a_hard_limit_of_its_parent(&sandbox)
        }),
        ("mount limit", &|| {
            stops_at_the_mount_limit(&sandbox, &many, &target, &address)
        }),
        ("prlimit64", &|| {
            refuses_prlimit_of_process_1(&sandbox, &data, &target, &address)
        }),
        ("worker faults", &|| {
            sees_the_faults_of_the_worker(&sandbox, &data, &target, &address)
        }),
        ("cgroup", &|| joins_its_cgroup(&sandbox)),
    ];
    let failed: Vec<&str> = scenarios
        .iter()
        .filter(|(_, run)| catch_unwind(AssertUnwindSafe(run)).is_err())
        .map(|(name, _)| *name)
        .collect();
    assert!(failed.is_empty(), "failed: {failed:?}");
    let _ = std::fs::remove_dir_all(&data);
    let _ = std::fs::remove_dir_all(&read_only);
}
