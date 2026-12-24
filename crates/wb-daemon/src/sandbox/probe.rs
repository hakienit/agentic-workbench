//! The probe of the `process` profile (tasks section 1.5): the launcher with an empty workspace and
//! one denied file, and a worker in `--self-check` that tries what a run would be denied.

use std::io::{self, Read, Write as _};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

use uuid::Uuid;
use wb_proto::Message as _;
use wb_proto::pb;

use super::{Faults, Launch, SETUP_FAILED, failed_step};

const TIME_LIMIT: Duration = Duration::from_secs(10);
/// The version of the IPC frames (04 section 4).
const IPC_VERSION: u32 = 1;
/// What the worker writes before the failed item.
const WORKER_LINE: &str = "wb-worker: ";

/// The probe passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Proven {
    /// For the value of the capability.
    pub landlock_abi: u32,
}

/// The probe did not pass. Neither field holds a path.
#[derive(Debug, PartialEq, Eq)]
pub struct Refused {
    /// A word of the list of `status`.
    pub reason: &'static str,
    /// The step of the launcher or the item of the worker; empty if there is none.
    pub item: String,
}

fn refused(reason: &'static str) -> Refused {
    Refused {
        reason,
        item: String::new(),
    }
}

/// What the end of the launcher says.
fn judge(code: Option<i32>, stderr: &str) -> Result<(), Refused> {
    let setup = i32::from(SETUP_FAILED);
    match code {
        Some(0) => Ok(()),
        Some(code) if code == setup => {
            let (step, errno) = failed_step(stderr).unwrap_or(("unknown", 0));
            let reason = match step {
                "namespaces" | "setgroups" | "uid_map" | "gid_map" => "user_namespaces_refused",
                "landlock_abi" => "landlock_unavailable",
                "landlock_too_old" => "landlock_too_old",
                "seccomp" => "seccomp_unavailable",
                // The service has a hard core limit of 0 (`LimitCORE=0`).
                "core_limit" => "core_limit_refused",
                _ => "sandbox_setup_failed",
            };
            Err(Refused {
                reason,
                item: format!("{step} errno {errno}"),
            })
        }
        Some(30) => {
            let line = stderr
                .lines()
                .rev()
                .find_map(|l| l.strip_prefix(WORKER_LINE));
            Err(Refused {
                reason: "self_check_failed",
                item: line.map(name_of).unwrap_or_default(),
            })
        }
        Some(31) => Err(refused("probe_protocol")),
        _ => Err(refused("probe_failed")),
    }
}

/// The fixed name in the worker's line, without what says where it comes from.
fn name_of(line: &str) -> String {
    let name = line.strip_prefix("sandbox self-check: ").unwrap_or(line);
    name.chars().take(200).collect()
}

/// The empty workspace and the target file, removed again when dropped.
struct Made {
    dir: PathBuf,
    target: PathBuf,
}

impl Made {
    /// `<data>/work/probe-<id>` with `repo/denied`, and a file beside `work/` that the sandbox must
    /// not be able to write.
    fn new(data: &Path, id: &str) -> io::Result<Made> {
        let made = Made {
            dir: data.join("work").join(format!("probe-{id}")),
            target: data.join(format!("probe-{id}")),
        };
        for folder in ["repo", "home", "tmp", "out", "run"] {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(made.dir.join(folder))?;
        }
        std::fs::write(made.dir.join("repo/denied"), "denied")?;
        // Written from outside, so that a refusal inside says something.
        std::fs::write(&made.target, "outside")?;
        Ok(made)
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = std::fs::remove_file(&self.target);
    }
}

/// Removes what a probe that did not end left behind: `work/probe-<id>` and `probe-<id>` below
/// `data`. For the start of the daemon, before any probe. What cannot be removed stops nothing
/// else; the first such error is returned at the end.
pub fn remove_probe_leftovers(data: &Path) -> io::Result<()> {
    let mut first = Ok(());
    for folder in [data.join("work"), data.to_owned()] {
        let entries = match std::fs::read_dir(folder) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            entries => entries?,
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let id = name.to_str().and_then(|n| n.strip_prefix("probe-"));
            // Only names that `Made` gives.
            if !id.is_some_and(|id| Uuid::parse_str(id).is_ok()) {
                continue;
            }
            let removed = entry.file_type().and_then(|kind| {
                if kind.is_dir() {
                    std::fs::remove_dir_all(entry.path())
                } else {
                    std::fs::remove_file(entry.path())
                }
            });
            first = first.and(removed);
        }
    }
    first
}

