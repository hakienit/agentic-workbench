//! One run, `wb-worker run` (docs/specs/WB-010-tasks.md 2.3): `Hello`, `Start`, the sandbox
//! self-check, the checks before the adapter, the agent, evidence, the final event.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;
use wb_domain::adapter::{
    Access, AgentError, AgentExecutionInput, AgentExecutionOutput, Effect, Permission, ResourceKind,
};
use wb_domain::error::ErrorCode;
use wb_domain::event::{
    EventPayload, EvidenceCreatedPayload, ExecutionCancelledPayload, ExecutionCompletedPayload,
    ExecutionError, ExecutionFailedPayload, ExecutionStartedPayload, OutputStatus, SourceType,
};
use wb_domain::policy::{PolicySnapshot, ShellMode};
use wb_domain::values::{AgentFrameworkId, CredentialMode, IsolationProfile};
use wb_proto::pb;

use crate::adapter::{AgentExecutionContext, AgentFrameworkAdapter};
use crate::artifacts::{Evidence, OutDir, RESULT, Transcript};
use crate::events::{EventSink, Events, Out, Refused};
use crate::failpoint::Switches;
use crate::harden::Before;
use crate::ipc::{self, Frame, FrameError, IPC_VERSION, Start};
use crate::process::{self, AgentSpawner, Control, Reason};
use crate::redact::Redactor;
use crate::self_check::{MEMORY_EVENTS, Rules};
use crate::{log, relay, self_check};

const COMPLETED: i32 = 0;
const FAILED: i32 = 10;
const CANCELLED: i32 = 11;
const REFUSED: i32 = 12;
const DAEMON_GONE: i32 = 20;
pub const SANDBOX: i32 = 30;
const PROTOCOL: i32 = 31;
/// The file size limit of the probe of a container, which has no snapshot (D 1.5).
const PROBE_FILE_BYTES: u64 = 1 << 20;

pub type Frames = mpsc::Receiver<Result<Frame, FrameError>>;

fn error(code: ErrorCode, message: &str) -> AgentError {
    AgentError {
        code,
        message: message.to_owned(),
        retryable: false,
    }
}

fn invalid(message: &str) -> AgentError {
    error(ErrorCode::InputInvalid, message)
}

/// What `main` knows before the first frame.
#[derive(Debug, Default, Clone)]
pub struct Launch {
    /// `--id`: the worker of `Start` must be this one.
    pub worker_id: Option<String>,
    pub switches: Switches,
    pub before: Before,
    /// `--self-check`: the probe of the daemon instead of a run.
    pub probe: bool,
    /// `--container`: the probe is that of the `container` profile.
    pub container: bool,
}

/// The rules of the profile that the snapshot names, and of no other.
fn rules(snapshot: &PolicySnapshot) -> Rules<'_> {
    let deny = &snapshot.filesystem.deny;
    match snapshot.isolation {
        IsolationProfile::Process => Rules::Process { deny },
        IsolationProfile::Container => Rules::Container {
            deny,
            max_file_bytes: snapshot.limits.max_file_bytes,
            probe: false,
        },
    }
}

/// The checks of the probe over the targets of its frame. The error is the name of the item.
fn probed(start: &pb::IpcStart, launch: &Launch) -> Result<(), &'static str> {
    let rules = if launch.container {
        Rules::Container {
            deny: &[],
            max_file_bytes: PROBE_FILE_BYTES,
            probe: true,
        }
    } else {
        Rules::Probe
    };
    self_check::run(
        &start.sandbox_check_paths,
        &start.sandbox_check_address,
        rules,
        &launch.switches,
        launch.before,
    )
}

/// What the probe of a container prints when everything passed: one line. That of `process` prints
/// nothing. `read` reads a file of the own cgroup.
fn probe_line(
    container: bool,
    read: impl Fn(&str) -> Option<String>,
) -> Result<Option<String>, &'static str> {
    if !container {
        return Ok(None);
    }
    let line = self_check::cgroup_line(read).ok_or("cgroup_limits")?;
    Ok(Some(line + "\n"))
}

