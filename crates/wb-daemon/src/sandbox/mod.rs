//! The launcher of the `process` profile (ADR-0029 point 2; docs/specs/WB-010-tasks-c.md sections
//! 1.2, 1.4 and 3).
//!
//! # What the daemon calls
//!
//! **At admission** (step 1 of 1.1), [`translate`] with [`look`] turns `filesystem.deny` into its
//! places: `hosts` for the set of denied files, `copy` and `read_only` for the copier and the walk.
//! `None` is `policy_unsatisfiable`. [`Places::inside`] is [`Launch::denied`]. Then [`check`] says
//! whether the launcher would take it all; a failure refuses this execution, not the profile.
//!
//! **At the start of the daemon**, [`remove_probe_leftovers`].
//!
//! **Arguments.** Fill a [`Launch`] with values that admission has checked, then
//! [`Launch::command`] with the daemon's own resolved path. The command has an empty environment,
//! three pipes, the fixed `argv[0]` [`LAUNCHER_ARG0`] and no process group of its own (the
//! launcher calls `setsid`, which a group leader cannot). The thread that spawns it must live until
//! the launcher is collected. The launcher starts `wb-worker` next to its own program with `argv[0]`
//! [`WORKER_ARG0`] and `run --id <worker id>`. It builds the environment itself: `HOME`, `TMPDIR`,
//! `WB_OUTPUT_DIR`, `PATH` and `LANG` of the inside (fixed values), the variable of the adapter, and
//! [`DENIED_VARIABLE`] with the denied places as a JSON array of strings.
//!
//! **End.** The launcher passes the worker's exit code on, or ends itself with the worker's signal.
//! Exit [`SETUP_FAILED`] means that the sandbox was not built; stderr then holds the line
//! `wb-daemon: sandbox: <step> errno <number>`, which [`failed_step`] reads. A SIGTERM to the
//! launcher ends the whole sandbox at once: it forwards no signal.
//!
//! **Probe** (1.5). [`probe`] starts the launcher and a `--self-check` worker once, blocks for at
//! most 10 s and gives the Landlock ABI, or the reason word and the failed item for `status`.
//!
//! **Faults** (section 9): only in the `failpoints` build, [`Faults::from_name`] turns a name of
//! the test harness into a switch for [`Launch::faults`] or [`probe`].

#![cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "used by the Linux launcher")
)]

mod deny;
#[cfg(target_os = "linux")]
mod linux;
mod plan;
mod probe;
#[cfg(target_os = "linux")]
mod sys;

/// For the launcher mode of a container, which ends as its worker ended, too.
#[cfg(target_os = "linux")]
pub(crate) use sys::die_by;

use std::ffi::{OsStr, OsString};
use std::io::Write as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use uuid::Uuid;

pub use deny::{Places, look, translate};
pub use plan::RESERVED;
pub use probe::{Proven, Refused, probe, remove_probe_leftovers};

/// The first argument of the internal mode. The usage text does not name it.
pub const MODE: &str = "sandbox-launcher";
/// `argv[0]` of the launcher and of the worker on Linux (tasks section 7).
pub const LAUNCHER_ARG0: &str = "wb-sandbox-launcher";
pub const WORKER_ARG0: &str = "wb-sandbox-worker";
/// The environment variable of the worker with the denied places inside, as a JSON array.
pub const DENIED_VARIABLE: &str = "WB_SANDBOX_DENIED";
/// The exit code of a sandbox that could not be built (04 section 11). The worker never uses it.
pub const SETUP_FAILED: u8 = 71;

const LINE: &str = "wb-daemon: sandbox: ";

/// The switches of the worker, as its `failpoints` build knows them. Read them through `black_box`:
/// an optimized build would else handle them as numbers, and the search of a release build for the
/// names (scripts/switch-texts.sh) would not find them even where they are. Here and not in
/// `failpoint.rs`: `tests/probe_passes.rs` compiles this module alone.
#[cfg(feature = "failpoints")]
pub const WORKER_SWITCHES: [&str; 3] = [
    "--failpoint-skip-self-check",
    "--failpoint-keep-dumpable",
    "--failpoint-no-filter",
];

