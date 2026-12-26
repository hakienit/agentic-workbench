//! The measurement that docs/specs/WB-010-tasks-c.md section 7 rests on (section 9, "Measured by the
//! first push"): what another process of the same user can read in `/proc` of a process that is not
//! dumpable. Two cases: a plain child, and process 1 of a new pid namespace, inside a new user
//! namespace as the launcher will make it, or through `sudo` without one if the machine refuses that.
//! What it prints is the result.
#![cfg(target_os = "linux")]

use std::io::{BufRead as _, BufReader, Read as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::process::{Child, Command, Stdio};

use rustix::process::{DumpableBehavior, dumpable_behavior, getgid, getuid, set_dumpable_behavior};

mod sandbox_guard;

const CHILD: &str = "WB_PROC_VISIBILITY_CHILD";
const READY: &str = "READY-FOR-READING ";
/// What the child is started with, and what its `cmdline` must show.
const ARGS: [&str; 5] = [
    "--exact",
    "proc_visibility",
    "--include-ignored",
    "--nocapture",
    "--test-threads=1",
];

/// A child that is not dumpable and waits to be looked at.
struct Target {
    process: Child,
    /// Its pid as this process sees it.
    pid: u32,
    /// Its pid as it sees itself.
    inside: u32,
    /// What `PR_GET_DUMPABLE` told it.
    dumpable: String,
}

#[test]
#[ignore = "[L]: a measurement, run by scripts/sandbox-check.sh on a hosted runner"]
fn proc_visibility() {
    if std::env::var_os(CHILD).is_some() {
        return child();
    }
    let uid = getuid().as_raw();
    println!("reader: uid {uid}, pid {}", std::process::id());
    let other = std::fs::read("/proc/1/stat").map(|s| s.len());
    println!("/proc/1/stat, a process of another user: {other:?}");
    let mut failed = Vec::new();

    let plain = start(&[]).expect("a plain child");
    look("plain", plain, uid, true, &mut failed);

    // `unshare` and `setpriv` are util-linux. The profile is tied to the path of the installed
    // daemon, so a test binary can get its permission only by borrowing it with `aa-exec`.
    let unshare = ["unshare", "--pid", "--fork", "--kill-child"];
    let user = ["--user", "--map-current-user", "--"];
    let borrow = ["aa-exec", "-p", "wb-daemon", "--"];
    let mut ways = vec![
        (
            "new user and pid namespaces, through aa-exec -p wb-daemon",
            [&borrow[..], &unshare[..], &user[..]].concat(),
            true,
        ),
        (
            "new user and pid namespaces, without aa-exec",
            [&unshare[..], &user[..]].concat(),
            true,
        ),
    ];
    let (reuid, regid) = (
        format!("--reuid={uid}"),
        format!("--regid={}", getgid().as_raw()),
    );
    // The guard of every test that uses `sudo`: the hosted job, or a Linux machine with the option (WB-012 3.4).
    // Variables can be set on a person's machine too, so the user is asked as well.
    let user = Command::new("id").arg("-un").output().expect("id");
    let hosted = sandbox_guard::guard_allows(
        |name| std::env::var(name).ok(),
        String::from_utf8_lossy(&user.stdout).trim(),
        "Linux",
        uid,
    );
    if hosted {
        let mut way = [&["sudo", "-n"], &unshare[..]].concat();
        way.extend(["--", "setpriv", &reuid, &regid, "--clear-groups", "--"]);
        ways.push(("new pid namespace only, through sudo", way, false));
    }
    // Every way is tried: which of them the machine allows is part of the answer.
    let mut in_user_namespace = false;
    for (name, way, new_user_namespace) in &ways {
        match start(way) {
            Ok(target) => {
                println!("== {name}: started");
                in_user_namespace |= new_user_namespace;
                look(name, target, uid, !new_user_namespace, &mut failed);
            }
            Err(why) => println!("== {name}: the machine does not allow it: {why}"),
        }
    }
    if !in_user_namespace {
        let what = "NOT MEASURED: process 1 of new user and pid namespaces";
        println!("{what}");
        failed.push(what.to_owned());
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

fn child() {
    set_dumpable_behavior(DumpableBehavior::NotDumpable).expect("PR_SET_DUMPABLE");
    // `/proc` is the one of the reader, so this is the pid outside, also in a new pid namespace.
    let outside = std::fs::read_link("/proc/self").expect("/proc/self");
    println!(
        "{READY}{} {} {:?}",
        outside.display(),
        std::process::id(),
        dumpable_behavior().expect("PR_GET_DUMPABLE"),
    );
    // Until the reader closes the pipe.
    let _ = std::io::stdin().read_line(&mut String::new());
}

/// Starts this test binary as the child, behind the programs of `way`, and waits until it is ready.
fn start(way: &[&str]) -> Result<Target, String> {
    let exe = std::env::current_exe().expect("this test binary");
    let mut words: Vec<&std::ffi::OsStr> = way.iter().map(|w| w.as_ref()).collect();
    let set = format!("{CHILD}=1");
    words.extend(["env".as_ref(), set.as_ref(), exe.as_os_str()]);
    words.extend(ARGS.iter().map(std::ffi::OsStr::new));
    let mut process = Command::new(words[0])
        .args(&words[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut lines = BufReader::new(process.stdout.take().expect("a pipe")).lines();
    for line in &mut lines {
        let line = line.map_err(|e| e.to_string())?;
        if let Some((_, said)) = line.split_once(READY) {
            println!("child says (pid outside, pid inside, dumpable): {said}");
            let mut said = said.split(' ');
            let mut number = || said.next().and_then(|n| n.parse().ok()).expect("a pid");
            let (pid, inside) = (number(), number());
            let dumpable = said.next().unwrap_or_default().to_owned();
            // Read on, so that the rest of its output finds an open pipe.
            std::thread::spawn(move || lines.for_each(drop));
            return Ok(Target {
                process,
                pid,
                inside,
                dumpable,
            });
        }
    }
    let mut why = String::new();
    let _ = process
        .stderr
        .take()
        .expect("a pipe")
        .read_to_string(&mut why);
    let status = process.wait().map_err(|e| e.to_string())?;
    Err(format!("{status}: {}", why.trim()))
}

/// Prints what can be read of the target, ends it and notes what section 7 needs and did not get.
/// `same_user_namespace`: then `environ` must be refused, which shows that the target is closed to
/// us; in a user namespace of our own we may hold the capability that opens it.
fn look(
    name: &str,
    mut target: Target,
    uid: u32,
    same_user_namespace: bool,
    failed: &mut Vec<String>,
) {
    let mut check = |ok: bool, what: &str| {
        if !ok {
            failed.push(format!("{name}: {what}"));
        }
    };
    let dir = format!("/proc/{}", target.pid);
    println!("== {name}: {dir}, pid inside {}", target.inside);
    check(target.dumpable == "NotDumpable", "the target is dumpable");
    let owner = std::fs::metadata(&dir).map(|m| m.uid());
    println!("owner of the folder: {owner:?}");
    for file in ["cmdline", "status", "stat", "environ"] {
        let owner = std::fs::metadata(format!("{dir}/{file}")).map(|m| m.uid());
        println!("owner of {file}: {owner:?}");
    }

    let exe = std::env::current_exe().expect("this test binary");
    let mut expected = Vec::new();
    for word in [exe.as_os_str()]
        .into_iter()
        .chain(ARGS.iter().map(std::ffi::OsStr::new))
    {
        expected.extend_from_slice(word.as_bytes());
        expected.push(0);
    }
    let cmdline = std::fs::read(format!("{dir}/cmdline"));
    match &cmdline {
        Ok(bytes) => println!(
            "cmdline: {} bytes, the arguments as given: {}",
            bytes.len(),
            *bytes == expected
        ),
        Err(e) => println!("cmdline: {e}"),
    }
    check(cmdline.is_ok_and(|c| c == expected), "cmdline");

    let status = std::fs::read_to_string(format!("{dir}/status"));
    if let Err(e) = &status {
        println!("status: {e}");
    }
    let status = status.unwrap_or_default();
    let line = |key: &str| {
        let found = status.lines().find_map(|l| l.strip_prefix(key));
        println!("status {key} {found:?}");
        found
            .unwrap_or_default()
            .split_whitespace()
            .filter_map(|n| n.parse().ok())
            .collect::<Vec<u32>>()
    };
    check(line("Uid:") == [uid; 4], "Uid in status");
    check(
        line("NSpid:").last() == Some(&target.inside),
        "NSpid in status",
    );

    let stat = std::fs::read_to_string(format!("{dir}/stat"));
    println!("stat: {:?}", stat.as_ref().map(|s| s.trim()));
    check(stat.is_ok(), "stat");

    let environ = std::fs::read(format!("{dir}/environ")).map(|e| e.len());
    println!("environ (bytes): {environ:?}");
    let link = std::fs::read_link(format!("{dir}/exe"));
    println!("exe: {link:?}");
    if same_user_namespace {
        check(
            environ.is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied),
            "environ was readable, so the target is not closed to the reader",
        );
    }

    drop(target.process.stdin.take());
    let ended = target.process.wait();
    check(ended.is_ok_and(|s| s.success()), "the child failed");
}