impl Launch {
    /// Without `--id` every worker is this one.
    fn is_for(&self, worker: &str) -> bool {
        self.worker_id.as_ref().is_none_or(|id| id == worker)
    }
}

/// Returns the exit code of 04 section 11. `out` still has to be drained by the caller.
pub async fn run<A: AgentFrameworkAdapter>(
    mut frames: Frames,
    out: Out,
    select: impl FnOnce(&AgentFrameworkId) -> Option<A>,
    redactor: Arc<Redactor>,
    launch: Launch,
) -> i32 {
    if launch.probe {
        return probe(frames, out, &launch).await;
    }
    let hello = Frame::Hello(pb::IpcHello {
        ipc_version: IPC_VERSION,
        build_version: env!("CARGO_PKG_VERSION").to_owned(),
        pid: std::process::id(),
    });
    if out.send(Some(ipc::encode_frame(hello))).await.is_err() {
        return DAEMON_GONE;
    }
    let start = match frames.recv().await {
        Some(Ok(Frame::Start(start))) => start,
        Some(Err(FrameError::Eof)) | None => return DAEMON_GONE,
        Some(_) => {
            log("the first frame is not a Start");
            return PROTOCOL;
        }
    };
    let start = match ipc::parse_start(start) {
        Ok(start) => start,
        Err(field) => {
            log(&format!("Start: {field} is missing or malformed"));
            return PROTOCOL;
        }
    };
    if !launch.is_for(&start.ids.worker.to_string()) {
        log("Start is for another worker");
        return PROTOCOL;
    }
    let control = Control::new(start.grace, start.kill_grace);
    let listener = tokio::spawn(listen(frames, control.clone()));
    let code = execute(start, control, out, select, redactor, &launch).await;
    listener.abort();
    code
}

/// `--self-check` (docs/specs/WB-010-tasks-c.md 1.5): one `Start` that holds the version, the
/// worker id and the targets, and no snapshot, so it is not parsed as that of a run. No frame goes
/// back; the answer is the exit code, and in a container one line before it.
async fn probe(mut frames: Frames, out: Out, launch: &Launch) -> i32 {
    let start = match frames.recv().await {
        Some(Ok(Frame::Start(start)))
            if start.ipc_version == IPC_VERSION && launch.is_for(&start.worker_id) =>
        {
            start
        }
        _ => {
            log("the probe needs a Start of this version for this worker");
            return PROTOCOL;
        }
    };
    let read = |name: &str| std::fs::read_to_string(Path::new("/sys/fs/cgroup").join(name)).ok();
    match probed(&start, launch).and_then(|()| probe_line(launch.container, read)) {
        Ok(None) => COMPLETED,
        // Through the writer: it holds stdout.
        Ok(Some(line)) => match out.send(Some(line.into_bytes())).await {
            Ok(()) => COMPLETED,
            Err(_) => DAEMON_GONE,
        },
        Err(why) => {
            log(&format!("sandbox self-check: {why}"));
            SANDBOX
        }
    }
}

