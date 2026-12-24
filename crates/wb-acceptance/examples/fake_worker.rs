//! The misbehaving worker of docs/specs/WB-010-tasks.md 10.9 (task B-05). A test program: the
//! daemon starts it through `WB_TEST_WORKER_BIN`, which only a `failpoints` build reads.
//!
//! `run` reads `Start` and runs the steps of the first prompt line that starts with
//! `wb-fake-worker: `, a JSON array. The adapter id comes from the name of the variable
//! `WB_ADAPTER_<ID>_BINARY`, because CI-02 refuses a framework name here.
//!
//! Four steps beyond 10.9: `["hex", path, bytes]` writes a file that is not text,
//! `["wait", file]` waits until the test makes the file, `["child", file]` starts a sleeping child
//! in its own group and writes its pid to the file (with `"stdout"` as third item the child keeps
//! the pipe of the worker open), and `["at", path, offset, text]` puts the text
//! at that offset of a file, after newlines, so that a large file needs no large prompt. The paths
//! of `file`, `link`, `evidence` and the others are below `out/`; an absolute path stays itself.
//!
//! `ponytail:` SIGTERM is not ignored: the daemon sends only SIGKILL (contract 10.6).

use std::io::Write as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio, exit};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;
use wb_proto::Message as _;
use wb_proto::pb;
use wb_proto::pb::platform_event::Payload;
use wb_proto::pb::worker_ipc::Frame;

const PREFIX: &str = "wb-fake-worker: ";
const MAX_SLEEP: Duration = Duration::from_secs(600);
const SWAP_LIMIT: Duration = Duration::from_secs(60);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        // The daemon asks the worker that it starts for its version (WB-010 part C, 1.5).
        ["--version"] => println!("wb-worker {}", env!("CARGO_PKG_VERSION")),
        ["--capabilities"] => capabilities(),
        // As `wb-worker run`, whose id and test switches this program only accepts.
        ["run", rest @ ..] if rest.is_empty() || rest[0].starts_with("--") => run(),
        // It checks nothing: the probe of the daemon passes.
        ["--self-check", ..] => {}
        ["sleeper", _] => std::thread::sleep(MAX_SLEEP),
        ["swap-parent", path, target, pid_file] => {
            // Its child has another parent once this process is gone.
            let child = own_group(&["swap-child", path, target], true, Stdio::null());
            std::fs::write(pid_file, child.to_string()).expect("the pid file");
        }
        ["swap-child", path, target] => swap(Path::new(path), Path::new(target)),
        _ => exit(2),
    }
}

/// This program in its own group, never waited for: it is meant to outlive the caller.
fn own_group(args: &[&str], empty_environment: bool, stdout: Stdio) -> u32 {
    let mut command = Command::new(std::env::current_exe().expect("the path"));
    if empty_environment {
        command.env_clear();
    }
    command
        .args(args)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(Stdio::null())
        .spawn()
        .expect("a child")
        .id()
}

fn unhex(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("hex"))
        .collect()
}

fn adapter_id() -> String {
    std::env::vars()
        .find_map(|(name, _)| {
            let id = name.strip_prefix("WB_ADAPTER_")?.strip_suffix("_BINARY")?;
            Some(id.to_ascii_lowercase().replace('_', "-"))
        })
        .unwrap_or_else(|| exit(2))
}

fn capabilities() {
    let now = time::OffsetDateTime::now_utc();
    let checked = format!(
        "{}T{:02}:{:02}:00.000000Z",
        now.date(),
        now.hour(),
        now.minute()
    );
    println!(
        "{}",
        json!({"adapters": [{
            "frameworkId": adapter_id(), "implementation": "acp", "protocol": "fake",
            "status": "healthy", "capabilities": [], "credentialModes": ["api-key"],
            "repoConfigPaths": [".claude/", ".mcp.json", "CLAUDE.md", "CLAUDE.local.md",
                "AGENTS.md"],
            "checkedAt": checked,
        }]})
    );
}

