//! `wb-daemon`: `enroll`, `run` and `status` (docs/specs/WB-008-tasks.md 2.11).

#![deny(unsafe_code)]

mod adapters;
mod config;
mod container;
mod egress;
mod enroll;
mod evidence;
mod failpoint;
mod grants;
mod identity;
mod ignored;
mod inherited;
mod limits;
mod profile;
mod renew;
mod safe_fs;
mod sandbox;
mod session;
mod spool;
mod state;
mod supervisor;
mod workspace;

use std::ffi::OsString;
use std::future::Future;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use uuid::Uuid;

const USAGE: &str = "usage: wb-daemon <command>\n\n  \
    enroll [--token-file <f>] [--force] [--data-dir <d>]  register this node; the token is read from stdin\n  \
    run [--data-dir <d>] [--launchd]                      connect to the control plane\n  \
    status [--data-dir <d>]                               show the stored identity\n  \
    grant --project <id> --path <dir> [--data-dir <d>]    allow copies of this folder for a project\n  \
    grant --revoke --project <id> [--data-dir <d>]        take that consent back\n  \
    --version                                             print the version\n";

/// Why a command ends without success. No variant ever holds a token, a key or an argument.
#[derive(Debug)]
pub enum Failure {
    /// Exit 2. The text is fixed, so it cannot repeat what the caller typed.
    Usage(Option<&'static str>),
    /// Exit 1.
    Failed(String),
    /// Exit 2: `daemon.toml` is refused. The text names the line, never its content.
    Config(String),
    /// Exit 3: the control plane says `node_disabled`.
    NodeDisabled,
    /// Exit 4: the certificate is expired or no longer accepted.
    ReenrollRequired,
    /// Exit 4: the same, but another identity is stored by now: a restart is enough.
    IdentityChanged,
}

enum Command {
    Version,
    Enroll {
        token_file: Option<PathBuf>,
        force: bool,
        data_dir: Option<PathBuf>,
    },
    Run {
        data_dir: Option<PathBuf>,
        launchd: bool,
    },
    Status {
        data_dir: Option<PathBuf>,
    },
    Grant {
        project: Uuid,
        /// `None`: `--revoke`.
        path: Option<PathBuf>,
        data_dir: Option<PathBuf>,
    },
}

fn parse(args: &[OsString]) -> Option<Command> {
    // A token typed as an argument must not become a file or directory name in a later message.
    if args
        .iter()
        .any(|a| a.to_string_lossy().contains("wbenroll1."))
    {
        return None;
    }
    let (first, rest) = args.split_first()?;
    let command = first.to_str()?;
    if command == "--version" {
        return rest.is_empty().then_some(Command::Version);
    }
    let (mut project, mut path, mut revoke) = (None, None, false);
    let (mut token_file, mut data_dir, mut force, mut launchd) = (None, None, false, false);
    let mut rest = rest.iter();
    while let Some(flag) = rest.next() {
        match flag.to_str()? {
            "--data-dir" if data_dir.is_none() => data_dir = Some(PathBuf::from(rest.next()?)),
            "--token-file" if command == "enroll" && token_file.is_none() => {
                token_file = Some(PathBuf::from(rest.next()?));
            }
            "--force" if command == "enroll" && !force => force = true,
            "--launchd" if command == "run" && !launchd => launchd = true,
            "--project" if command == "grant" && project.is_none() => {
                project = Some(grants::project_id(rest.next()?.to_str()?)?);
            }
            "--path" if command == "grant" && path.is_none() => {
                path = Some(PathBuf::from(rest.next()?));
            }
            "--revoke" if command == "grant" && !revoke => revoke = true,
            _ => return None,
        }
    }
    match command {
        "enroll" => Some(Command::Enroll {
            token_file,
            force,
            data_dir,
        }),
        "run" => Some(Command::Run { data_dir, launchd }),
        "status" => Some(Command::Status { data_dir }),
        // Either a folder or `--revoke`.
        "grant" if revoke == path.is_none() => Some(Command::Grant {
            project: project?,
            path,
            data_dir,
        }),
        _ => None,
    }
}

/// The whole command; returns what goes to stdout.
fn execute(args: &[OsString], env: &dyn Fn(&str) -> Option<OsString>) -> Result<String, Failure> {
    let command = parse(args).ok_or(Failure::Usage(None))?;
    let dir = |flag: Option<PathBuf>| identity::data_dir(flag, env, cfg!(target_os = "macos"));
    match command {
        Command::Version => Ok(format!("wb-daemon {}\n", env!("CARGO_PKG_VERSION"))),
        Command::Enroll {
            token_file,
            force,
            data_dir,
        } => {
            let data = dir(data_dir)?;
            runtime()?.block_on(enroll::enroll(&data, force, || {
                enroll::read_token(token_file.as_deref())
            }))
        }
        Command::Run { data_dir, .. } => {
            let data = dir(data_dir)?;
            identity::start_checks(&data)?;
            run_and_leave(session::run(&data, env))
        }
        Command::Status { data_dir } => state::status(&dir(data_dir)?),
        Command::Grant {
            project,
            path,
            data_dir,
        } => grants::command(&dir(data_dir)?, env, project, path.as_deref()),
    }
}

fn runtime() -> Result<tokio::runtime::Runtime, Failure> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Failure::Failed(format!("cannot start: {e}")))
}

