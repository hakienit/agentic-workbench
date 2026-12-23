//! `wb-daemon`: `enroll`, `status`, and the start checks of `run` (docs/specs/WB-008-tasks.md 2.11).

mod enroll;
mod failpoint;
mod identity;
mod state;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: wb-daemon <command>\n\n  \
    enroll [--token-file <f>] [--force] [--data-dir <d>]  register this node; the token is read from stdin\n  \
    run [--data-dir <d>]                                  connect to the control plane\n  \
    status [--data-dir <d>]                               show the stored identity\n  \
    --version                                             print the version\n";

/// Why a command ends without success. No variant ever holds a token, a key or an argument.
#[derive(Debug)]
pub enum Failure {
    /// Exit 2. The text is fixed, so it cannot repeat what the caller typed.
    Usage(Option<&'static str>),
    /// Exit 1.
    Failed(String),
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
    },
    Status {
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
    let (mut token_file, mut data_dir, mut force) = (None, None, false);
    let mut rest = rest.iter();
    while let Some(flag) = rest.next() {
        match flag.to_str()? {
            "--data-dir" if data_dir.is_none() => data_dir = Some(PathBuf::from(rest.next()?)),
            "--token-file" if command == "enroll" && token_file.is_none() => {
                token_file = Some(PathBuf::from(rest.next()?));
            }
            "--force" if command == "enroll" && !force => force = true,
            _ => return None,
        }
    }
    match command {
        "enroll" => Some(Command::Enroll {
            token_file,
            force,
            data_dir,
        }),
        "run" => Some(Command::Run { data_dir }),
        "status" => Some(Command::Status { data_dir }),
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
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| Failure::Failed(format!("cannot start: {e}")))?
                .block_on(enroll::enroll(&data, force, || {
                    enroll::read_token(token_file.as_deref())
                }))
        }
        Command::Run { data_dir } => {
            identity::start_checks(&dir(data_dir)?)?;
            Err(Failure::Failed("run is not available yet".to_owned()))
        }
        Command::Status { data_dir } => state::status(&dir(data_dir)?),
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match execute(&args, &|name| std::env::var_os(name)) {
        Ok(out) => {
            print!("{out}");
            ExitCode::SUCCESS
        }
        Err(Failure::Usage(reason)) => {
            eprint!("{USAGE}");
            if let Some(reason) = reason {
                eprintln!("\nwb-daemon: {reason}");
            }
            ExitCode::from(2)
        }
        Err(Failure::Failed(message)) => {
            eprintln!("wb-daemon: {message}");
            ExitCode::FAILURE
        }
    }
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
            &["status", "--token-file", "f"],
            &["grant"],
        ] {
            let failure =
                execute(&args(list), &|_| panic!("the environment was read")).unwrap_err();
            assert!(matches!(failure, Failure::Usage(None)), "{list:?}");
        }
    }

    #[test]
    fn run_does_the_start_checks_and_then_ends() {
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
        assert_eq!(run(&good), "run is not available yet");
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
