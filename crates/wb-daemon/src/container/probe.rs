//! The probe of the `container` profile (docs/specs/WB-010-tasks-d.md 1.5): for one image, three
//! containers with the options of a run and an empty workspace.

use std::io::{self, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use uuid::Uuid;
use wb_domain::adapter::AdapterHealth;
use wb_domain::values::AgentFrameworkId;
use wb_proto::Message as _;
use wb_proto::pb;

use super::engine::{self, Engine, TIME_LIMIT};
use super::launcher::{self, End, Pipes};
use super::options::{Asked, home_file};
use super::{Name, Proven, Runtime, Socket, attach, remove_with};
use crate::config::ImageId;

/// For each of the three containers.
const LIMIT: Duration = TIME_LIMIT;
/// What a container of the probe may print that is kept.
const OUTPUT_MAX: usize = 64 * 1024;
/// The limits of the probe. They are read back from the cgroup.
const MEMORY: u64 = 512 << 20;
const PIDS: u64 = 224;
const CPUS: u64 = 1;
/// Above the 4 KiB of the mask: a runtime that copied it into the mask cannot start.
const COPY_BAIT: usize = 8 * 1024;
const IPC_VERSION: u32 = 1;
/// The line of `--version` of a worker of this build.
const WORKER_VERSION: &str = concat!("wb-worker ", env!("CARGO_PKG_VERSION"));
const SELF_CHECK_LINE: &str = "wb-worker: sandbox self-check: ";

/// The word for `status` of an item of the worker's self-check. A closed list: the text comes from
/// the image.
macro_rules! items {
    ($($item:literal)*) => {
        fn item_word(item: &str) -> &'static str {
            match item {
                $($item => concat!("self_check_", $item),)*
                _ => "self_check_failed",
            }
        }
    };
}
items!(
    "blocked_address" "blocked_address_target" "blocked_path" "blocked_path_target"
    "capabilities" "cgroup_limits" "closed_place" "core_limit_refused" "denied_entry"
    "denied_list" "denied_place" "descriptors" "dumpable" "file_limit" "home_file_mount"
    "home_folder_mount" "interfaces" "launcher_filter" "mask_mount" "memory_events" "mounts"
    "no_adapter" "no_new_privs" "own_filter" "parent_death_signal" "pid_one" "proc"
    "refused_calls" "runtime_filter" "runtime_masks" "seccomp" "tmp_not_writable"
);

/// Keeps the first [`OUTPUT_MAX`] bytes and takes all: the stream must be read to its end.
#[derive(Default)]
struct Bounded(Vec<u8>);

impl Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let room = OUTPUT_MAX.saturating_sub(self.0.len());
        self.0.extend_from_slice(&bytes[..bytes.len().min(room)]);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The empty workspace and the file outside of it, removed again when dropped. The names are those
/// of `sandbox::probe`, so that the start of the daemon removes what a dead probe left.
struct Made {
    dir: PathBuf,
    target: PathBuf,
}

impl Made {
    fn new(data: &Path, worker: Uuid) -> io::Result<Made> {
        let made = Made {
            dir: data.join("work").join(format!("probe-{worker}")),
            target: data.join(format!("probe-{worker}")),
        };
        made.fill()?;
        // Written from outside: inside it must not be there to write.
        std::fs::write(&made.target, "outside")?;
        Ok(made)
    }

    /// So the runtime makes nothing.
    fn fill(&self) -> io::Result<()> {
        for folder in ["repo", "repo-agent-config", "home", "tmp", "out"] {
            folders(&self.dir.join(folder))?;
        }
        std::fs::write(
            self.dir.join("repo-agent-config/probe"),
            vec![b'x'; COPY_BAIT],
        )
    }

    /// A container ran the image with the workspace writable: what it left is thrown away, so that
    /// the daemon makes nothing through a link of the image. Removing follows no link.
    fn renew(&self) -> io::Result<()> {
        std::fs::remove_dir_all(&self.dir)?;
        self.fill()
    }