/// The test switches of section 9. In a normal build no argument sets one, so all are off.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Faults(u8);

impl Faults {
    pub const NO_NET_NAMESPACE: Faults = Faults(1);
    /// The data directory is mounted writable.
    pub const WRITABLE_OUTSIDE: Faults = Faults(2);
    pub const KEEP_CAPABILITIES: Faults = Faults(4);
    pub const NO_LAUNCHER_FILTER: Faults = Faults(8);
    /// The first denied place gets no mask.
    pub const DROP_DENY: Faults = Faults(16);
    pub const LANDLOCK_ABI_2: Faults = Faults(32);
    #[cfg(feature = "failpoints")]
    pub const WORKER_KEEP_DUMPABLE: Faults = Faults(64);
    #[cfg(feature = "failpoints")]
    pub const WORKER_NO_FILTER: Faults = Faults(128);

    /// In a normal build the answer is no, whatever the value holds.
    pub fn has(self, fault: Faults) -> bool {
        cfg!(feature = "failpoints") && self.0 & fault.0 != 0
    }
}

/// The arguments of the launcher that set a fault. The names of the harness are the same words with
/// `_` for `-`.
#[cfg(feature = "failpoints")]
const FAULT_FLAGS: [(Faults, &str); 8] = [
    (Faults::NO_NET_NAMESPACE, "--failpoint-no-net-namespace"),
    (Faults::WRITABLE_OUTSIDE, "--failpoint-writable-outside"),
    (Faults::KEEP_CAPABILITIES, "--failpoint-keep-capabilities"),
    (Faults::NO_LAUNCHER_FILTER, "--failpoint-no-launcher-filter"),
    (Faults::DROP_DENY, "--failpoint-drop-deny"),
    (Faults::LANDLOCK_ABI_2, "--failpoint-landlock-abi-2"),
    (
        Faults::WORKER_KEEP_DUMPABLE,
        "--failpoint-worker-keep-dumpable",
    ),
    (Faults::WORKER_NO_FILTER, "--failpoint-worker-no-filter"),
];

#[cfg(feature = "failpoints")]
impl Faults {
    fn flag(flag: &OsStr) -> Option<Faults> {
        let found = FAULT_FLAGS.iter().find(|(_, f)| flag == *f);
        found.map(|(fault, _)| *fault)
    }

    /// `name`: a word of the test harness, such as `drop_deny`.
    pub fn from_name(name: &str) -> Option<Faults> {
        Faults::flag(format!("--failpoint-{}", name.replace('_', "-")).as_ref())
    }
}

/// The arguments of the launcher (tasks section 1.4). None of them is a secret: every user of the
/// machine sees them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launch {
    /// The worker id, in its canonical form.
    pub id: String,
    /// The pid of the daemon.
    pub parent: u32,
    /// The attempt directory on the host; `/work` inside. The data directory in it must be a
    /// resolved path (no link, no `.`, no doubled or final slash): the launcher follows none and
    /// refuses the rest, so the daemon resolves it once, at its start.
    pub dir: PathBuf,
    /// The variable `WB_ADAPTER_<ID>_BINARY` and the resolved program. `None` only for the probe.
    pub agent: Option<(String, PathBuf)>,
    /// `filesystem.readOnly`, checked by admission.
    pub read_only: Vec<PathBuf>,
    /// The denied places, as paths of the inside.
    pub denied: Vec<PathBuf>,
    /// The files of the home folder that the adapter reports, relative to it.
    pub home_files: Vec<PathBuf>,
    pub max_file_bytes: u64,
    /// The cgroup of this worker.
    pub cgroup: Option<PathBuf>,
    /// The worker runs `--self-check` instead of `run`.
    pub self_check: bool,
    pub faults: Faults,
}

/// An absolute path without `.`, `..`, an empty part or a trailing slash.
fn clean_absolute(path: &Path) -> bool {
    path.as_os_str()
        .as_bytes()
        .strip_prefix(b"/")
        .is_some_and(clean_parts)
}

