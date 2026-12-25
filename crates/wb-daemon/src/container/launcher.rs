//! The launcher mode (docs/specs/WB-010-tasks-d.md 1.2): one process for one container. It creates
//! it, compares it with what was asked, starts it, carries its three streams and ends with its
//! code. It never removes it: the daemon does.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use uuid::Uuid;
use wb_domain::values::AgentFrameworkId;

use super::engine::{self, Engine, Found, TIME_LIMIT};
use super::options::{Asked, Bind};
use super::{Launch, MODE, Name, Socket, State, attach, inspect, until};
use crate::config::ImageId;
use crate::sandbox;

/// Processes of the worker itself beside `maxProcesses`, and the kernel's highest limit, as in
/// `limits.rs` (C 6).
const OWN_PIDS: u64 = 160;
const PIDS_MAX: u64 = 4_194_304;

/// The container ended with a code of ours, which our worker never does.
const CONTAINER_OURS: u8 = 70;
/// The connection was lost before the end of the container was known.
const LOST: u8 = 72;

/// How long the state may take to say that the container ended, after its streams did.
const END_WAIT: Duration = if cfg!(test) {
    Duration::from_millis(300)
} else {
    TIME_LIMIT
};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum End {
    /// Nothing ran, or the start failed: the fixed name of the step.
    Failed(&'static str),
    Lost,
    /// Only with a time limit, which the probe has.
    TimedOut,
    Exited(i32),
}

/// The three streams of one container.
pub(super) struct Pipes<'a> {
    pub stdin: Box<dyn Read + Send>,
    pub stdout: &'a mut dyn Write,
    pub stderr: &'a mut dyn Write,
}

/// Is every source of a bind there, of the right kind (the read-only ones are files) and no link?
/// Docker refuses a missing source, podman makes a folder.
fn sources_are_there(binds: &[Bind]) -> bool {
    binds.iter().all(|bind| {
        std::fs::symlink_metadata(&bind.source).is_ok_and(|meta| match bind.read_only {
            true => meta.is_file(),
            false => meta.is_dir(),
        })
    })
}

/// Steps 2 to 5. `socket` attaches to a container by its id; `started` runs once it runs.
pub(super) fn run(
    engine: &impl Engine,
    asked: &Asked,
    socket: &dyn Fn(&str) -> io::Result<UnixStream>,
    pipes: Pipes<'_>,
    limit: Option<Duration>,
    started: &dyn Fn(),
) -> End {
    let prepared = prepare(engine, asked, socket);
    let (id, stream, mut to, watched) = match prepared {
        Ok(prepared) => prepared,
        Err(step) => return End::Failed(step),
    };
    started();
    let mut stdin = pipes.stdin;
    // Left behind if nothing closes the input: the process ends.
    std::thread::spawn(move || {
        let _ = io::copy(&mut stdin, &mut to);
        let _ = to.shutdown(Shutdown::Write);
    });
    let (done, waits) = mpsc::channel::<()>();
    let watch = limit.map(|limit| {
        std::thread::spawn(move || {
            let late = waits.recv_timeout(limit) == Err(RecvTimeoutError::Timeout);
            if late {
                let _ = watched.shutdown(Shutdown::Both);
            }
            late
        })
    });
    // ponytail: known limit, no poll: a connection that outlives its container runs to wall clock.
    let pumped = attach::pump(&stream, pipes.stdout, pipes.stderr);
    drop(done);
    if watch.is_some_and(|watch| watch.join().unwrap_or(true)) {
        return End::TimedOut;
    }
    if pumped.is_err() {
        return End::Lost;
    }
    // The streams ended: with the container, or with the connection. The state says which.
    match until(engine, asked.node, &id, END_WAIT, |s| s != State::Running) {
        Ok(State::Ended { code, .. }) => End::Exited(code),
        _ => End::Lost,
    }
}

type Prepared = (String, UnixStream, UnixStream, UnixStream);