    /// An empty file at each place of `readOnlyHomeFiles`. The names are checked by the caller.
    fn home_files(&self, names: &[PathBuf]) -> io::Result<()> {
        for name in names {
            let file = self.dir.join("home").join(name);
            if let Some(parent) = file.parent() {
                folders(parent)?;
            }
            std::fs::write(file, "")?;
        }
        Ok(())
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = std::fs::remove_file(&self.target);
    }
}

fn folders(path: &Path) -> io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

/// The one frame of the self-check, as `sandbox::probe` sends it.
fn start_frame(worker: Uuid, target: &str, address: &str) -> Vec<u8> {
    let start = pb::IpcStart {
        ipc_version: IPC_VERSION,
        worker_id: worker.to_string(),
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

/// The limits that hold in the cgroup, from the line of the self-check, against what was asked.
fn limits_hold(stdout: &[u8], asked: &Asked) -> Result<(), &'static str> {
    let line: Value = serde_json::from_slice(stdout.trim_ascii()).map_err(|_| "probe_protocol")?;
    let number = |key: &str| line[key].as_str()?.parse::<u64>().ok();
    // Quota and period: their quotient is the number of processors.
    let cpu = line["cpuMax"].as_str().and_then(|text| {
        let (quota, period) = text.split_once(' ')?;
        Some((quota.parse::<u64>().ok()?, period.parse::<u64>().ok()?))
    });
    let holds = number("memoryMax") == Some(asked.memory)
        && number("memorySwapMax") == Some(0)
        && number("pidsMax") == Some(asked.pids)
        && cpu.is_some_and(|(quota, period)| {
            period > 0 && Some(quota) == period.checked_mul(asked.cpus)
        });
    holds.then_some(()).ok_or("limit_not_set")
}

/// The adapter of the image, from the output of `--capabilities`.
fn health_of(stdout: &[u8], adapter: &AgentFrameworkId) -> Result<AdapterHealth, &'static str> {
    let printed: Value = serde_json::from_slice(stdout).map_err(|_| "probe_protocol")?;
    printed["adapters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|one| serde_json::from_value::<AdapterHealth>(one.clone()).ok())
        .find(|health| health.framework_id == *adapter)
        .ok_or("no_adapter")
}

struct Probing<'a, E: Engine> {
    engine: &'a E,
    socket: &'a dyn Fn(&str) -> io::Result<UnixStream>,
    /// Everything but the arguments and the home files.
    asked: Asked,
}

impl<E: Engine> Probing<'_, E> {
    /// One container, gone again at the end. Gives its code, stdout and stderr.
    fn container(
        &self,
        args: &[&str],
        home_files: &[PathBuf],
        stdin: Vec<u8>,
    ) -> Result<(i32, Vec<u8>, Vec<u8>), &'static str> {
        let asked = Asked {
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            home_files: home_files.to_vec(),
            ..self.asked.clone()
        };
        let (mut stdout, mut stderr) = (Bounded::default(), Bounded::default());
        let pipes = Pipes {
            stdin: Box::new(io::Cursor::new(stdin)),
            stdout: &mut stdout,
            stderr: &mut stderr,
        };
        let end = launcher::run(self.engine, &asked, self.socket, pipes, Some(LIMIT), &|| ());
        // Gone before the next one, which has the same name.
        let name = Name::of(asked.worker);
        let removed = remove_with(self.engine, asked.node, &name.0, TIME_LIMIT);
        let code = match end {
            End::Failed(step) => return Err(step),
            End::TimedOut => return Err("probe_timeout"),
            End::Lost => return Err("probe_failed"),
            End::Exited(code) => code,
        };
        removed.map_err(|_| "probe_failed")?;
        Ok((code, stdout.0, stderr.0))
    }

    /// The three containers of one image.
    fn image(
        &self,
        adapter: &AgentFrameworkId,
        made: &Made,
    ) -> Result<AdapterHealth, &'static str> {
        let (code, stdout, _) = self.container(&["--version"], &[], Vec::new())?;
        if code != 0 {
            return Err("probe_failed");
        }
        if stdout.trim_ascii() != WORKER_VERSION.as_bytes() {
            return Err("version_differs");
        }
        // Before the self-check: it names the files of the home folder.
        let (code, stdout, _) = self.container(&["--capabilities"], &[], Vec::new())?;
        if code != 0 {
            return Err("probe_failed");
        }
        let health = health_of(&stdout, adapter)?;
        let home_files: Vec<PathBuf> = health
            .read_only_home_files
            .iter()
            .map(PathBuf::from)
            .collect();
        // Before anything is made from a name that nobody has checked.
        if !home_files.iter().all(|name| home_file(name)) {
            return Err("home_file_name");
        }
        // Also the number of them.
        let asked = Asked {
            home_files: home_files.clone(),
            ..self.asked.clone()
        };
        asked.binds()?;
        made.renew()
            .and_then(|()| made.home_files(&home_files))
            .map_err(|_| "probe_failed")?;

        // The address is proven from outside too.
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|_| "probe_failed")?;
        let address = listener.local_addr().map_err(|_| "probe_failed")?;
        TcpStream::connect_timeout(&address, Duration::from_secs(1)).map_err(|_| "probe_failed")?;
        let target = made.target.to_str().ok_or("probe_failed")?;
        let worker = self.asked.worker;
        let frame = start_frame(worker, target, &address.to_string());
        let args = ["--self-check", "--container", "--id", &worker.to_string()];
        let (code, stdout, stderr) = self.container(&args, &home_files, frame)?;
        match code {
            0 => limits_hold(&stdout, &self.asked)?,
            30 => {
                let stderr = String::from_utf8_lossy(&stderr);
                let item = stderr
                    .lines()
                    .rev()
                    .find_map(|line| line.strip_prefix(SELF_CHECK_LINE));
                return Err(item_word(item.unwrap_or_default()));
            }
            31 => return Err("probe_protocol"),
            _ => return Err("probe_failed"),
        }
        Ok(health)
    }
}