pub(crate) fn clean_parts(parts: &[u8]) -> bool {
    parts
        .split(|b| *b == b'/')
        .all(|part| !matches!(part, b"" | b"." | b".."))
}

fn adapter_variable(name: &str) -> bool {
    name.strip_prefix("WB_ADAPTER_")
        .and_then(|rest| rest.strip_suffix("_BINARY"))
        .is_some_and(|id| {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| matches!(b, b'A'..=b'Z' | b'0'..=b'9' | b'_'))
        })
}

/// The arguments that are left.
struct Arguments<'a>(&'a [OsString]);

impl<'a> Arguments<'a> {
    /// The value of `flag`, if `flag` is next.
    fn value(&mut self, flag: &str) -> Option<&'a OsStr> {
        match self.0 {
            [next, value, rest @ ..] if next == flag => {
                self.0 = rest;
                Some(value)
            }
            _ => None,
        }
    }

    fn path(&mut self, flag: &str) -> Option<&'a Path> {
        self.value(flag).map(Path::new)
    }
}

impl Launch {
    /// The arguments after [`MODE`], always in this order.
    fn arguments(&self) -> Vec<OsString> {
        let mut out: Vec<OsString> = Vec::new();
        let mut add = |flag: &str, value: &OsStr| out.extend([flag.into(), value.to_owned()]);
        add("--id", self.id.as_ref());
        add("--parent", self.parent.to_string().as_ref());
        add("--dir", self.dir.as_ref());
        if let Some((name, program)) = &self.agent {
            let mut pair = OsString::from(format!("{name}="));
            pair.push(program);
            add("--agent", &pair);
        }
        for path in &self.read_only {
            add("--ro", path.as_ref());
        }
        for path in &self.denied {
            add("--deny", path.as_ref());
        }
        for path in &self.home_files {
            add("--home-file", path.as_ref());
        }
        add("--max-file-bytes", self.max_file_bytes.to_string().as_ref());
        if let Some(cgroup) = &self.cgroup {
            add("--cgroup", cgroup.as_ref());
        }
        if self.self_check {
            out.push("--self-check".into());
        }
        #[cfg(feature = "failpoints")]
        out.extend(
            FAULT_FLAGS
                .iter()
                .filter(|(fault, _)| self.faults.has(*fault))
                .map(|(_, flag)| OsString::from(flag)),
        );
        out
    }

    /// `None`: an argument that is unknown, out of order or not a value that admission gives.
    fn parse(args: &[OsString]) -> Option<Launch> {
        let mut args = Arguments(args);
        let id = args.value("--id")?.to_str()?;
        if Uuid::parse_str(id).ok()?.to_string() != id {
            return None;
        }
        let parent = args.value("--parent")?.to_str()?.parse().ok()?;
        let dir = args.path("--dir")?.to_owned();
        let agent = match args.value("--agent") {
            None => None,
            Some(pair) => {
                let bytes = pair.as_bytes();
                let at = bytes.iter().position(|b| *b == b'=')?;
                let name = std::str::from_utf8(&bytes[..at]).ok()?;
                let program = Path::new(OsStr::from_bytes(&bytes[at + 1..]));
                if !adapter_variable(name) || !clean_absolute(program) {
                    return None;
                }
                Some((name.to_owned(), program.to_owned()))
            }
        };
        let list = |args: &mut Arguments, flag: &str| {
            std::iter::from_fn(|| args.path(flag).map(Path::to_owned)).collect::<Vec<_>>()
        };
        let read_only = list(&mut args, "--ro");
        let denied = list(&mut args, "--deny");
        let home_files = list(&mut args, "--home-file");
        let max_file_bytes = args.value("--max-file-bytes")?.to_str()?.parse().ok()?;
        let cgroup = args.path("--cgroup").map(Path::to_owned);
        let self_check = matches!(args.0, [flag, ..] if flag == "--self-check");
        if self_check {
            args.0 = &args.0[1..];
        }
        #[allow(unused_mut, reason = "only a test build sets a fault")]
        let mut faults = Faults::default();
        #[cfg(feature = "failpoints")]
        while let [flag, rest @ ..] = args.0
            && let Some(fault) = Faults::flag(flag)
            && !faults.has(fault)
        {
            faults.0 |= fault.0;
            args.0 = rest;
        }
        let good = args.0.is_empty()
            && parent > 0
            && max_file_bytes > 0
            && clean_absolute(&dir)
            && read_only.iter().chain(&denied).all(|p| clean_absolute(p))
            && home_files
                .iter()
                .all(|p| clean_parts(p.as_os_str().as_bytes()))
            && cgroup
                .as_deref()
                .is_none_or(|c| clean_absolute(c) && c.starts_with("/sys/fs/cgroup"));
        good.then(|| Launch {
            id: id.to_owned(),
            parent,
            dir,
            agent,
            read_only,
            denied,
            home_files,
            max_file_bytes,
            cgroup,
            self_check,
            faults,
        })
    }

