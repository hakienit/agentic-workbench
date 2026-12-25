//! `wb-worker` (docs/specs/WB-010-tasks.md 2.3): `run`, `--capabilities`, `--version`. In `run`,
//! stdout holds only IPC frames; logs go to stderr and name no value of the input.

#![deny(unsafe_code)]

mod adapter;
mod artifacts;
mod events;
mod failpoint;
mod harden;
mod inherited;
mod ipc;
mod process;
mod relay;
use wb_domain::redact;
mod run;
mod self_check;

use std::io::{IsTerminal as _, Write as _};
use std::sync::Arc;

use tokio::sync::{mpsc, oneshot};

use crate::events::Out;
use crate::redact::Redactor;

const USAGE: &str = "usage: wb-worker <command>\n\n  --version                                       print the version\n  --capabilities                                  print the adapters and their health\n  run                                             run one execution; IPC frames on stdin and stdout\n";

/// Internal error: exit 70 (04 section 11).
const PANIC: i32 = 70;

/// The exit code when the list of the open descriptors cannot be read. In a run and in the probe it
/// says that the sandbox was built wrong (docs/specs/WB-010-tasks-c.md 1.3).
fn unreadable_descriptors(mode: Option<&str>) -> i32 {
    match mode {
        Some("run" | "--self-check") => run::SANDBOX,
        _ => PANIC,
    }
}

fn log(message: &str) {
    let _ = writeln!(std::io::stderr(), "wb-worker: {message}");
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let args: Vec<_> = args.iter().map(|a| a.to_str()).collect();
    // First: no other thread exists yet. So that the agent gets none of them.
    if let Err(e) = inherited::close_on_exec() {
        let code = unreadable_descriptors(args.first().copied().flatten());
        log(&match code {
            run::SANDBOX => "sandbox self-check: descriptors".to_owned(),
            _ => format!("cannot keep inherited descriptors from the agent: {e}"),
        });
        std::process::exit(code);
    }
    match args[..] {
        [Some("--version")] => println!("wb-worker {}", env!("CARGO_PKG_VERSION")),
        [Some("--capabilities")] => {
            guard();
            runtime().block_on(async {
                let adapters = adapter::capabilities().await;
                println!("{}", serde_json::json!({"adapters": adapters}));
            });
        }
        // `--self-check`: the probe of the daemon (docs/specs/WB-010-tasks-c.md 1.5). It always
        // comes with an id; `--container` before it asks for the rules of that profile
        // (WB-010-tasks-d.md 1.5). A run reads its profile from the snapshot.
        [Some(mode @ ("run" | "--self-check")), ref rest @ ..]
            if !std::io::stdin().is_terminal() =>
        {
            let probe = mode == "--self-check";
            let (container, rest) = container_flag(probe, rest);
            let Some((id, switches)) = run_arguments(rest).filter(|(id, _)| !probe || id.is_some())
            else {
                usage()
            };
            guard();
            // Step 1 of 1.3: still one thread, and stdin not read.
            let before = harden::apply(&switches).unwrap_or_else(|why| {
                log(&format!("sandbox self-check: {why}"));
                std::process::exit(run::SANDBOX);
            });
            std::process::exit(serve(run::Launch {
                worker_id: id.map(str::to_owned),
                switches,
                before,
                probe,
                container,
            }));
        }
        _ => usage(),
    }
}

fn usage() -> ! {
    eprint!("{USAGE}");
    std::process::exit(2);
}

/// A first argument `--container` of the probe, taken off. A run keeps it, and does not know it.
fn container_flag<'a, 'b>(
    probe: bool,
    rest: &'b [Option<&'a str>],
) -> (bool, &'b [Option<&'a str>]) {
    match rest {
        [Some("--container"), rest @ ..] if probe => (true, rest),
        _ => (false, rest),
    }
}

/// `[--id <worker id>]`, then, in a `failpoints` build, its switches. `None`: anything else.
fn run_arguments<'a>(rest: &[Option<&'a str>]) -> Option<(Option<&'a str>, failpoint::Switches)> {
    let (id, rest) = match rest {
        [Some("--id"), Some(id), rest @ ..] => (Some(*id), rest),
        _ => (None, rest),
    };
    Some((id, failpoint::switches(rest)?))
}

/// A panic prints the place, never the message: a message can hold input.
fn guard() {
    std::panic::set_hook(Box::new(|info| {
        let at = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_default();
        // First: a log to a full pipe can wait.
        process::kill_live_group();
        log(&format!("internal error at {at}"));
        std::process::exit(PANIC);
    }));
}

fn runtime() -> tokio::runtime::Runtime {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    runtime.unwrap_or_else(|_| {
        log("cannot start the runtime");
        std::process::exit(PANIC);
    })
}