fn swap(path: &Path, target: &Path) {
    let content = std::fs::read(path).unwrap_or_default();
    let next = path.with_extension("next");
    let start = Instant::now();
    while start.elapsed() < SWAP_LIMIT {
        // Errors are expected: the daemon deletes the workspace under this process.
        let _ = std::os::unix::fs::symlink(target, &next);
        let _ = std::fs::rename(&next, path);
        let _ = std::fs::write(&next, &content);
        let _ = std::fs::rename(&next, path);
    }
}

fn read_frame(from: &mut impl std::io::Read) -> Option<Frame> {
    let mut length = [0; 4];
    from.read_exact(&mut length).ok()?;
    let mut body = vec![0; u32::from_be_bytes(length) as usize];
    from.read_exact(&mut body).ok()?;
    pb::WorkerIpc::decode(body.as_slice()).ok()?.frame
}

/// Without the daemon there is nothing to do: exit 20, as the product worker.
fn send(bytes: &[u8]) {
    let mut out = std::io::stdout().lock();
    if out.write_all(bytes).and_then(|()| out.flush()).is_err() {
        exit(20);
    }
}

fn send_frame(frame: Frame) {
    let body = pb::WorkerIpc { frame: Some(frame) }.encode_to_vec();
    let mut bytes = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
    bytes.extend(body);
    send(&bytes);
}

struct Worker {
    start: pb::IpcStart,
    sequence: u64,
    out: PathBuf,
}

impl Worker {
    /// The next correct event of `kind`, with the fields of `changes` replaced.
    fn event(&mut self, kind: &str, changes: &Value) {
        let start = &self.start;
        let input = start.input.as_ref().expect("the input");
        self.sequence += 1;
        let text = |key: &str, correct: &str| match changes[key].as_str() {
            Some("other") => Uuid::now_v7().to_string(),
            Some(value) => value.to_owned(),
            None => correct.to_owned(),
        };
        let field = |key: &str, correct: &str| match changes[key].as_str() {
            Some(value) => value.to_owned(),
            None => correct.to_owned(),
        };
        let number = |key: &str, correct: u64| changes[key].as_u64().unwrap_or(correct);
        let (event_type, payload) = match kind {
            "execution.started" => (
                pb::EventType::ExecutionStarted,
                Payload::ExecutionStarted(pb::ExecutionStartedPayload {
                    framework_id: adapter_id(),
                    adapter_version: "1.0.0".to_owned(),
                    credential_mode: "api-key".to_owned(),
                }),
            ),
            "execution.failed" => (
                pb::EventType::ExecutionFailed,
                Payload::ExecutionFailed(pb::ExecutionFailedPayload {
                    error: Some(pb::ErrorInfo {
                        code: "framework.crashed".to_owned(),
                        message: field("message", "the fake run failed"),
                    }),
                    ..Default::default()
                }),
            ),
            "execution.completed" => (
                pb::EventType::ExecutionCompleted,
                Payload::ExecutionCompleted(pb::ExecutionCompletedPayload {
                    output: Some(
                        serde_json::from_value(json!({"text": field("output", "done")}))
                            .expect("a Value"),
                    ),
                    usage: Some(pb::ResourceUsage {
                        attribution: "unavailable".to_owned(),
                        ..Default::default()
                    }),
                }),
            ),
            "execution.progress" => (
                pb::EventType::ExecutionProgress,
                Payload::ExecutionProgress(pb::ExecutionProgressPayload {
                    kind: "turn".to_owned(),
                    turns: Some(u32::try_from(self.sequence).unwrap_or(u32::MAX)),
                    ..Default::default()
                }),
            ),
            "agent.tool_call" => (
                pb::EventType::AgentToolCall,
                Payload::AgentToolCall(pb::AgentToolCallPayload {
                    tool_name: "fs.read".to_owned(),
                    arguments_excerpt: field("arguments", "a"),
                    result_excerpt: field("result", "ok"),
                    policy_decision: "allowed".to_owned(),
                    outcome: "completed".to_owned(),
                    duration_ms: 1,
                    ..Default::default()
                }),
            ),
            "evidence.created" => (
                pb::EventType::EvidenceCreated,
                Payload::EvidenceCreated(pb::EvidenceCreatedPayload {
                    logical_path: field("logicalPath", ""),
                    sha256: field("sha256", ""),
                    size_bytes: number("sizeBytes", 0),
                    media_type: "text/plain".to_owned(),
                }),
            ),
            // A type of the daemon's stream, which no worker may send.
            "task.accepted" => (
                pb::EventType::TaskAccepted,
                Payload::TaskAccepted(pb::TaskAcceptedPayload {
                    command_id: Uuid::now_v7().to_string(),
                }),
            ),
            other => panic!("no such event in this program: {other}"),
        };
        let execution = input.execution_id.clone();
        let of_agent = kind.starts_with("agent.") || kind == "execution.progress";
        let mut event = pb::PlatformEvent {
            event_id: Uuid::now_v7().to_string(),
            event_type: event_type.into(),
            schema_version: 1,
            organization_id: text("organizationId", &start.organization_id),
            workspace_id: Some(text("workspaceId", &start.workspace_id)),
            project_id: Some(text("projectId", &start.project_id)),
            workflow_run_id: Some(start.correlation_id.clone()),
            task_id: Some(input.task_id.clone()),
            execution_id: Some(execution.clone()),
            node_id: Some(text("nodeId", &start.node_id)),
            worker_id: Some(start.worker_id.clone()),
            stream_id: start.stream_id.clone(),
            sequence: number("sequence", self.sequence),
            fence: Some(number("fence", input.fence)),
            source: Some(pb::EventSource {
                r#type: if of_agent { "agent" } else { "worker" }.to_owned(),
                id: if of_agent {
                    execution
                } else {
                    start.worker_id.clone()
                },
            }),
            correlation_id: text("correlationId", &start.correlation_id),
            payload: Some(payload),
            ..Default::default()
        };
        let now = std::time::UNIX_EPOCH.elapsed().expect("a clock").as_secs();
        event.occurred_at.get_or_insert_default().seconds = now.cast_signed();
        send_frame(Frame::Event(event));
    }