    /// The start of the launcher, step 8 of 1.1. `daemon` is the resolved path of our own program.
    pub fn command(&self, daemon: &Path) -> Command {
        let mut command = Command::new(daemon);
        command
            .arg0(LAUNCHER_ARG0)
            .arg(MODE)
            .args(self.arguments())
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// The arguments of the worker. The two faults of the worker are its own switches, which only
    /// its `failpoints` build knows.
    fn worker_arguments(&self) -> Vec<&str> {
        let mode = if self.self_check {
            "--self-check"
        } else {
            "run"
        };
        #[allow(unused_mut, reason = "only a test build adds a switch")]
        let mut arguments = vec![mode, "--id", &self.id];
        #[cfg(feature = "failpoints")]
        {
            let [_, keep_dumpable, no_filter] = *std::hint::black_box(&WORKER_SWITCHES);
            for (fault, switch) in [
                (Faults::WORKER_KEEP_DUMPABLE, keep_dumpable),
                (Faults::WORKER_NO_FILTER, no_filter),
            ] {
                if self.faults.has(fault) {
                    arguments.push(switch);
                }
            }
        }
        arguments
    }

    /// The environment of the worker, built from empty. `None`: a denied place that is no UTF-8.
    fn worker_environment(&self) -> Option<Vec<(&str, OsString)>> {
        let denied: Option<Vec<&str>> = self.denied.iter().map(|p| p.to_str()).collect();
        let denied = serde_json::to_string(&denied?).ok()?;
        let mut environment: Vec<(&str, OsString)> = [
            ("HOME", "/work/home"),
            ("TMPDIR", "/work/tmp"),
            ("WB_OUTPUT_DIR", "/work/out"),
            ("PATH", "/usr/local/bin:/usr/bin:/bin"),
            ("LANG", "C.UTF-8"),
        ]
        .map(|(name, value)| (name, value.into()))
        .into();
        if let Some((name, program)) = &self.agent {
            environment.push((name, program.into()));
        }
        environment.push((DENIED_VARIABLE, denied.into()));
        Some(environment)
    }
}

/// A step of the launcher that failed: its fixed name and the number of the error, never a path.
#[derive(Debug, PartialEq, Eq)]
struct Fail {
    step: &'static str,
    errno: i32,
}

/// The step and the error number of the launcher's line in `stderr`, if it has one.
pub fn failed_step(stderr: &str) -> Option<(&str, i32)> {
    let line = stderr.lines().find_map(|l| l.strip_prefix(LINE))?;
    let (step, errno) = line.split_once(" errno ")?;
    Some((step, errno.parse().ok()?))
}

/// The line of a failed step, which [`failed_step`] reads.
pub fn failure_line(step: &str, errno: i32) -> String {
    format!("{LINE}{step} errno {errno}")
}

/// Would the launcher take these arguments and find what it mounts? Nothing is started. The caller
/// fills `dir` (any name below `<data>/work/`; it need not exist yet), `agent`, `read_only`,
/// `denied` and `home_files`. `worker`: `wb-worker` next to the daemon's program. `Err`: the name of
/// the step that would fail.
pub fn check(launch: &Launch, worker: &Path) -> Result<(), &'static str> {
    // What admission does not know yet gets values that pass.
    let launch = Launch {
        id: Uuid::nil().to_string(),
        parent: 1,
        max_file_bytes: 1,
        ..launch.clone()
    };
    let parsed = Launch::parse(&launch.arguments()).ok_or("arguments")?;
    let host = |path: &Path| {
        if path == parsed.dir {
            return Some(plan::Host::Folder);
        }
        deny::look(path).map(|node| node.kind)
    };
    plan::plan(&parsed, worker, &host).map(drop)
}