/// The one frame of the probe: everything that is not named here stays empty.
fn start_frame(id: &str, target: &str, address: &str) -> Vec<u8> {
    let start = pb::IpcStart {
        ipc_version: IPC_VERSION,
        worker_id: id.to_owned(),
        sandbox_check_paths: vec![target.to_owned()],
        sandbox_check_address: address.to_owned(),
        ..Default::default()
    };
    let body = pb::WorkerIpc {
        frame: Some(pb::worker_ipc::Frame::Start(start)),
    }
    .encode_to_vec();
    // A few hundred bytes.
    let mut frame = (body.len() as u32).to_be_bytes().to_vec();
    frame.extend(body);
    frame
}

/// `None`: the time limit passed. A child that has not ended by itself is killed and collected,
/// also when it cannot be asked.
fn wait(child: &mut std::process::Child, limit: Duration) -> io::Result<Option<ExitStatus>> {
    let deadline = Instant::now() + limit;
    let ended = loop {
        match child.try_wait() {
            Ok(None) if Instant::now() <= deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            other => break other,
        }
    };
    if !matches!(ended, Ok(Some(_))) {
        let _ = child.kill();
        child.wait()?;
    }
    ended
}

/// Runs the launcher and returns what it ended with and its stderr.
fn attempt(
    launch: &Launch,
    daemon: &Path,
    frame: &[u8],
) -> io::Result<(Option<ExitStatus>, String)> {
    // This thread spawns and waits: the parent-death signal is tied to it.
    let mut child = launch.command(daemon).stdout(Stdio::null()).spawn()?;
    let stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(mut from) = stderr {
            let _ = from.by_ref().take(64 * 1024).read_to_end(&mut text);
            let _ = io::copy(&mut from, &mut io::sink());
        }
        String::from_utf8_lossy(&text).into_owned()
    });
    if let Some(mut stdin) = child.stdin.take() {
        // A launcher that already failed has closed the pipe; its exit code says why.
        let _ = stdin.write_all(frame);
    }
    let status = wait(&mut child, TIME_LIMIT)?;
    let text = reader.join().unwrap_or_default();
    Ok((status, text))
}

/// Blocks for at most 10 s. `daemon`: the resolved path of our own program. `agent`: as for
/// [`Launch::agent`].
pub fn probe(
    daemon: &Path,
    data: &Path,
    agent: Option<(String, PathBuf)>,
    faults: Faults,
) -> Result<Proven, Refused> {
    let cannot = |_: io::Error| refused("probe_failed");
    // Without this the search for a worker could find nothing and call it gone (section 7).
    if cfg!(target_os = "linux") && std::fs::read("/proc/1/stat").is_err() {
        return Err(refused("other_processes_hidden"));
    }
    let id = Uuid::now_v7().to_string();
    let made = Made::new(data, &id).map_err(cannot)?;
    // The address is proven from outside too.
    let listener = TcpListener::bind("127.0.0.1:0").map_err(cannot)?;
    let address = listener.local_addr().map_err(cannot)?;
    TcpStream::connect_timeout(&address, Duration::from_secs(1)).map_err(cannot)?;
    let target = made
        .target
        .to_str()
        .ok_or_else(|| refused("probe_failed"))?;

    let launch = Launch {
        id: id.clone(),
        parent: std::process::id(),
        dir: made.dir.clone(),
        agent,
        denied: vec!["/work/repo/denied".into()],
        max_file_bytes: 1024 * 1024,
        self_check: true,
        faults,
        ..Launch::default()
    };
    let frame = start_frame(&id, target, &address.to_string());
    let (status, stderr) = attempt(&launch, daemon, &frame).map_err(cannot)?;
    let Some(status) = status else {
        return Err(refused("probe_timeout"));
    };
    judge(status.code(), &stderr)?;
    landlock_abi().map(|landlock_abi| Proven { landlock_abi })
}

#[cfg(target_os = "linux")]
fn landlock_abi() -> Result<u32, Refused> {
    super::sys::landlock_abi().map_err(|_| refused("landlock_unavailable"))
}