    /// `EVIDENCE_CREATED` with the true hash. A FIFO is not opened: it gets the hash of nothing.
    fn evidence(&mut self, path: &str) {
        let at = self.out.join(path);
        let bytes = if std::fs::metadata(&at).is_ok_and(|m| m.is_file()) {
            std::fs::read(&at).expect("the evidence")
        } else {
            Vec::new()
        };
        let hash: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        self.event(
            "evidence.created",
            &json!({"logicalPath": path, "sha256": hash, "sizeBytes": bytes.len()}),
        );
    }

    fn file(&self, path: &str, content: &[u8]) {
        let at = self.out.join(path);
        std::fs::create_dir_all(at.parent().expect("a parent")).expect("mkdir");
        std::fs::write(at, content).expect("write");
    }
}

fn run() {
    // Before anything is opened here. The listing has a descriptor of its own, which is closed
    // before each number is looked at again.
    let listed: Vec<u32> = std::fs::read_dir("/dev/fd")
        .expect("/dev/fd")
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .collect();
    let descriptors: Vec<u32> = listed
        .into_iter()
        .filter(|n| *n > 2 && std::fs::metadata(format!("/dev/fd/{n}")).is_ok())
        .collect();

    send_frame(Frame::Hello(pb::IpcHello {
        ipc_version: 1,
        build_version: "fake".to_owned(),
        pid: std::process::id(),
    }));
    let Some(Frame::Start(start)) = read_frame(&mut std::io::stdin().lock()) else {
        exit(31);
    };
    let input = start.input.as_ref().expect("the input");
    let script = input
        .prompt
        .lines()
        .find_map(|line| line.strip_prefix(PREFIX))
        .expect("a script line");
    let steps: Vec<Value> = serde_json::from_str(script).expect("a JSON array");
    let out = Path::new(&input.workspace_path).join("out");
    let ignore = Arc::new(AtomicBool::new(false));
    let ignored = ignore.clone();
    std::thread::spawn(move || {
        loop {
            let frame = read_frame(&mut std::io::stdin().lock());
            if ignored.load(Ordering::SeqCst) {
                if frame.is_none() {
                    break;
                }
                continue;
            }
            match frame {
                Some(Frame::Cancel(_)) => exit(11),
                Some(_) => {}
                None => exit(20),
            }
        }
    });
    let mut worker = Worker {
        start,
        sequence: 0,
        out,
    };
    for step in &steps {
        let text = |i: usize| step[i].as_str().expect("a string");
        match text(0) {
            "event" => worker.event(text(1), &step[2]),
            "raw" => send(&unhex(text(1))),
            "length" => {
                let n = u32::try_from(step[1].as_u64().expect("a number")).expect("u32");
                send(&n.to_be_bytes());
            }
            "log" => {
                for part in step[1].as_array().expect("parts") {
                    let mut err = std::io::stderr();
                    let _ = err.write_all(part.as_str().expect("a part").as_bytes());
                    let _ = err.flush();
                }
            }
            "file" => worker.file(text(1), text(2).as_bytes()),
            "hex" => worker.file(text(1), &unhex(text(2))),
            "at" => {
                let path = worker.out.join(text(1));
                let mut content = std::fs::read(&path).unwrap_or_default();
                let offset = usize::try_from(step[2].as_u64().expect("an offset")).expect("usize");
                assert!(offset >= content.len(), "offsets grow");
                content.resize(offset, b'\n');
                content.extend_from_slice(text(3).as_bytes());
                worker.file(text(1), &content);
            }
            "link" => {
                std::os::unix::fs::symlink(text(2), worker.out.join(text(1))).expect("symlink");
            }
            "hardlink" => {
                std::fs::hard_link(text(2), worker.out.join(text(1))).expect("hard link");
            }
            "fifo" => {
                let made = Command::new("mkfifo")
                    .arg(worker.out.join(text(1)))
                    .status();
                assert!(made.expect("mkfifo").success());
            }
            "fds" => {
                let list: Vec<String> = descriptors.iter().map(u32::to_string).collect();
                worker.file("fds", list.join(" ").as_bytes());
            }
            "evidence" => worker.evidence(text(1)),
            "swap" => {
                // The workspace is `<data>/work/<name>`; the pid file is next to `<data>`.
                let data = worker.out.ancestors().nth(3).expect("the data directory");
                let pid_file = data.parent().expect("its parent").join("swap.pid");
                let done = Command::new(std::env::current_exe().expect("the path"))
                    .arg("swap-parent")
                    .arg(worker.out.join(text(1)))
                    .arg(text(2))
                    .arg(pid_file)
                    .status();
                assert!(done.expect("the swapper").success());
            }
            "flood" => {
                for _ in 0..step[1].as_u64().expect("a number") {
                    worker.event("execution.progress", &Value::Null);
                }
            }
            "success" => {
                worker.file("result.json", b"{\"text\":\"done\"}");
                worker.file("transcript.ndjson", b"{\"type\":\"result\"}\n");
                worker.evidence("result.json");
                worker.evidence("transcript.ndjson");
                worker.event("execution.completed", &Value::Null);
            }
            "ignore" => ignore.store(true, Ordering::SeqCst),
            "wait" => {
                let start = Instant::now();
                while !Path::new(text(1)).exists() && start.elapsed() < MAX_SLEEP {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            "child" => {
                let stdout = if step[2] == "stdout" {
                    Stdio::inherit()
                } else {
                    Stdio::null()
                };
                let child = own_group(&["sleeper", "child"], false, stdout);
                std::fs::write(text(1), child.to_string()).expect("the pid file");
            }
            // Runs a program to its end (10C-09): stdout is the pipe to the daemon.
            "run" => {
                let args = step.as_array().expect("a step")[2..].iter();
                let done = Command::new(text(1))
                    .args(args.map(|a| a.as_str().expect("a string")))
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .status();
                assert!(done.expect("a program").success(), "{}", text(1));
            }
            "sleep" => std::thread::sleep(MAX_SLEEP),
            "exit" => exit(i32::try_from(step[1].as_i64().expect("a code")).expect("i32")),
            "abort" => std::process::abort(),
            other => panic!("no such step: {other}"),
        }
    }
}