/// The internal mode: `args` are those after [`MODE`]. Returns only when the sandbox was not built.
pub fn launch(args: &[OsString]) -> ExitCode {
    let fail = match Launch::parse(args) {
        Some(launch) => enter(&launch),
        None => Fail {
            step: "arguments",
            errno: 0,
        },
    };
    let _ = writeln!(std::io::stderr(), "{}", failure_line(fail.step, fail.errno));
    ExitCode::from(SETUP_FAILED)
}

#[cfg(target_os = "linux")]
fn enter(launch: &Launch) -> Fail {
    linux::enter(launch)
}

#[cfg(not(target_os = "linux"))]
fn enter(_launch: &Launch) -> Fail {
    Fail {
        step: "not_linux",
        errno: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0197a000-0000-7000-8000-000000000001";

    fn full() -> Launch {
        Launch {
            id: ID.to_owned(),
            parent: 42,
            dir: "/data/work/a-1".into(),
            agent: Some(("WB_ADAPTER_CLAUDE_CODE_BINARY".into(), "/opt/a=b".into())),
            read_only: vec!["/srv/one".into(), "/srv/two".into()],
            denied: vec!["/work/repo/.env".into()],
            home_files: vec![".agent/settings.json".into()],
            max_file_bytes: 7,
            cgroup: Some("/sys/fs/cgroup/x/w".into()),
            self_check: true,
            faults: Faults::default(),
        }
    }

    #[test]
    fn what_the_daemon_writes_is_what_the_launcher_reads() {
        for launch in [
            full(),
            Launch {
                id: ID.to_owned(),
                parent: 1,
                dir: "/d".into(),
                max_file_bytes: 1,
                ..Launch::default()
            },
        ] {
            assert_eq!(Launch::parse(&launch.arguments()), Some(launch));
        }
        let command = full().command(Path::new("/usr/local/bin/wb-daemon"));
        assert_eq!(command.get_envs().count(), 0);
        assert_eq!(command.get_args().next(), Some(OsStr::new(MODE)));
    }

    #[test]
    fn each_argument_that_admission_would_not_give_is_refused() {
        let refused = |change: &dyn Fn(&mut Launch)| {
            let mut launch = full();
            change(&mut launch);
            Launch::parse(&launch.arguments()).is_none()
        };
        assert!(refused(&|l| l.id = "x".into()));
        assert!(refused(&|l| l.id = ID.to_uppercase()));
        assert!(refused(&|l| l.parent = 0));
        assert!(refused(&|l| l.max_file_bytes = 0));
        for bad in [
            "", "relative", "/", "/a/../b", "/a/./b", "/a//b", "/a/", "//a",
        ] {
            assert!(refused(&|l| l.dir = bad.into()), "dir {bad}");
            assert!(refused(&|l| l.read_only = vec![bad.into()]), "ro {bad}");
            assert!(refused(&|l| l.denied = vec![bad.into()]), "deny {bad}");
            assert!(
                refused(&|l| l.agent.as_mut().unwrap().1 = bad.into()),
                "agent {bad}"
            );
        }
        for bad in ["", "/abs", "..", "a/../b", "a/", "./a"] {
            assert!(refused(&|l| l.home_files = vec![bad.into()]), "home {bad}");
        }
        for bad in [
            "PATH",
            "WB_ADAPTER__BINARY",
            "WB_ADAPTER_a_BINARY",
            "LD_PRELOAD",
        ] {
            assert!(
                refused(&|l| l.agent.as_mut().unwrap().0 = bad.into()),
                "{bad}"
            );
        }
        for bad in ["/tmp/x", "/sys/fs/cgroup/../x"] {
            assert!(refused(&|l| l.cgroup = Some(bad.into())), "cgroup {bad}");
        }

        let good = full().arguments();
        let mut more = good.clone();
        more.push("--failpoint".into());
        assert_eq!(Launch::parse(&more), None);
        assert_eq!(Launch::parse(&good[2..]), None, "no id");
        let mut swapped = good.clone();
        swapped.swap(0, 2);
        swapped.swap(1, 3);
        assert_eq!(Launch::parse(&swapped), None, "out of order");
        assert_eq!(Launch::parse(&[]), None);
    }

    #[test]
    fn the_worker_gets_its_own_environment_and_arguments() {
        let mut launch = full();
        assert_eq!(launch.worker_arguments(), ["--self-check", "--id", ID]);
        launch.self_check = false;
        assert_eq!(launch.worker_arguments(), ["run", "--id", ID]);
        let environment = launch.worker_environment().unwrap();
        let names: Vec<&str> = environment.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            names,
            [
                "HOME",
                "TMPDIR",
                "WB_OUTPUT_DIR",
                "PATH",
                "LANG",
                "WB_ADAPTER_CLAUDE_CODE_BINARY",
                DENIED_VARIABLE
            ]
        );
        assert_eq!(environment[6].1, r#"["/work/repo/.env"]"#);
        launch.denied.clear();
        assert_eq!(launch.worker_environment().unwrap()[6].1, "[]");
    }

    #[test]
    fn a_fault_is_an_argument_only_in_the_test_build() {
        let mut args = full().arguments();
        args.push("--failpoint-drop-deny".into());
        let parsed = Launch::parse(&args);
        assert_eq!(parsed.is_some(), cfg!(feature = "failpoints"));
        #[cfg(feature = "failpoints")]
        {
            assert_eq!(parsed.unwrap().faults, Faults::DROP_DENY);
            args.push("--failpoint-drop-deny".into());
            assert_eq!(Launch::parse(&args), None, "twice");
            let mut all = full();
            for (fault, flag) in FAULT_FLAGS {
                let name = flag.strip_prefix("--failpoint-").unwrap().replace('-', "_");
                assert_eq!(Faults::from_name(&name), Some(fault));
                all.faults.0 |= fault.0;
            }
            assert_eq!(Launch::parse(&all.arguments()), Some(all.clone()));
            all.self_check = false;
            assert_eq!(
                all.worker_arguments()[3..],
                ["--failpoint-keep-dumpable", "--failpoint-no-filter"]
            );
            assert_eq!(Faults::from_name("skip_self_check"), None);
        }
    }

    #[test]
    fn check_says_what_the_launcher_would_refuse() {
        // The folder of this test program: a real one that no rule reserves.
        let program = std::env::current_exe().unwrap().canonicalize().unwrap();
        let root = program.parent().unwrap();
        let launch = |read_only: &[&Path]| Launch {
            dir: root.join("data/work/a"),
            read_only: read_only.iter().map(|p| p.to_path_buf()).collect(),
            ..Launch::default()
        };
        assert_eq!(check(&launch(&[]), &program), Ok(()));
        // An entry that holds the data directory is seen by the plan alone.
        let got = check(&launch(&[root]), &program);
        assert_eq!(got, Err("mount_read_only"));
        let mut spelled = launch(&[]);
        spelled.dir = format!("{}//data/work/a", root.display()).into();
        assert_eq!(check(&spelled, &program), Err("arguments"));
    }

    #[test]
    fn the_line_of_a_failed_step_is_read_back() {
        let stderr = format!("noise\n{}\n", failure_line("uid_map", 1));
        assert_eq!(failed_step(&stderr), Some(("uid_map", 1)));
        assert_eq!(failed_step("wb-daemon: sandbox: odd"), None);
        assert_eq!(failed_step(""), None);
    }
}
