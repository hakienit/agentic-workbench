//! `wb-worker` (docs/specs/WB-010-tasks.md 2.3): `run`, `--capabilities`, `--version`. In `run`,
//! stdout holds only IPC frames; logs go to stderr and name no value of the input.

#![deny(unsafe_code)]

mod adapter;
mod artifacts;
mod events;
mod inherited;
mod ipc;
mod process;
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

fn log(message: &str) {
    let _ = writeln!(std::io::stderr(), "wb-worker: {message}");
}

fn main() {
    // First: no other thread exists yet. So that the agent gets none of them.
    if let Err(e) = inherited::close_on_exec() {
        log(&format!(
            "cannot keep inherited descriptors from the agent: {e}"
        ));
        std::process::exit(PANIC);
    }
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let args: Vec<_> = args.iter().map(|a| a.to_str()).collect();
    match args[..] {
        [Some("--version")] => println!("wb-worker {}", env!("CARGO_PKG_VERSION")),
        [Some("--capabilities")] => {
            guard();
            runtime().block_on(async {
                let adapters = adapter::capabilities().await;
                println!("{}", serde_json::json!({"adapters": adapters}));
            });
        }
        [Some("run")] if !std::io::stdin().is_terminal() => {
            guard();
            std::process::exit(serve());
        }
        _ => {
            eprint!("{USAGE}");
            std::process::exit(2);
        }
    }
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

fn serve() -> i32 {
    runtime().block_on(async {
        let (out, written) = write_stdout();
        let redactor = Arc::new(Redactor::new(std::env::var("ANTHROPIC_API_KEY").ok()));
        let code = run::run(read_stdin(), out.clone(), adapter::select, redactor).await;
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