/// `block_on`, then an end that waits for no blocking task: a name lookup that hangs would delay
/// the exit otherwise.
fn run_and_leave<T>(future: impl Future<Output = Result<T, Failure>>) -> Result<T, Failure> {
    let runtime = runtime()?;
    let result = runtime.block_on(future);
    runtime.shutdown_background();
    result
}

/// The exit code of 2.11 and what goes to stderr.
fn ending(failure: Failure) -> (u8, String) {
    match failure {
        Failure::Usage(None) => (2, USAGE.to_owned()),
        Failure::Usage(Some(reason)) => (2, format!("{USAGE}\nwb-daemon: {reason}\n")),
        Failure::Failed(message) => (1, format!("wb-daemon: {message}\n")),
        Failure::Config(message) => (2, format!("wb-daemon: {message}\n")),
        Failure::NodeDisabled => (
            3,
            "wb-daemon: this node is disabled on the control plane\n".to_owned(),
        ),
        Failure::ReenrollRequired => (
            4,
            "wb-daemon: the certificate of this node is no longer accepted: \
             enroll again (wb-daemon enroll --force)\n"
                .to_owned(),
        ),
        Failure::IdentityChanged => (4, "wb-daemon: identity changed, start again\n".to_owned()),
    }
}

/// The exit code, then what goes to stdout and to stderr. launchd can only tell success from
/// failure: with `--launchd`, 3 and 4 are 0, so that it does not start the daemon again
/// (WB-009 2.1).
fn outcome(args: &[OsString], result: Result<String, Failure>) -> (u8, String, String) {
    match result {
        Ok(out) => (0, out, String::new()),
        Err(failure) => {
            let (code, text) = ending(failure);
            let launchd = matches!(parse(args), Some(Command::Run { launchd: true, .. }));
            let code = if launchd && matches!(code, 3 | 4) {
                0
            } else {
                code
            };
            (code, String::new(), text)
        }
    }
}

/// What the descriptor guard and a panic end with. In a launcher mode every failure is 71, with
/// the line of a failed step
/// (docs/specs/WB-010-tasks-c.md section 1.2).
fn failure_codes(args: &[OsString]) -> (u8, i32) {
    let launcher = |a: &OsString| a == sandbox::MODE || a == container::MODE;
    if args.first().is_some_and(launcher) {
        (sandbox::SETUP_FAILED, sandbox::SETUP_FAILED.into())
    } else {
        (1, 70)
    }
}