/// From a `Start` whose envelope can be built to the final event.
async fn execute<A: AgentFrameworkAdapter>(
    start: Start,
    control: Arc<Control>,
    out: Out,
    select: impl FnOnce(&AgentFrameworkId) -> Option<A>,
    redactor: Arc<Redactor>,
    launch: &Launch,
) -> i32 {
    let events = Arc::new(Events::new(start.ids, redactor.clone(), out));
    // Before the self-check, which takes the denied paths from the snapshot.
    let snapshot = match verified(&start) {
        Ok(snapshot) => snapshot,
        Err(e) => {
            failed(&events, &e).await;
            return REFUSED;
        }
    };
    let checked = self_check::run(
        &start.sandbox_check_paths,
        &start.sandbox_check_address,
        rules(&snapshot),
        &launch.switches,
        launch.before,
    );
    if let Err(why) = checked {
        log(&format!("sandbox self-check: {why}"));
        return SANDBOX;
    }

    let checked = check(&start, &snapshot).and_then(|input| {
        let adapter = select(&input.agent_definition.framework_id)
            .ok_or_else(|| invalid("no adapter for this framework"))?;
        adapter.validate(&input)?;
        Ok((input, adapter))
    });
    let (input, adapter) = match checked {
        Ok(checked) => checked,
        Err(e) => {
            failed(&events, &e).await;
            return REFUSED;
        }
    };

    // The deadline counts from here: what came before takes no time worth counting.
    let deadline = tokio::spawn({
        let control = control.clone();
        let timeout = Duration::from_millis(input.timeout_ms);
        async move {
            tokio::time::sleep(timeout).await;
            control.request(Reason::Timeout, control.grace, control.kill_grace);
        }
    });
    let max_bytes = snapshot.limits.max_artifact_bytes;
    let workspace = OutDir::open(&start.workspace.join("out")).and_then(|out_dir| {
        Transcript::create(&start.workspace.join("run"), max_bytes).map(|t| (out_dir, t))
    });
    let Ok((out_dir, transcript)) = workspace else {
        failed(
            &events,
            &error(
                ErrorCode::SandboxSetupFailed,
                "the workspace of the attempt cannot be opened",
            ),
        )
        .await;
        return FAILED;
    };
    let transcript = Arc::new(Mutex::new(transcript));
    // Empty without a sandbox: there is then nothing to relay.
    let socket = start.workspace.join("run/proxy.sock");
    let url = &start.egress_proxy_url;
    if !url.is_empty() && relay::start(url, socket).is_err() {
        let why = "the relay to the egress proxy cannot be started";
        failed(&events, &error(ErrorCode::RuntimeUnavailable, why)).await;
        return FAILED;
    }
    let execution = input.execution_id;
    let _ = events
        .runtime(EventPayload::ExecutionStarted(ExecutionStartedPayload {
            framework_id: adapter.framework_id(),
            adapter_version: env!("CARGO_PKG_VERSION").to_owned(),
            credential_mode: input.credential_mode,
        }))
        .await;

    let context = AgentExecutionContext {
        events: EventSink::new(events.clone()),
        spawner: AgentSpawner {
            workspace: start.workspace.clone(),
            egress_proxy_url: start.egress_proxy_url.clone(),
            control: control.clone(),
            transcript: transcript.clone(),
            redactor: redactor.clone(),
            used: AtomicBool::new(false),
        },
        cancel: control.cancelled(),
        tool_timeout: Duration::from_secs(snapshot.limits.tool_call_timeout_seconds),
        max_events: snapshot.limits.max_events,
        max_event_bytes: snapshot.limits.max_event_bytes,
    };
    let mut cancelled = control.cancelled();
    let output = {
        let cancel = async {
            if cancelled.wait_for(|c| *c).await.is_ok() {
                let _ = adapter.cancel(execution).await;
            }
            std::future::pending::<AgentExecutionOutput>().await
        };
        tokio::select! {
            output = adapter.execute(input, context) => output,
            output = cancel => output,
        }
    };
    // From here on a `Cancel` changes nothing, and no process of the group is left to write.
    control.claim_output();
    control.kill_group();
    // In the sandbox also what left the group.
    process::kill_and_collect();

    let events_of_memory = || std::fs::read_to_string(MEMORY_EVENTS);
    let memory = memory_hit(snapshot.isolation, &launch.switches, events_of_memory);
    let end = decide(control.reason(), &output, memory);
    let result = result_file(&end, &output, &redactor);
    let stop = {
        let control = control.clone();
        move || control.stop_overdue()
    };
    let redactor = redactor.clone();
    let evidence = scan(out_dir, result, transcript, redactor, max_bytes, stop).await;
    // Only now: the run's own deadline bounds the scan too.
    deadline.abort();
    let result_sha256 = evidence
        .iter()
        .find(|e| e.logical_path == RESULT)
        .map(|e| e.sha256.clone());
    for file in evidence {
        let Evidence {
            logical_path,
            sha256,
            size,
            media_type,
        } = file;
        let _ = events
            .runtime(EventPayload::EvidenceCreated(EvidenceCreatedPayload {
                logical_path,
                sha256,
                size_bytes: size,
                media_type: media_type.to_owned(),
            }))
            .await;
    }
    finish(&events, execution, end, output, result_sha256).await
}