/// Steps 2 to 4: the container is created, compared, attached and started. `Err`: the step.
fn prepare(
    engine: &impl Engine,
    asked: &Asked,
    socket: &dyn Fn(&str) -> io::Result<UnixStream>,
) -> Result<Prepared, &'static str> {
    let body = asked.body()?;
    if !sources_are_there(&asked.binds()?) {
        return Err("bind_source");
    }
    // By the list, not by the code of an error, which differs between the runtimes. It only gives
    // this refusal its word: a list that cannot be read changes nothing.
    if let Some(ids) = engine.images().map_err(|_| "create_call")?
        && !engine::is_listed(&ids, asked.image.as_str())
    {
        return Err("image_missing");
    }
    let created = engine
        .create(&Name::of(asked.worker).0, &body)
        .map_err(|_| "create_call")?;
    if !created["Warnings"].as_array().is_some_and(Vec::is_empty) {
        return Err("create_warning");
    }
    let id = inspect::container_id(created.get("Id"))
        .ok_or("create_answer")?
        .to_owned();
    let doc = engine.inspect(&id).ok().flatten().ok_or("inspect_call")?;
    inspect::compare(asked, &doc)?;
    // Attached before the start, so that nothing is lost.
    let stream = socket(&id).map_err(|_| "attach")?;
    let (to, watched) = match (stream.try_clone(), stream.try_clone()) {
        (Ok(to), Ok(watched)) => (to, watched),
        _ => return Err("attach"),
    };
    engine.start(&id).map_err(|_| "start_call")?;
    Ok((id, stream, to, watched))
}

/// The exit code of the mode for the one of the container, and the signal to end by if the code
/// stands for one (C 1.2).
fn ending(code: i32) -> (u8, Option<i32>) {
    match u8::try_from(code) {
        Ok(sandbox::SETUP_FAILED | LOST) => (CONTAINER_OURS, None),
        // SIGSTOP, SIGTSTP, SIGTTIN and SIGTTOU of Linux would stop this process, not end it, and
        // the code is whatever the image ran says.
        Ok(code @ 147..=150) => (code, None),
        Ok(code @ 129..) => (code, Some(i32::from(code) - 128)),
        Ok(code) => (code, None),
        Err(_) => (LOST, None),
    }
}

/// The options of the launch for the runtime that was found.
fn asked_for(launch: &Launch, found: &Found, uid: u32, gid: u32) -> Asked {
    let limits = &launch.limits;
    Asked {
        runtime: found.runtime,
        image: launch.image.clone(),
        args: vec!["run".into(), "--id".into(), launch.worker.to_string()],
        uid,
        gid,
        workspace: launch.attempt_dir.clone(),
        home_files: launch.home_files.clone(),
        adapter: launch.adapter.clone(),
        memory: limits.memory_mb.saturating_mul(1 << 20),
        pids: limits.max_processes.saturating_add(OWN_PIDS).min(PIDS_MAX),
        cpus: limits.cpu_cores.min(found.cpus),
        node: launch.node,
        boot: launch.boot,
        worker: launch.worker,
        execution: launch.execution,
    }
}

/// Step 1: the daemon that started this process is its parent, and its death ends it.
fn tied_to(parent: u32) -> bool {
    #[cfg(target_os = "linux")]
    if rustix::process::set_parent_process_death_signal(Some(rustix::process::Signal::KILL))
        .is_err()
    {
        return false;
    }
    // After the signal: a parent that died before it is found here.
    rustix::process::getppid().map(|p| p.as_raw_pid().unsigned_abs()) == Some(parent)
}

/// From here a panic is a lost connection, not a failed setup: the container runs.
fn panics_are_lost() {
    std::panic::set_hook(Box::new(|info| {
        let at = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_default();
        let _ = writeln!(io::stderr(), "wb-daemon: internal error at {at}");
        std::process::exit(i32::from(LOST));
    }));
}

fn enter(launch: &Launch) -> End {
    if !tied_to(launch.parent) {
        return End::Failed("parent");
    }
    let Ok(engine) = engine::connect(&launch.runtime) else {
        return End::Failed("no_client");
    };
    let found = match engine::identify(&engine, launch.runtime.accept_rootful) {
        Ok(found) => found,
        Err(word) => return End::Failed(word),
    };
    let uid = rustix::process::getuid().as_raw();
    let gid = rustix::process::getgid().as_raw();
    let socket = |id: &str| {
        let path = crate::config::socket(&launch.runtime).map_err(io::Error::other)?;
        attach::attach(&path, id)
    };
    let pipes = Pipes {
        stdin: Box::new(io::stdin()),
        stdout: &mut io::stdout(),
        stderr: &mut io::stderr(),
    };
    run(
        &engine,
        &asked_for(launch, &found, uid, gid),
        &socket,
        pipes,
        None,
        &panics_are_lost,
    )
}