/// `asked`: the options with any runtime and workspace; both are set here.
fn probe_with(
    engine: &impl Engine,
    socket: &dyn Fn(&str) -> io::Result<UnixStream>,
    accept_rootful: bool,
    mut asked: Asked,
    data: &Path,
) -> Result<Proven, &'static str> {
    let found = engine::identify(engine, accept_rootful)?;
    if !found.seccomp {
        return Err("seccomp_not_named");
    }
    let made = Made::new(data, asked.worker).map_err(|_| "probe_failed")?;
    let adapter = asked.adapter.clone();
    asked.runtime = found.runtime;
    asked.cpus = CPUS.min(found.cpus);
    asked.workspace = made.dir.clone();
    let probing = Probing {
        engine,
        socket,
        asked,
    };
    let health = probing.image(&adapter, &made)?;
    Ok(Proven {
        runtime: found.runtime,
        version: found.version,
        rootless: found.rootless,
        health,
    })
}

pub(super) fn probe(
    config: &Socket,
    image: &ImageId,
    adapter: &AgentFrameworkId,
    node: Uuid,
    boot: Uuid,
    worker: Uuid,
    data: &Path,
) -> Result<Proven, &'static str> {
    // First, for its own words: without a socket there is nothing to ask.
    crate::config::socket(config)?;
    let engine = engine::connect(config).map_err(|_| "probe_failed")?;
    let socket = |id: &str| {
        let path = crate::config::socket(config).map_err(io::Error::other)?;
        attach::attach(&path, id)
    };
    let asked = Asked {
        runtime: Runtime::Podman,
        image: image.clone(),
        args: Vec::new(),
        uid: rustix::process::getuid().as_raw(),
        gid: rustix::process::getgid().as_raw(),
        workspace: PathBuf::new(),
        home_files: Vec::new(),
        adapter: adapter.clone(),
        memory: MEMORY,
        pids: PIDS,
        cpus: CPUS,
        node,
        boot,
        worker,
        execution: worker,
    };
    probe_with(&engine, &socket, config.accept_rootful, asked, data)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::io::Read as _;

    use serde_json::json;

    use super::super::attach::tests::frame;
    use super::super::inspect::tests::from_body;
    use super::super::options::tests::asked;
    use super::*;

    /// A runtime with the worker of an image in it.
    #[derive(Clone)]
    struct Image {
        version: &'static str,
        home_file: &'static str,
        check: (i32, &'static str, &'static str),
        /// `--capabilities` leaves `home/.claude` as a link to this folder.
        link: Option<PathBuf>,
    }

    const LIMITS: &str =
        r#"{"memoryMax":"536870912","memorySwapMax":"0","pidsMax":"224","cpuMax":"100000 100000"}"#;

    fn good() -> Image {
        Image {
            version: WORKER_VERSION,
            home_file: ".claude/settings.json",
            check: (0, LIMITS, ""),
            link: None,
        }
    }

    struct Fake {
        image: Image,
        /// The body of the container that is there, and whether it was started.
        there: RefCell<Option<(Value, bool)>>,
        /// The first argument of each created container.
        ran: RefCell<Vec<String>>,
    }

    impl Fake {
        fn new(image: Image) -> Fake {
            Fake {
                image,
                there: RefCell::new(None),
                ran: RefCell::new(Vec::new()),
            }
        }

        fn output(&self) -> (i32, Vec<u8>) {
            let there = self.there.borrow();
            let args = &there.as_ref().unwrap().0["Cmd"];
            let line = |kind, text: &str| frame(kind, format!("{text}\n").as_bytes());
            match args[0].as_str().unwrap() {
                "--version" => (0, line(1, self.image.version)),
                "--capabilities" => {
                    let health = json!({"adapters": [{
                        "frameworkId": "claude-code", "implementation": "acp",
                        "status": "unavailable", "protocol": "p", "credentialModes": [],
                        "capabilities": [], "checkedAt": "2026-12-24T00:00:00.000000Z",
                        "repoConfigPaths": [], "readOnlyHomeFiles": [self.image.home_file],
                    }]});
                    (0, line(1, &health.to_string()))
                }
                _ => {
                    let (code, out, err) = self.image.check;
                    let mut frames = line(1, out);
                    frames.extend(line(2, err));
                    (code, frames)
                }
            }
        }

        fn socket(&self) -> io::Result<UnixStream> {
            let (ours, mut theirs) = UnixStream::pair()?;
            theirs.write_all(&self.output().1)?;
            theirs.shutdown(std::net::Shutdown::Write)?;
            // Takes the input, as a runtime does.
            std::thread::spawn(move || io::copy(&mut theirs, &mut io::sink()));
            Ok(ours)
        }
    }

    impl Engine for Fake {
        fn version(&self) -> io::Result<Value> {
            Ok(json!({"Version": "4.9.3", "Components": [{"Name": "Podman Engine"}]}))
        }
        fn info(&self) -> io::Result<Value> {
            Ok(json!({"NCPU": 4, "SecurityOptions":
                      ["name=rootless", "name=seccomp,profile=default"]}))
        }
        fn images(&self) -> io::Result<Option<Vec<String>>> {
            Ok(Some(vec![format!("sha256:{}", "a".repeat(64))]))
        }
        fn create(&self, _: &str, body: &Value) -> io::Result<Value> {
            assert!(self.there.borrow().is_none(), "the one before is gone");
            self.ran
                .borrow_mut()
                .push(body["Cmd"][0].as_str().unwrap().to_owned());
            if let (Some(to), "--capabilities") =
                (&self.image.link, body["Cmd"][0].as_str().unwrap())
            {
                let workspace = body["HostConfig"]["Mounts"][0]["Source"].as_str().unwrap();
                std::os::unix::fs::symlink(to, Path::new(workspace).join("home/.claude")).unwrap();
            }
            *self.there.borrow_mut() = Some((body.clone(), false));
            Ok(json!({"Id": "c".repeat(64), "Warnings": []}))
        }
        fn inspect(&self, _: &str) -> io::Result<Option<Value>> {
            let there = self.there.borrow().clone();
            Ok(there.map(|(body, started)| {
                let mut doc = from_body(Runtime::Podman, &body);
                doc["Id"] = json!("c".repeat(64));
                if started {
                    let code = self.output().0;
                    doc["State"] = json!({"Status": "exited", "ExitCode": code});
                }
                doc
            }))
        }
        fn start(&self, _: &str) -> io::Result<()> {
            self.there.borrow_mut().as_mut().unwrap().1 = true;
            Ok(())
        }
        fn kill(&self, _: &str) -> io::Result<()> {
            unreachable!()
        }
        fn remove(&self, _: &str) -> io::Result<()> {
            *self.there.borrow_mut() = None;
            Ok(())
        }
        fn list(&self, _: &str) -> io::Result<Vec<Value>> {
            unreachable!()
        }
    }

    fn probed(image: Image) -> (Result<Proven, &'static str>, Vec<String>) {
        let data = std::env::temp_dir().join(format!("wb-probe-test-{}", Uuid::now_v7()));
        let fake = Fake::new(image);
        let mut asked = asked(Runtime::Docker);
        (asked.memory, asked.pids, asked.cpus) = (MEMORY, PIDS, CPUS);
        let got = probe_with(&fake, &|_| fake.socket(), false, asked, &data);
        assert!(fake.there.borrow().is_none(), "no container stays");
        for left in [data.join("work"), data.clone()] {
            let names: Vec<_> = std::fs::read_dir(&left)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .filter(|name| name.to_string_lossy().starts_with("probe-"))
                .collect();
            assert!(names.is_empty(), "{names:?}");
        }
        std::fs::remove_dir_all(&data).unwrap();
        (got, fake.ran.into_inner())
    }

    #[test]
    fn three_containers_prove_an_image() {
        let (got, ran) = probed(good());
        let got = got.unwrap();
        assert_eq!(ran, ["--version", "--capabilities", "--self-check"]);
        assert_eq!((got.runtime, got.rootless), (Runtime::Podman, true));
        assert_eq!(got.health.read_only_home_files, [".claude/settings.json"]);
    }

    #[test]
    fn nothing_is_made_through_a_link_that_the_image_left() {
        let outside = std::env::temp_dir().join(format!("wb-probe-outside-{}", Uuid::now_v7()));
        std::fs::create_dir(&outside).unwrap();
        let (got, _) = probed(Image {
            link: Some(outside.clone()),
            ..good()
        });
        got.unwrap();
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        std::fs::remove_dir(outside).unwrap();
    }

    #[test]
    fn each_refusal_of_an_image_has_its_word() {
        let cases = [
            (
                Image {
                    version: "wb-worker 0.0.0",
                    ..good()
                },
                "version_differs",
                1,
            ),
            (
                Image {
                    home_file: "../outside",
                    ..good()
                },
                "home_file_name",
                2,
            ),
            (
                Image {
                    check: (30, "", "noise\nwb-worker: sandbox self-check: own_filter"),
                    ..good()
                },
                "self_check_own_filter",
                3,
            ),
            (
                Image {
                    check: (30, "", "wb-worker: sandbox self-check: /etc/x"),
                    ..good()
                },
                "self_check_failed",
                3,
            ),
            (
                Image {
                    check: (31, "", ""),
                    ..good()
                },
                "probe_protocol",
                3,
            ),
            (
                Image {
                    check: (0, "", ""),
                    ..good()
                },
                "probe_protocol",
                3,
            ),
        ];
        for (image, word, containers) in cases {
            let (got, ran) = probed(image);
            assert_eq!(got.unwrap_err(), word);
            assert_eq!(ran.len(), containers, "{word}");
        }
    }

    #[test]
    fn a_limit_that_does_not_hold_is_found() {
        let mut asked = asked(Runtime::Podman);
        (asked.memory, asked.pids, asked.cpus) = (MEMORY, PIDS, CPUS);
        limits_hold(LIMITS.as_bytes(), &asked).unwrap();
        for (from, to) in [
            ("536870912", "max"),
            ("\"0\"", "\"max\""),
            ("224", "2048"),
            ("100000 100000", "max 100000"),
            ("100000 100000", "200000 100000"),
            ("100000 100000", "0 0"),
            ("cpuMax", "other"),
        ] {
            let line = LIMITS.replacen(from, to, 1);
            assert_eq!(
                limits_hold(line.as_bytes(), &asked),
                Err("limit_not_set"),
                "{line}"
            );
        }
    }

    #[test]
    fn output_is_read_to_its_end_and_kept_only_to_a_bound() {
        let mut bounded = Bounded::default();
        io::copy(&mut io::repeat(1).take(3 * OUTPUT_MAX as u64), &mut bounded).unwrap();
        assert_eq!(bounded.0.len(), OUTPUT_MAX);
    }
}