fn serve(launch: run::Launch) -> i32 {
    runtime().block_on(async {
        let (out, written) = write_stdout();
        let redactor = Arc::new(Redactor::new(std::env::var("ANTHROPIC_API_KEY").ok()));
        let (frames, out_of_run) = (read_stdin(), out.clone());
        let code = run::run(frames, out_of_run, adapter::select, redactor, launch).await;
        if out.send(None).await.is_ok() {
            let _ = written.await;
        }
        code
    })
}

/// A thread of its own, so that a daemon that is slow to read holds up neither stdin nor the ladder.
fn write_stdout() -> (Out, oneshot::Receiver<()>) {
    let (out, mut frames) = mpsc::channel::<Option<Vec<u8>>>(64);
    let (done, written) = oneshot::channel();
    std::thread::spawn(move || {
        let mut stdout = std::io::stdout().lock();
        while let Some(Some(frame)) = frames.blocking_recv() {
            if stdout
                .write_all(&frame)
                .and_then(|()| stdout.flush())
                .is_err()
            {
                // The daemon is gone.
                process::kill_live_group();
                std::process::exit(20);
            }
        }
        let _ = done.send(());
    });
    (out, written)
}

fn read_stdin() -> run::Frames {
    let (frames, received) = mpsc::channel(8);
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        loop {
            let frame = ipc::read_frame(&mut stdin);
            let last = frame.is_err();
            if frames.blocking_send(frame).is_err() || last {
                break;
            }
        }
    });
    received
}

#[cfg(test)]
mod testing {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use tokio::sync::mpsc;
    use wb_domain::event::{PlatformEvent, StreamKind};
    use wb_proto::convert::event_from_proto;

    use crate::events::Events;
    use crate::ipc::{self, Frame};
    use crate::redact::Redactor;

    #[test]
    fn a_list_of_descriptors_that_cannot_be_read_is_a_sandbox_failure_in_a_run() {
        for mode in ["run", "--self-check"] {
            assert_eq!(crate::unreadable_descriptors(Some(mode)), 30, "{mode}");
        }
        for mode in [None, Some("--version"), Some("--capabilities")] {
            assert_eq!(crate::unreadable_descriptors(mode), 70, "{mode:?}");
        }
    }

    #[test]
    fn container_is_a_word_of_the_probe_only() {
        let args = [Some("--container"), Some("--id"), Some("w")];
        assert_eq!(crate::container_flag(true, &args), (true, &args[1..]));
        // A run does not know it: its profile comes from the snapshot.
        assert_eq!(crate::container_flag(false, &args), (false, &args[..]));
        assert_eq!(crate::run_arguments(&args), None);
        let late = [Some("--id"), Some("w"), Some("--container")];
        assert_eq!(crate::container_flag(true, &late), (false, &late[..]));
        assert_eq!(crate::run_arguments(&late), None);
    }

    #[test]
    fn run_takes_an_id_and_nothing_that_it_does_not_know() {
        let none = crate::failpoint::Switches::default();
        assert_eq!(crate::run_arguments(&[]), Some((None, none)));
        let id = [Some("--id"), Some("w")];
        assert_eq!(crate::run_arguments(&id), Some((Some("w"), none)));
        for rest in [&[Some("--id")][..], &[Some("w")], &[Some("--id"), None]] {
            assert_eq!(crate::run_arguments(rest), None, "{rest:?}");
        }
        assert_eq!(
            crate::run_arguments(&[Some("--id"), Some("w"), Some("x")]),
            None
        );
    }

    pub struct Temp(PathBuf);

    impl Temp {
        pub fn new() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let n = N.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!("wbw-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }

        pub fn path(&self, below: &str) -> PathBuf {
            self.0.join(below)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A shell script at `path`. Written by a shell: a file that a thread of the tests holds open
    /// for writing, also through a child of another test, cannot be executed (ETXTBSY).
    pub fn script(path: &std::path::Path, body: &str) {
        let made = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                "printf '#!/bin/sh\\n%s\\n' \"$1\" > \"$2\" && chmod 700 \"$2\"",
                "sh",
            ])
            .arg(body)
            .arg(path)
            .status()
            .unwrap();
        assert!(made.success());
    }

    /// An event writer over the ids of `ipc::tests::start`, and what it sends.
    pub fn events(redactor: Redactor) -> (Arc<Events>, mpsc::Receiver<Option<Vec<u8>>>) {
        let (out, received) = mpsc::channel(1024);
        let ids = ipc::parse_start(ipc::tests::start()).ok().unwrap().ids;
        (
            Arc::new(Events::new(ids, Arc::new(redactor), out)),
            received,
        )
    }

    pub fn frames(received: &mut mpsc::Receiver<Option<Vec<u8>>>) -> Vec<PlatformEvent> {
        let mut events = Vec::new();
        while let Ok(Some(bytes)) = received.try_recv() {
            let Ok(Frame::Event(wire)) = ipc::read_frame(&mut bytes.as_slice()) else {
                continue;
            };
            events.push(event_from_proto(wire, StreamKind::Worker).unwrap());
        }
        events
    }
}