/// The mode: `args` are those after [`MODE`].
pub(super) fn launch(args: &[OsString]) -> ExitCode {
    let end = match Launch::parse(args) {
        Some(launch) => enter(&launch),
        None => End::Failed("arguments"),
    };
    match end {
        End::Failed(step) => {
            let line = sandbox::failure_line(step, 0);
            let _ = writeln!(io::stderr(), "{line}");
            ExitCode::from(sandbox::SETUP_FAILED)
        }
        End::Lost | End::TimedOut => ExitCode::from(LOST),
        End::Exited(code) => {
            let (code, signal) = ending(code);
            #[cfg(target_os = "linux")]
            if let Some(signal) = signal {
                sandbox::die_by(signal);
            }
            #[cfg(not(target_os = "linux"))]
            let _ = signal;
            ExitCode::from(code)
        }
    }
}

impl Launch {
    /// The launcher mode of `daemon`. It gets no environment, so no `DOCKER_HOST`.
    pub fn command(&self, daemon: &Path) -> Command {
        let mut command = Command::new(daemon);
        command.arg(MODE).env_clear().args(self.arguments());
        command
    }

    fn arguments(&self) -> Vec<OsString> {
        let text = |flag: &str, value: String| [flag.into(), OsString::from(value)];
        let mut args: Vec<OsString> = [
            text("--worker", self.worker.to_string()),
            text("--execution", self.execution.to_string()),
            text("--node", self.node.to_string()),
            text("--boot", self.boot.to_string()),
            text("--parent", self.parent.to_string()),
            text("--accept-rootful", self.runtime.accept_rootful.to_string()),
            text("--image", self.image.as_str().to_owned()),
            text("--adapter", self.adapter.as_str().to_owned()),
            // Numbers only.
            text(
                "--limits",
                serde_json::to_string(&self.limits).unwrap_or_default(),
            ),
            ["--socket".into(), self.runtime.path.clone().into()],
            ["--dir".into(), self.attempt_dir.clone().into()],
        ]
        .into_iter()
        .flatten()
        .collect();
        for file in &self.home_files {
            args.extend(["--home-file".into(), file.clone().into()]);
        }
        args
    }

