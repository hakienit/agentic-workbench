//! WB-010 part C, task C-13: the consent of the node's owner, 10C-12 to 10C-15, against the real
//! `wb-daemon` of a `failpoints` build. The design is `docs/specs/WB-010-tasks-c.md` section 4.
//!
//! `grant` runs on a pseudo terminal of POSIX, called directly: the image of the Linux job has no
//! `python3`, and `script` takes other arguments there than on macOS. The control plane is the fake
//! one of `n_common`: no database. 10C-12 and 10C-15 skip the isolation, which keeps the consent
//! check (section 4) and lets every profile reach it.
//!
//! ```text
//! cargo build -p wb-server -p wb-daemon --features failpoints --target-dir target/wb-acceptance
//! cargo build -p wb-worker -p wb-fake-agent --target-dir target/wb-acceptance
//! cargo test -p wb-acceptance --test d_consent
//! ```

mod a_common;
mod b_common;
mod n_common;
#[path = "support/node.rs"]
mod node;
mod support;

use std::ffi::{CStr, OsStr, c_char, c_int};
use std::fs::{File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::fd::{FromRawFd as _, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use n_common::{FakePlane, text_of};
use node::*;
use serde_json::{Value, json};
use support::feed::*;
use tokio::io::AsyncWriteExt as _;
use wb_domain::policy::RepoAgentConfig;
use wb_domain::values::IsolationProfile;
use wb_proto::pb;
use wb_proto::pb::platform_event::Payload;

// ---- `grant` on a pseudo terminal ----

unsafe extern "C" {
    fn posix_openpt(flags: c_int) -> c_int;
    fn grantpt(fd: c_int) -> c_int;
    fn unlockpt(fd: c_int) -> c_int;
    fn ptsname(fd: c_int) -> *const c_char;
}

const O_RDWR: c_int = 2;
const O_NOCTTY: c_int = if cfg!(target_os = "linux") {
    0o400
} else {
    0x20000
};

/// A new pseudo terminal: the master and the slave.
fn pseudo_terminal() -> (File, File) {
    // `ptsname` answers in one buffer of the process, and the tests run side by side.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: the four calls of POSIX on a descriptor that is owned here from its first line, and
    // the name is copied out while the lock is held.
    let (master, name) = unsafe {
        let fd = posix_openpt(O_RDWR | O_NOCTTY);
        assert!(fd >= 0, "posix_openpt: {}", std::io::Error::last_os_error());
        let master = File::from(OwnedFd::from_raw_fd(fd));
        assert_eq!((grantpt(fd), unlockpt(fd)), (0, 0), "a pseudo terminal");
        let name = ptsname(fd);
        assert!(!name.is_null(), "ptsname");
        let name = OsStr::from_bytes(CStr::from_ptr(name).to_bytes()).to_owned();
        (master, name)
    };
    let slave = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(O_NOCTTY)
        .open(&name)
        .expect("the slave of the pseudo terminal");
    // The copy is close-on-exec, the descriptor of `posix_openpt` is not.
    (master.try_clone().expect("a second handle"), slave)
}

struct Said {
    code: Option<i32>,
    /// What the terminal showed, with `\r\n` as `\n`.
    tty: String,
    err: String,
}

/// Which of stdin and stdout are the terminal; the other one is a pipe.
#[derive(Clone, Copy, Debug, PartialEq)]
enum At {
    Both,
    Stdin,
    Stdout,
}

/// `grant` for a folder, with `answer` typed ahead: a command that asks reads it, and one that
/// should not ask but does gets it too.
async fn at_terminal(node: &Node, at: At, project: &str, path: &Path, answer: &str) -> Said {
    const END: &[u8] = b"<end of the command>";
    let (mut master, mut slave) = pseudo_terminal();
    let tty = || Stdio::from(slave.try_clone().expect("a second handle"));
    let pipe_or = |is_tty: bool| if is_tty { tty() } else { Stdio::piped() };
    let mut command = tokio::process::Command::new(&node.d.program);
    command
        .args(words(node, project, Some(path)))
        .env_clear()
        .env("HOME", node.root().join("home"))
        .current_dir(node.root())
        .stdin(pipe_or(at != At::Stdout))
        .stdout(pipe_or(at != At::Stdin))
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // The slave stays open here, so the master has no end of its own (and the two systems would
    // report it differently): the mark that is written after the command is the end.
    let mut screen = master.try_clone().expect("a second handle");
    let reader = std::thread::spawn(move || {
        let (mut all, mut part) = (Vec::new(), [0; 4096]);
        while !all.ends_with(END) {
            let n = screen.read(&mut part).expect("the terminal");
            assert!(n > 0, "the terminal ended");
            all.extend_from_slice(&part[..n]);
        }
        all.truncate(all.len() - END.len());
        String::from_utf8_lossy(&all).replace("\r\n", "\n")
    });
    let line = format!("{answer}\n");
    if at != At::Stdout {
        master.write_all(line.as_bytes()).expect("type");
    }
    let mut child = command.spawn().expect("cannot run wb-daemon");
    if let Some(mut pipe) = child.stdin.take() {
        // The command may end before it reads.
        let _ = pipe.write_all(line.as_bytes()).await;
    }
    let out = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output())
        .await
        .expect("grant did not end in time")
        .expect("wait for wb-daemon");
    slave.write_all(END).expect("the end mark");
    Said {
        code: out.status.code(),
        tty: reader.join().expect("the reader of the terminal"),
        err: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

async fn granted_by_owner(node: &Node, project: &str, path: &Path) {
    let said = at_terminal(node, At::Both, project, path, "yes").await;
    assert_eq!(said.code, Some(0), "grant: {} {}", said.tty, said.err);
}

/// The words of `grant` for a folder; without one, of `grant --revoke`.
fn words(node: &Node, project: &str, path: Option<&Path>) -> Vec<String> {
    let data = node.data().display().to_string();
    let mut words = vec!["grant", "--project", project, "--data-dir", &data];
    let folder = path.map(|p| p.display().to_string());
    match &folder {
        Some(folder) => words.extend(["--path", folder]),
        None => words.push("--revoke"),
    }
    words.into_iter().map(str::to_owned).collect()
}

// ---- helpers ----

/// A node without any consent.
async fn ungranted(head: &str) -> Node {
    let agent = beside_the_daemon("wb-fake-agent");
    Node::enrolled(head, &agent, "repo", None).await
}

fn grants_file(node: &Node) -> PathBuf {
    node.data().join("grants.toml")
}

/// Path, mode and bytes of a file.
type Content = (PathBuf, u32, Vec<u8>);

/// Every name below the data directory, and every file with its mode and content.
fn data_of(node: &Node) -> (Vec<PathBuf>, Vec<Content>) {
    let files = regular_files(&node.data())
        .into_iter()
        .map(|(path, content)| {
            let mode = std::fs::metadata(&path).expect("a file").permissions();
            (path, mode.mode(), content)
        })
        .collect();
    (tree(&node.data()), files)
}

const STARTED: &str = "a worker started";

/// Offers the execution and waits for the first of the two answers.
async fn answer(node: &mut Node, d: &Dispatch) -> String {
    node.dispatch(d);
    node.until("TASK_REJECTED or WORKER_STARTED", SOON, |data| {
        daemon_events(data, &d.execution)
            .into_iter()
            .find_map(|e| match e.payload {
                Some(Payload::TaskRejected(p)) => Some(p.reason),
                Some(Payload::WorkerStarted(_)) => Some(STARTED.to_owned()),
                _ => None,
            })
    })
    .await
}

/// The value of `consent/projects` in the newest `Hello` or `CapabilityReport`, each of which
/// replaces the whole set; `None`: the key is left out. No report names a path of the test.
fn reported(plane: &FakePlane, root: &Path) -> Option<Value> {
    use pb::daemon_message::Body;
    let newest = plane
        .received()
        .into_iter()
        .rev()
        .find_map(|message| match message.body {
            Some(Body::Hello(hello)) => Some(hello.capabilities),
            Some(Body::CapabilityReport(report)) => Some(report.capabilities),
            _ => None,
        })
        .expect("a report");
    assert!(newest.iter().any(|c| c.key == "host/os"), "{newest:?}");
    let root = root.to_str().expect("UTF-8");
    assert!(!format!("{newest:?}").contains(root), "a path: {newest:?}");
    let mut found = newest.iter().filter(|c| c.key == "consent/projects");
    let value = found
        .next()
        .map(|c| serde_json::to_value(&c.value).expect("JSON"));
    assert_eq!(found.next(), None, "the key twice: {newest:?}");
    value
}

/// Waits for a newest report with this value. A minute is the bound of section 4; no signal is sent.
async fn reports(node: &mut Node, plane: &FakePlane, want: Option<Value>) {
    let root = node.root().canonicalize().expect("the root");
    let what = format!("a report with consent/projects = {want:?}");
    node.until(&what, Duration::from_secs(60), |_| {
        (reported(plane, &root) == want).then_some(())
    })
    .await;
}

// ---- the criteria ----

#[tokio::test]
async fn t10c12_a_snapshot_that_opens_a_blocked_path_is_refused_although_a_grant_covers_it() {
    // The consent covers the whole file system (written by the test: `grant` would refuse it). So
    // the check against the grant passes for every path, and only the blocked list can refuse.
    let agent = beside_the_daemon("wb-fake-agent");
    let mut node = Node::enrolled("max_workers = 4\n", &agent, "repo", Some("/")).await;
    let root = node.root().canonicalize().expect("the root");
    let home = root.join("home");
    let data = node.data().canonicalize().expect("the data directory");
    let xdg = root.join("xdg");
    for folder in [
        ".ssh/repo",
        ".aws",
        ".config/gcloud",
        ".kube",
        ".docker",
        "Library/Keychains",
        // The control: a name that only begins like a blocked one.
        ".sshx",
    ] {
        std::fs::create_dir_all(home.join(folder)).expect("mkdir");
    }
    std::fs::create_dir(&xdg).expect("mkdir");
    std::fs::write(home.join(".ssh/key"), "not a key\n").expect("write");
    symlink(home.join(".ssh"), home.join("to-ssh")).expect("symlink");
    node.start(&[("XDG_RUNTIME_DIR", xdg.to_str().expect("UTF-8"))]);

    let offer = |node: &Node, read_only: &Path| {
        let mut d = node.command(dump());
        assert_eq!(d.snapshot.isolation, IsolationProfile::Process);
        d.snapshot.filesystem.read_only = vec![read_only.display().to_string()];
        d
    };
    let mut cases: Vec<PathBuf> = [
        ".ssh",
        ".ssh/key",
        ".aws",
        ".config/gcloud",
        ".kube",
        ".docker",
        "Library/Keychains",
        "to-ssh",
    ]
    .map(|name| home.join(name))
    .to_vec();
    // The data directory, a folder below it, and a folder that holds it and `~/.ssh`.
    cases.extend([data.clone(), data.join("identity"), home.clone(), root, xdg]);
    cases.extend(
        [
            "/run/user",
            "/var/run/docker.sock",
            "/run/podman/podman.sock",
        ]
        .map(PathBuf::from),
    );
    for path in cases {
        let d = offer(&node, &path);
        let got = answer(&mut node, &d).await;
        assert_eq!(got, "consent_missing", "readOnly {}", path.display());
        assert_eq!(daemon_events(&node.data(), &d.execution).len(), 1);
    }
    // The repository of the command too.
    let mut d = node.command(dump());
    d.repo = home.join(".ssh/repo");
    let got = answer(&mut node, &d).await;
    assert_eq!(got, "consent_missing", "a repository below ~/.ssh");

    // Every profile (section 4, check 1). The skip of the isolation lets `container` pass step 5,
    // so admission is reached. This project has no grant: that profile needs none, and only the
    // blocked list can refuse.
    let contained = |node: &Node, read_only: &Path| {
        let mut d = offer(node, read_only);
        d.snapshot.isolation = IsolationProfile::Container;
        // The fixture says `allow`, which only `process` may.
        d.snapshot.filesystem.repo_agent_config = RepoAgentConfig::Ignore;
        d.project = id();
        d
    };
    let d = contained(&node, &home.join(".ssh"));
    assert_eq!(answer(&mut node, &d).await, "consent_missing", "container");
    assert_eq!(lines_of(&node.data(), "spawned"), 0);

    // Control: the same node, grant and command with a path beside the list start a worker.
    let d = offer(&node, &home.join(".sshx"));
    assert_eq!(answer(&mut node, &d).await, STARTED);
    node.closed(&d).await;
    let d = contained(&node, &home.join(".sshx"));
    assert_eq!(answer(&mut node, &d).await, STARTED, "container");
    node.closed(&d).await;
    assert_eq!(lines_of(&node.data(), "spawned"), 2);
}

#[tokio::test]
async fn t10c13_grant_without_a_terminal_refuses_and_writes_nothing() {
    let node = ungranted("").await;
    let repo = node.repo();
    let project = node.project.clone();
    // Once without a consent file, once with the one of another project.
    let other = id();
    for existing in [false, true] {
        if existing {
            grant(&node.data(), &other, &repo);
        }
        let before = data_of(&node);
        assert_eq!(grants_file(&node).exists(), existing);
        let refused = |code: Option<i32>, err: &str, how: &str| {
            assert_eq!(code, Some(2), "{how}: {err}");
            assert!(err.contains("needs a terminal"), "{how}: {err}");
            assert_eq!(data_of(&node), before, "{how}: something was written");
        };
        // Both are pipes, with `yes` on stdin.
        let args = words(&node, &project, Some(&repo));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = node.d.exec(&args, Some("yes\n")).await;
        let err = String::from_utf8_lossy(&out.stderr);
        refused(out.status.code(), &err, "two pipes");
        // Only one of the two is a terminal.
        for at in [At::Stdin, At::Stdout] {
            let said = at_terminal(&node, at, &project, &repo, "yes").await;
            refused(said.code, &said.err, &format!("only {at:?} is a terminal"));
        }
    }

    // Control: the same words with both on the terminal write the consent, so the refusals above
    // are those of the missing terminal.
    granted_by_owner(&node, &project, &repo).await;
    let text = std::fs::read_to_string(grants_file(&node)).expect("grants.toml");
    assert!(text.contains(&format!("[project.{project}]")), "{text}");
}

#[tokio::test]
async fn t10c14_yes_at_a_terminal_writes_project_and_real_path_and_the_daemon_reports_it() {
    let mut node = ungranted("").await;
    let plane = node.plane.take().expect("the fake control plane");
    let project = node.project.clone();
    let repo = node.repo().canonicalize().expect("the repository");
    // The owner names the folder through a link.
    let link = node.root().join("link");
    symlink(&repo, &link).expect("symlink");
    // No feed and no test switch: the report is the normal work of the daemon.
    node.run = Some(node.d.run(&[("PATH", "/usr/bin:/bin")]));
    node.until("Hello", SOON, |_| {
        (!plane.received().is_empty()).then_some(())
    })
    .await;
    assert_eq!(reported(&plane, &node.root()), None, "no grant yet");

    // Control: any other answer writes nothing.
    let refused = id();
    for word in ["", "y", "YES", "yes please", "no"] {
        let said = at_terminal(&node, At::Both, &refused, &link, word).await;
        assert_eq!(said.code, Some(1), "{word:?}: {} {}", said.tty, said.err);
        assert!(!grants_file(&node).exists(), "{word:?} was taken as yes");
    }
    let said = at_terminal(&node, At::Both, &project, &link, "yes").await;
    assert_eq!(said.code, Some(0), "{} {}", said.tty, said.err);
    let real = repo.to_str().expect("UTF-8");
    // What the owner is shown before the question.
    for shown in [&project, real, ".env"] {
        assert!(said.tty.contains(shown), "{shown} is not in: {}", said.tty);
    }
    let file = grants_file(&node);
    let meta = std::fs::symlink_metadata(&file).expect("grants.toml");
    assert!(meta.is_file());
    assert_eq!(meta.permissions().mode() & 0o7777, 0o600);
    let text = std::fs::read_to_string(&file).expect("grants.toml");
    for line in [format!("[project.{project}]"), format!("path = \"{real}\"")] {
        assert!(text.lines().any(|l| l == line), "no line {line}: {text}");
    }
    assert!(!text.contains(link.to_str().expect("UTF-8")), "{text}");

    reports(&mut node, &plane, Some(json!([project]))).await;

    // A second grant: both ids, sorted. No refused one is among them.
    let other = id();
    granted_by_owner(&node, &other, &repo).await;
    let mut both = [project.clone(), other.clone()];
    both.sort_unstable();
    reports(&mut node, &plane, Some(json!(both))).await;

    // A revoked project leaves the report; without a grant the key is left out.
    for (revoked, left) in [(&project, Some(json!([other]))), (&other, None)] {
        let args = words(&node, revoked, None);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = node.d.exec(&args, None).await;
        assert_eq!(out.status.code(), Some(0), "revoke: {}", text_of(&out));
        reports(&mut node, &plane, left).await;
    }
}

#[tokio::test]
async fn t10c15_after_a_revocation_a_new_process_execution_is_refused() {
    let mut node = ungranted("max_workers = 4\n").await;
    let repo = node.repo();
    let (project, other) = (node.project.clone(), id());
    granted_by_owner(&node, &project, &repo).await;
    granted_by_owner(&node, &other, &repo).await;
    node.start(&[]);

    // Control: with the consent the execution starts, and it keeps running.
    let running = node.command(hang());
    assert_eq!(running.snapshot.isolation, IsolationProfile::Process);
    assert_eq!(answer(&mut node, &running).await, STARTED);
    let worker = node.started(&running).await;

    // No terminal, no restart and no signal.
    let args = words(&node, &project, None);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = node.d.exec(&args, None).await;
    assert_eq!(out.status.code(), Some(0), "revoke: {}", text_of(&out));

    let next = node.command(dump());
    assert_eq!(answer(&mut node, &next).await, "consent_missing");
    assert_eq!(daemon_events(&node.data(), &next.execution).len(), 1);
    assert_eq!(lines_of(&node.data(), "spawned"), 1);
    // The running one goes on.
    assert!(alive(worker.pid), "the revocation stopped a running worker");

    // Control: the other project keeps its consent, so the refusal is the revocation and not a
    // file that is no longer understood.
    let mut kept = node.command(dump());
    kept.project = other;
    assert_eq!(answer(&mut node, &kept).await, STARTED);
    node.closed(&kept).await;
}