/// The evidence, gathered off the one runtime thread: `Cancel` and the end of stdin are heard while
/// it runs.
async fn scan(
    out: OutDir,
    result: Vec<u8>,
    transcript: Arc<Mutex<Transcript>>,
    redactor: Arc<Redactor>,
    max_bytes: u64,
    stop: impl Fn() -> bool + Send + 'static,
) -> Vec<Evidence> {
    let scan = tokio::task::spawn_blocking(move || {
        let mut transcript = transcript.lock().unwrap_or_else(PoisonError::into_inner);
        out.collect(&result, &mut transcript, &redactor, max_bytes, &stop)
    });
    // It can only fail by a panic, and that ends the process in the hook.
    scan.await.unwrap_or_default()
}

/// What the daemon says after `Start`. An end of the pipe or a bad frame ends the process at once.
async fn listen(mut frames: Frames, control: Arc<Control>) {
    let code = loop {
        match frames.recv().await {
            Some(Ok(Frame::Cancel(cancel))) => match ipc::parse_cancel(&cancel) {
                Some((reason, grace, kill_grace)) => control.request(reason, grace, kill_grace),
                None => break PROTOCOL,
            },
            // Approval is M5.
            Some(Ok(Frame::ResolveApproval(_))) => {}
            Some(Err(FrameError::Eof)) | None => break DAEMON_GONE,
            Some(_) => break PROTOCOL,
        }
    };
    process::kill_live_group();
    std::process::exit(code);
}

/// The snapshot of `Start`, if it is the one that its hash names.
fn verified(start: &Start) -> Result<PolicySnapshot, AgentError> {
    let snapshot = PolicySnapshot::from_json(&start.policy_snapshot)
        .map_err(|_| invalid("the policy snapshot is not valid"))?;
    if snapshot.hash != start.policy_snapshot_hash || !snapshot.hash_matches() {
        return Err(invalid("the hash of the policy snapshot does not match"));
    }
    Ok(snapshot)
}

/// The checks before the adapter (2.3 step 4). The messages are fixed: none quotes the input.
fn check(start: &Start, snapshot: &PolicySnapshot) -> Result<AgentExecutionInput, AgentError> {
    // Never the message of serde: it can quote the input.
    let input: AgentExecutionInput = serde_json::to_value(&start.input)
        .and_then(serde_json::from_value)
        .map_err(|_| invalid("the input does not parse"))?;
    if input.policy_snapshot_id != snapshot.id || input.credential_mode != snapshot.credential.mode
    {
        return Err(invalid("the input does not match the policy snapshot"));
    }
    if snapshot.shell.mode == ShellMode::Approval {
        return Err(error(
            ErrorCode::PolicyUnsupported,
            "shell approval is not supported",
        ));
    }
    if snapshot.credential.mode == CredentialMode::CliLogin {
        return Err(error(
            ErrorCode::PolicyUnsupported,
            "cli-login is not supported",
        ));
    }
    if !input.tools.iter().all(|t| tool_allowed(snapshot, &t.name)) {
        return Err(invalid("a tool is not allowed by the policy snapshot"));
    }
    let wall_clock = snapshot.limits.wall_clock_seconds;
    if input.timeout_ms > wall_clock.saturating_mul(1000) {
        return Err(invalid(
            "timeoutMs is above the wall clock limit of the policy snapshot",
        ));
    }
    let all = &input.permissions;
    if !all
        .iter()
        .all(|p| covered(snapshot, &start.workspace, all, p))
    {
        return Err(invalid(
            "a permission is not allowed by the policy snapshot",
        ));
    }
    Ok(input)
}

fn tool_allowed(snapshot: &PolicySnapshot, name: &str) -> bool {
    let tools = &snapshot.tools;
    tools.allow.iter().any(|t| t == name)
        && !tools.deny.iter().any(|t| t == name)
        && (name != "agent.delegate" || snapshot.subagents.allowed)
        && (name != "shell.exec" || snapshot.shell.mode != ShellMode::Deny)
}