    /// What [`Launch::arguments`] writes, in that order, and nothing else.
    fn parse(args: &[OsString]) -> Option<Launch> {
        let mut pairs = args.chunks(2);
        let mut value = |flag: &str| match pairs.next()? {
            [name, value] if name == flag => Some(value),
            _ => None,
        };
        let id = |value: &OsString| {
            let text = value.to_str()?;
            Uuid::parse_str(text)
                .ok()
                .filter(|id| id.to_string() == text)
        };
        let worker = id(value("--worker")?)?;
        let execution = id(value("--execution")?)?;
        let node = id(value("--node")?)?;
        let boot = id(value("--boot")?)?;
        let parent = value("--parent")?.to_str()?.parse().ok()?;
        let accept_rootful = value("--accept-rootful")?.to_str()?.parse().ok()?;
        let image = ImageId::parse(value("--image")?.to_str()?)?;
        let adapter = AgentFrameworkId::parse(value("--adapter")?.to_str()?).ok()?;
        let limits = serde_json::from_str(value("--limits")?.to_str()?).ok()?;
        let path = PathBuf::from(value("--socket")?);
        let attempt_dir = PathBuf::from(value("--dir")?);
        let mut home_files = Vec::new();
        for pair in pairs {
            match pair {
                [flag, file] if flag == "--home-file" => home_files.push(PathBuf::from(file)),
                _ => return None,
            }
        }
        Some(Launch {
            worker,
            execution,
            node,
            boot,
            parent,
            runtime: Socket {
                path,
                accept_rootful,
            },
            image,
            attempt_dir,
            adapter,
            limits,
            home_files,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use serde_json::{Value, json};
    use wb_domain::policy::Limits;

    use super::super::Runtime;
    use super::super::attach::tests::frame;
    use super::super::inspect::tests::shown;
    use super::super::options::tests::asked;
    use super::*;

    fn launch_of(limits: Limits) -> Launch {
        Launch {
            worker: Uuid::from_u128(3),
            execution: Uuid::from_u128(4),
            node: Uuid::from_u128(1),
            boot: Uuid::from_u128(2),
            parent: 42,
            runtime: Socket {
                path: "/run/user/1000/podman.sock".into(),
                accept_rootful: false,
            },
            image: ImageId::parse(&format!("sha256:{}", "a".repeat(64))).unwrap(),
            attempt_dir: "/data/work/x".into(),
            adapter: AgentFrameworkId::parse("claude-code").unwrap(),
            limits,
            home_files: vec![".claude/settings.json".into(), "b".into()],
        }
    }

    fn limits(memory_mb: u64, max_processes: u64, cpu_cores: u64) -> Limits {
        Limits {
            wall_clock_seconds: 1,
            tool_call_timeout_seconds: 1,
            memory_mb,
            max_processes,
            cpu_cores,
            max_file_bytes: 1,
            max_event_bytes: 1,
            max_events: 1,
            max_artifact_bytes: 1,
            max_policy_denials: 1,
        }
    }

    #[test]
    fn the_arguments_come_back_and_nothing_else_is_taken() {
        let launch = launch_of(limits(512, 64, 2));
        let args = launch.arguments();
        let back = Launch::parse(&args).unwrap();
        assert_eq!(back.arguments(), args);
        assert_eq!(back.limits, launch.limits);
        assert_eq!(back.runtime, launch.runtime);
        assert_eq!(back.home_files, launch.home_files);
        let command = launch.command(Path::new("/usr/bin/wb-daemon"));
        assert_eq!(command.get_args().next().unwrap(), MODE);
        assert!(command.get_envs().next().is_none());

        for at in 0..args.len() - 4 {
            let mut broken = args.clone();
            broken.remove(at);
            assert!(Launch::parse(&broken).is_none(), "without argument {at}");
        }
        for more in [&["--more", "x"][..], &["--home-file"]] {
            let mut broken = args.clone();
            broken.extend(more.iter().map(OsString::from));
            assert!(Launch::parse(&broken).is_none(), "{more:?}");
        }
    }

    #[test]
    fn the_limits_of_the_task_and_no_more_processors_than_there_are() {
        let found = Found {
            runtime: Runtime::Docker,
            version: "28".into(),
            rootless: false,
            cpus: 4,
            seccomp: true,
        };
        for (cpu_cores, cpus) in [(2, 2), (4, 4), (64, 4)] {
            let asked = asked_for(&launch_of(limits(512, 64, cpu_cores)), &found, 7, 8);
            assert_eq!(asked.cpus, cpus);
            assert_eq!((asked.memory, asked.pids), (512 << 20, 224));
            assert_eq!(asked.args, ["run", "--id", &asked.worker.to_string()]);
        }
        let most = asked_for(&launch_of(limits(u64::MAX, u64::MAX, 1)), &found, 7, 8);
        assert_eq!((most.memory, most.pids), (u64::MAX, PIDS_MAX));
    }

    #[test]
    fn the_exit_code_of_the_mode() {
        for (code, mode, signal) in [
            (0, 0, None),
            (20, 20, None),
            (30, 30, None),
            (71, 70, None),
            (72, 70, None),
            (128, 128, None),
            (137, 137, Some(9)),
            (143, 143, Some(15)),
            (146, 146, Some(18)),
            (147, 147, None),
            (150, 150, None),
            (151, 151, Some(23)),
            (256, 72, None),
            (-1, 72, None),
        ] {
            assert_eq!(ending(code), (mode, signal), "{code}");
        }
    }

    #[test]
    fn every_source_of_a_bind_is_there_as_what_it_should_be() {
        let dir = std::env::temp_dir().join(format!("wb-bind-test-{}", Uuid::now_v7()));
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        std::fs::write(dir.join("file"), "").unwrap();
        std::os::unix::fs::symlink(dir.join("folder"), dir.join("link")).unwrap();
        let bind = |name: &str, read_only| Bind {
            source: dir.join(name).to_str().unwrap().to_owned(),
            target: "/work".into(),
            read_only,
        };
        assert!(sources_are_there(&[
            bind("folder", false),
            bind("file", true)
        ]));
        for (name, read_only) in [
            ("none", false),
            ("link", false),
            ("file", false),
            ("folder", true),
        ] {
            assert!(!sources_are_there(&[bind(name, read_only)]), "{name}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// One container: what each call answers, and what was called.
    struct Fake {
        asked: Asked,
        calls: RefCell<Vec<&'static str>>,
        warnings: Value,
        shown: Value,
        fails: &'static str,
        /// The state after the start.
        after: Value,
    }

    impl Fake {
        fn new(asked: Asked) -> Fake {
            let shown = shown(&asked);
            Fake {
                asked,
                calls: RefCell::new(Vec::new()),
                warnings: json!([]),
                shown,
                fails: "",
                after: json!({"Status": "exited", "ExitCode": 0}),
            }
        }

        fn call(&self, name: &'static str) -> io::Result<()> {
            self.calls.borrow_mut().push(name);
            match self.fails == name {
                true => Err(io::Error::other("refused")),
                false => Ok(()),
            }
        }
    }

    impl Engine for Fake {
        fn version(&self) -> io::Result<Value> {
            unreachable!()
        }
        fn info(&self) -> io::Result<Value> {
            unreachable!()
        }
        fn images(&self) -> io::Result<Option<Vec<String>>> {
            self.call("image")?;
            let mut ids = vec![format!("sha256:{}", "0".repeat(64))];
            if self.fails != "no image" {
                ids.push(self.asked.image.as_str().to_owned());
            }
            Ok((self.fails != "list unreadable").then_some(ids))
        }
        fn create(&self, name: &str, body: &Value) -> io::Result<Value> {
            assert_eq!(name, format!("wb-{}", self.asked.worker));
            assert_eq!(*body, self.asked.body().unwrap());
            self.call("create")?;
            Ok(json!({"Id": "c".repeat(64), "Warnings": self.warnings}))
        }
        fn inspect(&self, _: &str) -> io::Result<Option<Value>> {
            self.call("inspect")?;
            let mut doc = self.shown.clone();
            doc["Id"] = json!("c".repeat(64));
            if self.calls.borrow().contains(&"start") {
                doc["State"] = self.after.clone();
            }
            Ok(Some(doc))
        }
        fn start(&self, _: &str) -> io::Result<()> {
            self.call("start")
        }
        fn kill(&self, _: &str) -> io::Result<()> {
            unreachable!("the launcher mode never kills")
        }
        fn remove(&self, _: &str) -> io::Result<()> {
            unreachable!("the launcher mode never removes")
        }
        fn list(&self, _: &str) -> io::Result<Vec<Value>> {
            unreachable!()
        }
    }

    /// The asked container with a workspace on disk that holds every bind source.
    fn in_a_workspace() -> (Asked, PathBuf) {
        let dir = std::env::temp_dir().join(format!("wb-launch-test-{}", Uuid::now_v7()));
        std::fs::create_dir_all(dir.join("home/.claude")).unwrap();
        std::fs::write(dir.join("home/.claude/settings.json"), "").unwrap();
        let mut asked = asked(Runtime::Podman);
        asked.workspace = dir.clone();
        (asked, dir)
    }

    /// Runs one container whose runtime sends `frames` on the attached connection.
    fn ran(fake: &Fake, frames: Vec<u8>, limit: Option<Duration>) -> (End, Vec<u8>, bool) {
        let started = RefCell::new(false);
        let held = RefCell::new(None);
        let socket = |id: &str| {
            assert_eq!(id, "c".repeat(64));
            fake.call("attach")?;
            let (ours, mut theirs) = UnixStream::pair()?;
            theirs.write_all(&frames)?;
            // With a limit the runtime says nothing more and stays.
            match limit {
                Some(_) => *held.borrow_mut() = Some(theirs),
                None => theirs.shutdown(Shutdown::Write)?,
            }
            Ok(ours)
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let pipes = Pipes {
            stdin: Box::new(io::empty()),
            stdout: &mut out,
            stderr: &mut err,
        };
        let end = run(fake, &fake.asked, &socket, pipes, limit, &|| {
            assert_eq!(fake.calls.borrow().last(), Some(&"start"));
            *started.borrow_mut() = true;
        });
        (end, out, started.into_inner())
    }

    #[test]
    fn create_compare_attach_start_and_the_code_of_the_container() {
        let (asked, dir) = in_a_workspace();
        let mut fake = Fake::new(asked);
        fake.after = json!({"Status": "exited", "ExitCode": 30});
        let (end, out, started) = ran(&fake, frame(1, b"event"), None);
        assert_eq!(end, End::Exited(30));
        assert_eq!((out.as_slice(), started), (&b"event"[..], true));
        assert_eq!(
            *fake.calls.borrow(),
            ["image", "create", "inspect", "attach", "start", "inspect"]
        );
        // With `version` and `info` of `identify`: the calls that the hello limit makes room for.
        let start = fake.calls.borrow().iter().position(|c| *c == "start");
        assert_eq!(start.unwrap() + 1 + 2, super::super::RUNTIME_CALLS as usize);
        // A list that the client cannot read refuses nothing.
        let mut fake = Fake::new(fake.asked.clone());
        fake.fails = "list unreadable";
        assert_eq!(ran(&fake, Vec::new(), None).0, End::Exited(0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn each_failure_before_the_end_of_the_start_has_its_step_and_starts_nothing() {
        let (asked, dir) = in_a_workspace();
        for (fails, step) in [
            ("no image", "image_missing"),
            ("image", "create_call"),
            ("create", "create_call"),
            ("inspect", "inspect_call"),
            ("attach", "attach"),
            ("start", "start_call"),
        ] {
            let mut fake = Fake::new(asked.clone());
            fake.fails = fails;
            let (end, _, started) = ran(&fake, Vec::new(), None);
            assert_eq!((end, started), (End::Failed(step), false), "{fails}");
            assert_eq!(fake.calls.borrow().contains(&"start"), fails == "start");
            // Without the image nothing is asked to be made of it.
            let made = fake.calls.borrow().contains(&"create");
            let want = !matches!(fails, "no image" | "image");
            assert_eq!(made, want, "{fails}");
        }
        let mut fake = Fake::new(asked.clone());
        fake.warnings = json!(["a limit was dropped"]);
        assert_eq!(
            ran(&fake, Vec::new(), None).0,
            End::Failed("create_warning")
        );
        let mut fake = Fake::new(asked.clone());
        fake.shown["HostConfig"]["Privileged"] = json!(true);
        assert_eq!(
            ran(&fake, Vec::new(), None).0,
            End::Failed("differs_privileged")
        );
        assert!(!fake.calls.borrow().contains(&"attach"));
        // A source that is gone: nothing is created.
        std::fs::remove_file(dir.join("home/.claude/settings.json")).unwrap();
        let fake = Fake::new(asked);
        assert_eq!(ran(&fake, Vec::new(), None).0, End::Failed("bind_source"));
        assert!(fake.calls.borrow().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_end_that_is_not_known_is_never_a_success() {
        let (asked, dir) = in_a_workspace();
        // A cut frame, although the state would say "exited 0".
        let fake = Fake::new(asked.clone());
        assert_eq!(ran(&fake, vec![1, 0, 0], None).0, End::Lost);
        // The streams ended and the container still runs, or its state cannot be read.
        for after in [json!({"Status": "running"}), json!({"Status": "removing"})] {
            let mut fake = Fake::new(asked.clone());
            fake.after = after;
            assert_eq!(ran(&fake, Vec::new(), None).0, End::Lost);
        }
        let mut fake = Fake::new(asked);
        fake.after = json!({"Status": "running"});
        let limit = Some(Duration::from_millis(100));
        assert_eq!(ran(&fake, Vec::new(), limit).0, End::TimedOut);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