#[cfg(not(target_os = "linux"))]
fn landlock_abi() -> Result<u32, Refused> {
    Err(refused("probe_failed"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exit_0_passes_and_each_failure_has_its_word() {
        assert_eq!(judge(Some(0), "anything"), Ok(()));
        for (step, reason) in [
            ("namespaces", "user_namespaces_refused"),
            ("uid_map", "user_namespaces_refused"),
            ("landlock_abi", "landlock_unavailable"),
            ("landlock_too_old", "landlock_too_old"),
            ("seccomp", "seccomp_unavailable"),
            ("core_limit", "core_limit_refused"),
            ("mount_usr", "sandbox_setup_failed"),
        ] {
            let got =
                judge(Some(71), &format!("wb-daemon: sandbox: {step} errno 1\n")).unwrap_err();
            assert_eq!((got.reason, got.item), (reason, format!("{step} errno 1")));
        }
        let line = "noise\nwb-worker: sandbox self-check: denied_place\n";
        let got = judge(Some(30), line).unwrap_err();
        assert_eq!(
            (got.reason, got.item.as_str()),
            ("self_check_failed", "denied_place")
        );
        for (code, reason) in [
            (Some(31), "probe_protocol"),
            (Some(2), "probe_failed"),
            (None, "probe_failed"),
        ] {
            assert_eq!(judge(code, "").unwrap_err().reason, reason, "{code:?}");
        }
    }

    #[test]
    fn the_frame_holds_the_four_fields_and_nothing_else() {
        let frame = start_frame("an id", "/data/probe", "127.0.0.1:9");
        let length = u32::from_be_bytes(frame[..4].try_into().unwrap()) as usize;
        assert_eq!(length, frame.len() - 4);
        let decoded = pb::WorkerIpc::decode(&frame[4..]).unwrap();
        let Some(pb::worker_ipc::Frame::Start(start)) = decoded.frame else {
            panic!("no Start");
        };
        let expected = pb::IpcStart {
            ipc_version: 1,
            worker_id: "an id".into(),
            sandbox_check_paths: vec!["/data/probe".into()],
            sandbox_check_address: "127.0.0.1:9".into(),
            ..Default::default()
        };
        assert!(start == expected);
    }

    #[test]
    fn a_probe_that_cannot_start_leaves_nothing_behind() {
        let data = std::env::temp_dir().join(format!("wb-probe-test-{}", Uuid::now_v7()));
        let got = probe(Path::new("/no/such/daemon"), &data, None, Faults::default());
        assert_eq!(got.unwrap_err().reason, "probe_failed");
        assert_eq!(std::fs::read_dir(&data).unwrap().count(), 1, "work/ only");
        assert_eq!(std::fs::read_dir(data.join("work")).unwrap().count(), 0);
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn what_a_dead_probe_left_is_removed_and_nothing_else() {
        let data = std::env::temp_dir().join(format!("wb-probe-test-{}", Uuid::now_v7()));
        remove_probe_leftovers(&data).expect("no data directory yet");
        std::mem::forget(Made::new(&data, &Uuid::now_v7().to_string()).unwrap());
        std::fs::write(data.join("probe-notes"), "kept").unwrap();
        std::fs::create_dir_all(data.join("work").join(Uuid::now_v7().to_string())).unwrap();
        remove_probe_leftovers(&data).unwrap();
        let mut left: Vec<_> = std::fs::read_dir(&data)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        left.sort();
        assert_eq!(left, ["probe-notes", "work"]);
        assert_eq!(std::fs::read_dir(data.join("work")).unwrap().count(), 1);
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn a_leftover_that_cannot_be_removed_does_not_keep_the_others() {
        use std::os::unix::fs::PermissionsExt;
        let data = std::env::temp_dir().join(format!("wb-probe-test-{}", Uuid::now_v7()));
        let made = Made::new(&data, &Uuid::now_v7().to_string()).unwrap();
        let (dir, target) = (made.dir.clone(), made.target.clone());
        std::mem::forget(made);
        // `work/` is looked at first, so without going on the file beside it would stay.
        let locked = dir.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("file"), "").unwrap();
        let mode = |mode| std::fs::set_permissions(&locked, PermissionsExt::from_mode(mode));
        mode(0o500).unwrap();

        let got = remove_probe_leftovers(&data);

        mode(0o700).unwrap();
        assert_eq!(got.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert!(!target.exists(), "the file is removed");
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn a_child_that_does_not_end_is_killed() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let got = wait(&mut child, Duration::from_millis(50)).unwrap();
        assert!(got.is_none());
        assert!(child.try_wait().unwrap().is_some());
    }
}