/// What the descriptor guard prints when it ends with `code`.
fn descriptor_line(code: u8, error: &std::io::Error) -> String {
    if code == sandbox::SETUP_FAILED {
        sandbox::failure_line("descriptors", error.raw_os_error().unwrap_or(0))
    } else {
        format!("wb-daemon: cannot keep inherited descriptors from child processes: {error}")
    }
}

/// Exit `code` for a panic in any thread (WB-010 tasks 10.4). Only the place is printed, never the
/// message: it can hold content of a worker.
fn guard(code: i32) {
    std::panic::set_hook(Box::new(move |info| {
        let at = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_default();
        let _ = writeln!(std::io::stderr(), "wb-daemon: internal error at {at}");
        if code == i32::from(sandbox::SETUP_FAILED) {
            let _ = writeln!(std::io::stderr(), "{}", sandbox::failure_line("panic", 0));
        }
        std::process::exit(code);
    }));
}

fn main() -> ExitCode {
    // Only to know how a failure ends: this opens nothing and starts no thread.
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (guard_code, panic_code) = failure_codes(&args);
    // First: no other thread exists yet.
    if let Err(e) = inherited::close_on_exec() {
        let _ = writeln!(std::io::stderr(), "{}", descriptor_line(guard_code, &e));
        return ExitCode::from(guard_code);
    }
    guard(panic_code);
    // The internal mode of ADR-0029 point 2: its own lines and exit codes.
    if args.first().is_some_and(|a| a == sandbox::MODE) {
        return sandbox::launch(&args[1..]);
    }
    // The same for a container (docs/specs/WB-010-tasks-d.md section 1.2).
    if args.first().is_some_and(|a| a == container::MODE) {
        return container::launch(&args[1..]);
    }
    let result = execute(&args, &|name| std::env::var_os(name));
    let (code, out, error) = outcome(&args, result);
    // A closed stdout or stderr must not change the exit code, as `print!` would with its panic.
    let _ = write!(std::io::stdout(), "{out}");
    let _ = write!(std::io::stderr(), "{error}");
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_token_or_positional_argument_is_a_usage_error_that_keeps_nothing() {
        const TOKEN: &str = "wbenroll1.eyJ4IjoxfQ.c2VjcmV0";
        for list in [
            &["enroll", TOKEN][..],
            &["enroll", "positional"],
            &["enroll", "--token", TOKEN],
            &["enroll", "--token-file", TOKEN],
            &["enroll", "--data-dir", TOKEN],
            &["enroll", "--token-file=/tmp/x"],
            &["enroll", "--force", "--force"],
            &["enroll", "--token-file"],
            &["run", "--force"],
            &["run", "--launchd", "--launchd"],
            &["run", "--launchd=true"],
            &["enroll", "--launchd"],
            &["status", "--launchd"],
            &["--version", "--launchd"],
            &["--launchd", "run"],
            &["status", "--token-file", "f"],
            &["grant"],
            &["grant", "--project", PROJECT],
            &["grant", "--path", "/r"],
            &["grant", "--revoke"],
            &["grant", "--revoke", "--project", PROJECT, "--path", "/r"],
            &["grant", "--project", "x", "--path", "/r"],
            &[
                "grant",
                "--project",
                "01900000000070008000000000000001",
                "--revoke",
            ],
            &["grant", "--project", PROJECT, "--path"],
            &[
                "grant",
                "--project",
                PROJECT,
                "--project",
                PROJECT,
                "--revoke",
            ],
            &["grant", "--project", PROJECT, "--path", "/r", "--yes"],
            &["grant", "--project", PROJECT, "--path", "/r", "--force"],
            &["grant", "--project", PROJECT, "--repo", "/r"],
            &["grant", "--project", PROJECT, "--path", TOKEN],
            &["run", "--project", PROJECT],
            &["status", "--revoke"],
            &["status", "--path", "/r"],
            &[
                "grant",
                "--project",
                PROJECT,
                "--path",
                "/r",
                "--path",
                "/r",
            ],
            &["grant", "--project", PROJECT, "--revoke", "--revoke"],
        ] {
            let failure =
                execute(&args(list), &|_| panic!("the environment was read")).unwrap_err();
            assert!(matches!(failure, Failure::Usage(None)), "{list:?}");
        }
    }

    const PROJECT: &str = "01900000-0000-7000-8000-000000000001";

    #[test]
    fn grant_takes_a_project_with_a_path_or_revoke() {
        let id = grants::project_id(PROJECT).unwrap();
        let line = [
            "grant",
            "--path",
            "/r",
            "--project",
            PROJECT,
            "--data-dir",
            "/d",
        ];
        assert!(matches!(
            parse(&args(&line)),
            Some(Command::Grant { project, path: Some(path), data_dir: Some(_) })
                if project == id && path == std::path::Path::new("/r")
        ));
        assert!(matches!(
            parse(&args(&["grant", "--revoke", "--project", PROJECT])),
            Some(Command::Grant { path: None, .. })
        ));
    }

    #[test]
    fn every_failure_of_the_launcher_mode_is_71() {
        for mode in [sandbox::MODE, container::MODE] {
            assert_eq!(failure_codes(&args(&[mode, "--id"])), (71, 71), "{mode}");
        }
        for other in [&[][..], &["run"], &["status", container::MODE]] {
            assert_eq!(failure_codes(&args(other)), (1, 70), "{other:?}");
        }
    }

    #[test]
    fn run_does_not_wait_for_a_blocked_task_when_it_ends() {
        let start = std::time::Instant::now();
        let ended = run_and_leave(async {
            let (started, running) = tokio::sync::oneshot::channel();
            tokio::task::spawn_blocking(move || {
                let _ = started.send(());
                std::thread::sleep(std::time::Duration::from_secs(5));
            });
            let _ = running.await;
            Ok(())
        });
        assert!(ended.is_ok());
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn each_failure_has_its_exit_code() {
        for (failure, code) in [
            (Failure::Failed("x".to_owned()), 1),
            (Failure::Usage(None), 2),
            (Failure::Config("x".to_owned()), 2),
            (Failure::NodeDisabled, 3),
            (Failure::ReenrollRequired, 4),
            (Failure::IdentityChanged, 4),
        ] {
            assert_eq!(ending(failure).0, code);
        }
        let changed = ending(Failure::IdentityChanged).1;
        assert_eq!(changed, "wb-daemon: identity changed, start again\n");
    }

    #[test]
    fn a_failed_descriptor_guard_names_the_step_only_in_the_launcher_mode() {
        let error = std::io::Error::from_raw_os_error(9);
        let line = descriptor_line(failure_codes(&args(&[sandbox::MODE])).0, &error);
        assert_eq!(
            sandbox::failed_step(&line),
            Some(("descriptors", 9)),
            "{line}"
        );
        let line = descriptor_line(failure_codes(&args(&["run"])).0, &error);
        assert!(
            line.starts_with("wb-daemon: cannot keep inherited descriptors"),
            "{line}"
        );
        assert_eq!(sandbox::failed_step(&line), None);
    }

    /// A run of its own: the hook ends the process.
    #[test]
    fn a_panic_in_any_thread_ends_with_70_or_71_and_the_place_only() {
        const CHILD: &str = "DAEMON_PANIC_CHILD";
        if let Some(mode) = std::env::var_os(CHILD) {
            guard(failure_codes(&[mode]).1);
            let _ = std::thread::spawn(|| panic!("content of a worker")).join();
            std::process::exit(0);
        }
        for (mode, code) in [("run", 70), (sandbox::MODE, 71), (container::MODE, 71)] {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tests::a_panic_in_any_thread_ends_with_70_or_71_and_the_place_only",
                ])
                .env(CHILD, mode)
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&child.stderr);
            assert_eq!(child.status.code(), Some(code), "{said}");
            assert!(said.contains("wb-daemon: internal error at "), "{said}");
            let step = sandbox::failed_step(&said);
            assert_eq!(step, (code == 71).then_some(("panic", 0)), "{said}");
            assert!(
                said.contains("main.rs:") && !said.contains("content of a worker"),
                "{said}"
            );
        }
    }

    #[test]
    fn launchd_is_a_flag_of_run_in_any_place_and_not_a_value_of_another_flag() {
        let run = |list: &[&str]| match parse(&args(list)) {
            Some(Command::Run { data_dir, launchd }) => (data_dir, launchd),
            _ => panic!("{list:?}"),
        };
        let dir = |d: &str| Some(PathBuf::from(d));
        assert_eq!(run(&["run"]), (None, false));
        assert_eq!(run(&["run", "--launchd"]), (None, true));
        assert_eq!(
            run(&["run", "--data-dir", "d", "--launchd"]),
            (dir("d"), true)
        );
        assert_eq!(
            run(&["run", "--launchd", "--data-dir", "d"]),
            (dir("d"), true)
        );
        assert_eq!(
            run(&["run", "--data-dir", "--launchd"]),
            (dir("--launchd"), false)
        );
    }

    #[test]
    fn with_launchd_exit_3_and_4_are_0_and_the_text_stays() {
        type Make = fn() -> Failure;
        let failures: [(Make, u8, u8); 5] = [
            (|| Failure::Failed("x".to_owned()), 1, 1),
            (|| Failure::Usage(None), 2, 2),
            (|| Failure::NodeDisabled, 3, 0),
            (|| Failure::ReenrollRequired, 4, 0),
            (|| Failure::IdentityChanged, 4, 0),
        ];
        let plain = args(&["run"]);
        let launchd = args(&["run", "--launchd"]);
        for (failure, without, with) in failures {
            let text = ending(failure()).1;
            for (line, code) in [(&plain, without), (&launchd, with)] {
                let got = outcome(line, Err(failure()));
                assert_eq!(got, (code, String::new(), text.clone()), "{line:?}");
            }
        }
        // A data directory with the name of the flag does not turn it on.
        let value = args(&["run", "--data-dir", "--launchd"]);
        assert_eq!(outcome(&value, Err(Failure::NodeDisabled)).0, 3);
        for line in [&plain, &launchd] {
            let got = outcome(line, Ok("out".to_owned()));
            assert_eq!(got, (0, "out".to_owned(), String::new()), "{line:?}");
        }
    }

    /// The codes that a real `run` can end with here, without a control plane.
    #[test]
    fn a_run_that_fails_or_is_typed_wrong_keeps_its_code_with_launchd() {
        let tmp = identity::testing::TempDir::new();
        let dir = tmp.path().join("data").into_os_string();
        let code = |list: &[OsString]| outcome(list, execute(list, &|_| None)).0;
        let mut list = args(&["run", "--launchd", "--data-dir"]);
        list.push(dir);
        assert_eq!(code(&list), 1, "not enrolled");
        list.push("--launchd".into());
        assert_eq!(code(&list), 2, "the flag twice");
    }

    #[test]
    fn run_does_the_start_checks_before_it_reads_an_identity() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let tmp = identity::testing::TempDir::new();
        let run = |dir: &std::path::Path| {
            let list = [
                OsString::from("run"),
                OsString::from("--data-dir"),
                dir.into(),
            ];
            match execute(&list, &|_| None) {
                Err(Failure::Failed(message)) => message,
                other => panic!("{other:?}"),
            }
        };
        let good = tmp.path().join("good");
        assert!(run(&good).ends_with("not enrolled: run wb-daemon enroll first"));
        let link = tmp.path().join("link");
        symlink(&good, &link).unwrap();
        assert!(run(&link).contains("link: is not a real directory"));
        std::fs::set_permissions(&good, std::fs::Permissions::from_mode(0o750)).unwrap();
        assert!(run(&good).contains("good: is open to group or others"));
    }

    #[test]
    fn the_usage_text_has_no_slot_for_an_argument() {
        assert!(!USAGE.contains('{'));
        assert!(USAGE.starts_with("usage: wb-daemon"));
    }
}