/// The subset check of docs/specs/WB-010-tasks.md 2.3 step 4, over the projection of 08 section 3:
/// what is not named there is refused. It follows no link; the sandbox enforces `filesystem.deny`.
fn covered(
    snapshot: &PolicySnapshot,
    workspace: &Path,
    all: &[Permission],
    p: &Permission,
) -> bool {
    // It only narrows.
    if p.effect == Effect::Deny {
        return true;
    }
    let target = p.target.as_str();
    match p.resource {
        ResourceKind::Tool => p.access == Access::Use && tool_allowed(snapshot, target),
        ResourceKind::Shell => {
            // An argument with a space would read as two words: `["echo", "a b"]` is not `echo a b`.
            let written = |argv: &Vec<String>| {
                argv.iter().all(|word| !word.contains(' ')) && argv.join(" ") == target
            };
            p.access == Access::Execute
                && snapshot.shell.mode != ShellMode::Deny
                && snapshot.shell.allow.iter().any(written)
        }
        ResourceKind::Network => {
            let is_target = |host: &str, port: &u16| format!("{host}:{port}") == target;
            p.access == Access::Connect
                && snapshot
                    .network
                    .allow
                    .iter()
                    .any(|a| a.ports.iter().any(|port| is_target(&a.host, port)))
        }
        ResourceKind::Filesystem => file_covered(snapshot, workspace, all, p),
        ResourceKind::Secret => false,
    }
}

/// A relative target is inside the workspace, which is `rw`; an absolute one is a `readOnly` entry.
/// Both are subject to the deny rule, on whole path segments.
fn file_covered(
    snapshot: &PolicySnapshot,
    workspace: &Path,
    all: &[Permission],
    p: &Permission,
) -> bool {
    let target = p.target.as_str();
    let fs = &snapshot.filesystem;
    let path = if target.starts_with('/') {
        if p.access != Access::Read || !fs.read_only.iter().any(|r| r == target) {
            return false;
        }
        PathBuf::from(target)
    } else {
        let inside = !target.starts_with('~') && target.split('/').all(|s| s != "..");
        if !matches!(p.access, Access::Read | Access::Write) || !inside {
            return false;
        }
        // Up to the first pattern segment.
        let fixed = target.split('/').take_while(|s| !s.contains(['*', '?']));
        fixed.fold(workspace.to_path_buf(), |path, s| path.join(s))
    };
    let narrowed = |entry: &str| {
        all.iter().any(|d| {
            d.resource == ResourceKind::Filesystem
                && d.effect == Effect::Deny
                && d.access == p.access
                && d.target == entry
        })
    };
    fs.deny.iter().all(|entry| {
        // Equal to the path or above it: refused. Below it: only next to its own `deny` rule.
        !path.starts_with(entry) && (!Path::new(entry).starts_with(&path) || narrowed(entry))
    })
}

/// How the run ends.
enum End {
    Completed(Value),
    Failed(AgentError),
    Cancelled,
}

/// Whether the memory limit of a container killed a process, the worker being alive (D 1.6). Always
/// no for `process`, where the daemon reads it. `None`: it cannot be told.
fn memory_hit(
    profile: IsolationProfile,
    switches: &Switches,
    read: impl FnOnce() -> std::io::Result<String>,
) -> Option<bool> {
    if profile != IsolationProfile::Container || switches.skip_self_check {
        return Some(false);
    }
    self_check::out_of_memory(&read().ok()?)
}

/// The table of 2.3. The first reason wins: a cancel or a deadline that came before the agent ended
/// decides, whatever the adapter returned. `memory`: [`memory_hit`].
fn decide(reason: Option<Reason>, output: &AgentExecutionOutput, memory: Option<bool>) -> End {
    match reason {
        Some(Reason::User) => End::Cancelled,
        Some(Reason::Timeout) => End::Failed(error(
            ErrorCode::LimitWallClock,
            "the execution reached its time limit",
        )),
        Some(Reason::Shutdown) => End::Failed(AgentError {
            retryable: true,
            ..error(ErrorCode::NodeShutdown, "the node is shutting down")
        }),
        // Also when the agent reports a success; only a violation goes before it.
        Some(Reason::Output) | None if memory == Some(true) && !violated(output) => {
            End::Failed(error(
                ErrorCode::LimitMemory,
                "the execution reached its memory limit",
            ))
        }
        Some(Reason::Output) | None => match (output.status, &output.error) {
            // No success that nobody can vouch for.
            (OutputStatus::Completed, _) if memory.is_none() => End::Failed(error(
                ErrorCode::SandboxSetupFailed,
                "the memory events of the sandbox cannot be read",
            )),
            (OutputStatus::Completed, _) => {
                End::Completed(output.result.clone().unwrap_or_else(|| json!({})))
            }
            (_, Some(e)) => End::Failed(e.clone()),
            (_, None) => End::Failed(error(
                ErrorCode::FrameworkCrashed,
                "the adapter returned no result and no error",
            )),
        },
    }
}

fn violated(output: &AgentExecutionOutput) -> bool {
    let error = output.error.as_ref();
    error.is_some_and(|e| e.code == ErrorCode::PolicyViolation)
}

/// `out/result.json`. A `policy.violation` of the adapter is always in it, also when a cancel
/// decided the event: the evidence of such a run must not look good.
fn result_file(end: &End, output: &AgentExecutionOutput, redactor: &Redactor) -> Vec<u8> {
    let violation = output
        .error
        .as_ref()
        .filter(|e| e.code == ErrorCode::PolicyViolation);
    let (status, error) = match (violation, end) {
        (Some(e), _) | (None, End::Failed(e)) => (OutputStatus::Failed, Some(e)),
        (None, End::Completed(_)) => (OutputStatus::Completed, None),
        (None, End::Cancelled) => (OutputStatus::Cancelled, None),
    };
    let mut document = json!({"status": status.as_str()});
    if let Some(error) = error {
        document["error"] = json!(error);
    }
    if let Some(result) = &output.result {
        document["result"] = result.clone();
    }
    redactor.json(&mut document);
    document.to_string().into_bytes()
}

async fn failed(events: &Events, e: &AgentError) {
    let _ = events
        .runtime(EventPayload::ExecutionFailed(ExecutionFailedPayload {
            error: ExecutionError {
                code: e.code.as_str().to_owned(),
                message: e.message.clone(),
            },
            worker_spawned: None,
            final_worker_seq: None,
            exit_code: None,
            signal: None,
            reason: None,
        }))
        .await;
}

/// The final event, and the exit code that goes with it.
async fn finish(
    events: &Events,
    execution: wb_domain::ids::AgentExecutionId,
    end: End,
    output: AgentExecutionOutput,
    result_sha256: Option<String>,
) -> i32 {
    match end {
        End::Completed(result) => {
            let completed = |output_value| {
                EventPayload::ExecutionCompleted(ExecutionCompletedPayload {
                    output: output_value,
                    usage: output.usage.clone(),
                })
            };
            let sent = events
                .emit(execution, SourceType::Worker, completed(result))
                .await;
            if sent == Err(Refused::TooLarge) {
                // 03 section 3.2: the whole result is in `result.json`.
                let mut reference = json!({"truncated": true});
                if let Some(sha256) = result_sha256 {
                    reference["evidencePath"] = json!(RESULT);
                    reference["sha256"] = json!(sha256);
                }
                let _ = events.runtime(completed(reference)).await;
            } else if sent.is_err() {
                log("the final event was refused and is not sent");
            }
            COMPLETED
        }
        End::Failed(e) => {
            failed(events, &e).await;
            FAILED
        }
        End::Cancelled => {
            let _ = events
                .runtime(EventPayload::ExecutionCancelled(
                    ExecutionCancelledPayload {
                        confirmed: true,
                        final_worker_seq: None,
                    },
                ))
                .await;
            CANCELLED
        }
    }
}

#[cfg(test)]
mod tests;
