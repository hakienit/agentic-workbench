//! Whole runs in process, with an adapter that starts `/bin/sh` on the prompt. The real adapter and
//! the fake agent are tested from outside (`tests/`).

use std::ffi::OsString;
use std::path::Path;

use sha2::Digest as _;
use wb_domain::adapter::{AdapterHealth, AgentExecutionOutput};
use wb_domain::event::{EventType, PlatformEvent};
use wb_domain::ids::AgentExecutionId;
use wb_domain::policy::Provider;

use super::*;
use crate::adapter::AgentLine;
use crate::ipc::tests::{start, u};
use crate::process::tests::gone;
use crate::testing::{Temp, frames};

const SNAPSHOT: &str = include_str!("../../../wb-domain/tests/fixtures/policy_snapshot.json");

struct Shell;

impl AgentFrameworkAdapter for Shell {
    fn framework_id(&self) -> AgentFrameworkId {
        AgentFrameworkId::parse("test-shell").unwrap()
    }

    fn validate(&self, input: &AgentExecutionInput) -> Result<(), AgentError> {
        match input.prompt.as_str() {
            "refuse" => Err(invalid("the adapter refuses")),
            _ => Ok(()),
        }
    }

    /// The prompt is the script; the last JSON line is the result.
    async fn execute(
        &self,
        input: AgentExecutionInput,
        ctx: AgentExecutionContext,
    ) -> AgentExecutionOutput {
        let args = [OsString::from("-c"), OsString::from(&input.prompt)];
        let spawned = ctx
            .spawner
            .spawn(Path::new("/bin/sh"), &args, &[], Vec::new());
        let mut output = AgentExecutionOutput {
            execution_id: input.execution_id,
            status: OutputStatus::Failed,
            result: None,
            error: Some(error(ErrorCode::FrameworkCrashed, "no line")),
            usage: None,
        };
        let Ok(mut process) = spawned else {
            return output;
        };
        // The limits are each adapter's to hold. This one does, to show that `run` hands them over.
        let mut lines = 0;
        loop {
            match process.next().await {
                AgentLine::Json(value) => {
                    lines += 1;
                    let size = value.to_string().len() as u64;
                    if lines > ctx.max_events || size > ctx.max_event_bytes {
                        process.kill();
                        output.status = OutputStatus::Failed;
                        output.error = Some(error(ErrorCode::LimitOutput, "too much output"));
                        continue;
                    }
                    if value["violation"] == true {
                        process.kill();
                        output.error = Some(error(ErrorCode::PolicyViolation, "a violation"));
                        continue;
                    }
                    output.result = Some(value);
                    output.status = OutputStatus::Completed;
                    output.error = None;
                }
                AgentLine::Garbage => {}
                AgentLine::Eof(_) => return output,
            }
        }
    }

    async fn cancel(&self, _execution_id: AgentExecutionId) -> Result<(), AgentError> {
        Ok(())
    }

    async fn health_check(&self) -> AdapterHealth {
        unreachable!("not asked")
    }
}

struct Attempt {
    temp: Temp,
    start: pb::IpcStart,
    snapshot: PolicySnapshot,
    launch: Launch,
}

fn attempt(script: &str) -> Attempt {
    let temp = Temp::new();
    for dir in ["repo", "home", "tmp", "out", "run"] {
        std::fs::create_dir(temp.path(dir)).unwrap();
    }
    let mut snapshot = PolicySnapshot::from_json(SNAPSHOT.as_bytes()).unwrap();
    snapshot.credential.provider = Provider::Anthropic;
    snapshot.shell.mode = ShellMode::Allowlist;
    snapshot.shell.allow = vec![vec!["echo".into(), "approved".into()]];
    let mut start = start();
    let input = start.input.as_mut().unwrap();
    input.prompt = script.to_owned();
    input.timeout_ms = 60_000;
    input.attempt = 1;
    input.credential_mode = "api-key".into();
    input.workspace_path = temp.path("").display().to_string();
    input.agent_definition = Some(pb::AgentDefinitionSpec {
        version: 1,
        framework_id: "test-shell".into(),
        ..Default::default()
    });
    start.grace_ms = 500;
    start.kill_grace_ms = 600;
    start.sandbox_check_paths = vec![temp.path("no-such-folder/x").display().to_string()];
    start.sandbox_check_address = "127.0.0.1:1".into();
    // A test process is in no sandbox: items 2 to 6 of the self-check are left out, as by a daemon
    // that skips the isolation.
    let switches = Switches {
        skip_self_check: true,
        ..Switches::default()
    };
    let launch = Launch {
        switches,
        ..Launch::default()
    };
    let mut attempt = Attempt {
        temp,
        start,
        snapshot,
        launch,
    };
    attempt.seal();
    attempt
}

struct Ran {
    code: i32,
    /// All frames that went to the daemon.
    frames: usize,
    events: Vec<PlatformEvent>,
}

impl Ran {
    fn types(&self) -> Vec<EventType> {
        self.events
            .iter()
            .map(|e| e.envelope().event_type)
            .collect()
    }

    fn last(&self) -> &EventPayload {
        self.events.last().unwrap().payload()
    }

    fn failure(&self) -> &str {
        let EventPayload::ExecutionFailed(p) = self.last() else {
            panic!("not a failure")
        };
        &p.error.code
    }
}

impl Attempt {
    fn seal(&mut self) {
        self.snapshot = self.snapshot.clone().sealed();
        self.start.policy_snapshot = self.snapshot.to_json();
        self.start.policy_snapshot_hash = self.snapshot.hash.clone();
        let id = self.snapshot.id.to_string();
        self.start.input.as_mut().unwrap().policy_snapshot_id = id;
    }

    /// Sends `Start`, then `cancel` as soon as the file `out/ready` stands.
    async fn run(&self, cancel: Option<&str>) -> Ran {
        let (send, received) = mpsc::channel(8);
        let (out, mut written) = mpsc::channel(1024);
        send.send(Ok(Frame::Start(self.start.clone())))
            .await
            .unwrap();
        let redactor = Arc::new(Redactor::new(None));
        let select = |_: &AgentFrameworkId| Some(Shell);
        let run = run(received, out, select, redactor, self.launch.clone());
        let cancelling = async {
            if let Some(reason) = cancel {
                while !self.temp.path("out/ready").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                let frame = pb::IpcCancel {
                    reason: reason.into(),
                    grace_ms: self.start.grace_ms,
                    kill_grace_ms: self.start.kill_grace_ms,
                };
                send.send(Ok(Frame::Cancel(frame))).await.unwrap();
            }
            // The sender stays: an end of the pipe ends the process.
            std::future::pending::<i32>().await
        };
        let code = tokio::select! {
            code = run => code,
            code = cancelling => code,
        };
        let mut sent = Vec::new();
        while let Ok(frame) = written.try_recv() {
            sent.push(frame);
        }
        let count = sent.len();
        let (again, mut written) = mpsc::channel(count.max(1));
        for frame in sent {
            again.try_send(frame).unwrap();
        }
        Ran {
            code,
            frames: count,
            events: frames(&mut written),
        }
    }

    fn result_file(&self) -> Value {
        let text = std::fs::read(self.temp.path("out/result.json")).unwrap();
        serde_json::from_slice(&text).unwrap()
    }
}

use EventType::{
    EvidenceCreated, ExecutionCancelled, ExecutionCompleted, ExecutionFailed, ExecutionStarted,
};

#[tokio::test]
async fn a_run_that_completes_reports_evidence_before_the_final_event() {
    let a = attempt(r#"echo '{"text":"done"}'"#);
    let ran = a.run(None).await;
    assert_eq!(ran.code, COMPLETED);
    assert_eq!(
        ran.types(),
        [
            ExecutionStarted,
            EvidenceCreated,
            EvidenceCreated,
            ExecutionCompleted
        ]
    );
    let numbers: Vec<_> = ran.events.iter().map(|e| e.envelope().sequence).collect();
    assert_eq!(numbers, [1, 2, 3, 4]);
    let EventPayload::ExecutionCompleted(p) = ran.last() else {
        panic!()
    };
    assert_eq!(p.output["text"], "done");
    assert_eq!(a.result_file()["status"], "completed");
}

#[tokio::test]
async fn the_final_event_comes_also_when_out_was_deleted() {
    let a = attempt(r#"rm -rf ../out; echo '{"text":"done"}'"#);
    let ran = a.run(None).await;
    assert_eq!(ran.code, COMPLETED);
    assert_eq!(ran.types(), [ExecutionStarted, ExecutionCompleted]);
}

#[tokio::test]
async fn an_output_above_64_kib_becomes_a_reference_to_result_json() {
    let a = attempt(r#"printf '{"text":"%070000d"}\n' 0"#);
    let ran = a.run(None).await;
    assert_eq!(ran.code, COMPLETED);
    let EventPayload::ExecutionCompleted(p) = ran.last() else {
        panic!()
    };
    let EventPayload::EvidenceCreated(result) = ran.events[1].payload() else {
        panic!()
    };
    assert_eq!(result.logical_path, "result.json");
    // The hash is in `EVIDENCE_CREATED` only: the reference has no `sha256` key.
    let file = std::fs::read(a.temp.path("out/result.json")).unwrap();
    let hex: String = sha2::Sha256::digest(&file)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(result.sha256, hex);
    assert_eq!(
        p.output,
        json!({"evidencePath": "result.json", "truncated": true})
    );
    assert_eq!(
        a.result_file()["result"]["text"].as_str().unwrap().len(),
        70000
    );
}

#[tokio::test]
async fn an_output_below_64_kib_is_sent_whole() {
    let a = attempt(r#"printf '{"text":"%060000d"}\n' 0"#);
    let ran = a.run(None).await;
    let EventPayload::ExecutionCompleted(p) = ran.last() else {
        panic!()
    };
    assert_eq!(p.output["text"].as_str().unwrap().len(), 60000);
    assert!(p.output.get("truncated").is_none() && p.output.get("sha256").is_none());
}

/// A control: the old code passes it too.
#[tokio::test]
async fn an_output_above_64_kib_without_result_json_is_only_truncated() {
    let a = attempt(r#"rm -rf ../out; printf '{"text":"%070000d"}\n' 0"#);
    let ran = a.run(None).await;
    assert_eq!(ran.code, COMPLETED);
    assert_eq!(ran.types(), [ExecutionStarted, ExecutionCompleted]);
    let EventPayload::ExecutionCompleted(p) = ran.last() else {
        panic!()
    };
    assert_eq!(p.output, json!({"truncated": true}));
}

/// Agent and child ignore both soft signals: only the SIGKILL of the ladder ends them.
const STUBBORN: &str = "trap '' INT TERM; sleep 30 & echo $$ > ../out/pids; echo $! >> ../out/pids; \
                        echo x > ../out/ready; wait; sleep 30";

#[tokio::test]
async fn a_cancel_and_a_shutdown_end_the_agent_and_its_child() {
    for (reason, code, event) in [
        ("user", CANCELLED, ExecutionCancelled),
        ("timeout", FAILED, ExecutionFailed),
        ("node_shutdown", FAILED, ExecutionFailed),
    ] {
        let a = attempt(STUBBORN);
        let started = std::time::Instant::now();
        let ran = a.run(Some(reason)).await;
        // The ladder ended it: left alone the agent stays for half a minute and more.
        assert!(started.elapsed() < Duration::from_secs(10), "{reason}");
        assert_eq!(ran.code, code, "{reason}");
        assert_eq!(*ran.types().last().unwrap(), event);
        match reason {
            "user" => assert_eq!(a.result_file()["status"], "cancelled"),
            "timeout" => assert_eq!(ran.failure(), "limit.wall_clock"),
            _ => assert_eq!(ran.failure(), "node.shutdown"),
        }
        let pids = std::fs::read_to_string(a.temp.path("out/pids")).unwrap();
        assert_eq!(pids.lines().count(), 2);
        for pid in pids.lines() {
            assert!(gone(pid).await, "{reason}: {pid}");
        }
    }
}

#[tokio::test]
async fn the_worker_ends_the_run_at_its_own_deadline() {
    let mut a = attempt(STUBBORN);
    a.start.input.as_mut().unwrap().timeout_ms = 300;
    let ran = a.run(None).await;
    assert_eq!((ran.code, ran.failure()), (FAILED, "limit.wall_clock"));
}

#[tokio::test]
async fn the_final_event_comes_before_the_daemon_kills_also_with_a_detached_child() {
    // It ignores the soft signals, and a child outside its group holds stdout and stderr.
    let mut a = attempt(
        "trap '' INT TERM; perl -e 'setpgrp(0, 0) or die; open F, q(>), q(../out/ready); sleep 9' \
         & sleep 30",
    );
    // The times of the acceptance tests: the daemon kills 6 s after `Cancel`, the agent needs the
    // SIGKILL at 4 s.
    a.start.grace_ms = 3_000;
    a.start.kill_grace_ms = 3_000;
    let started = std::time::Instant::now();
    let ran = a.run(Some("user")).await;
    let took = started.elapsed();
    assert_eq!(ran.code, CANCELLED);
    assert!(took < Duration::from_millis(5_700), "{took:?}");
}

#[tokio::test]
async fn the_deadline_of_the_run_bounds_the_scan() {
    // 99 MiB of text: filtering it takes the debug build longer than the time left.
    let mut a = attempt("echo '{}'");
    // Written here, so that the agent takes none of the time of the run.
    std::fs::write(a.temp.path("out/big"), "y\n".repeat(99 << 19)).unwrap();
    a.start.input.as_mut().unwrap().timeout_ms = 600;
    a.start.grace_ms = 1;
    a.start.kill_grace_ms = 3;
    let ran = a.run(None).await;
    assert_eq!(ran.code, COMPLETED);
    // `result.json` and the transcript, not `big`.
    assert_eq!(
        ran.types(),
        [
            ExecutionStarted,
            EvidenceCreated,
            EvidenceCreated,
            ExecutionCompleted
        ]
    );
}

#[tokio::test]
async fn an_agent_above_max_events_or_max_event_bytes_ends_with_limit_output() {
    // Two lines, of 7 and 15 bytes.
    for (max_events, max_event_bytes, code) in
        [(2, 15, COMPLETED), (1, 15, FAILED), (2, 14, FAILED)]
    {
        let mut a = attempt(r#"echo '{"n":1}'; echo '{"n":123456789}'"#);
        a.snapshot.limits.max_events = max_events;
        a.snapshot.limits.max_event_bytes = max_event_bytes;
        a.seal();
        let ran = a.run(None).await;
        assert_eq!(ran.code, code, "{max_events} {max_event_bytes}");
        if code == FAILED {
            assert_eq!(ran.failure(), "limit.output");
        }
    }
}

#[tokio::test]
async fn a_violation_stays_in_the_result_also_under_a_cancel() {
    let a = attempt(r#"echo '{"violation":true}'; sleep 30"#);
    let ran = a.run(None).await;
    assert_eq!((ran.code, ran.failure()), (FAILED, "policy.violation"));
    assert_eq!(a.result_file()["error"]["code"], "policy.violation");

    let violation = AgentExecutionOutput {
        execution_id: AgentExecutionId::from_uuid(uuid::Uuid::nil()),
        status: OutputStatus::Failed,
        result: None,
        error: Some(error(ErrorCode::PolicyViolation, "v")),
        usage: None,
    };
    let end = decide(Some(Reason::User), &violation, Some(false));
    assert!(matches!(end, End::Cancelled));
    let file = result_file(&end, &violation, &Redactor::new(None));
    let file: Value = serde_json::from_slice(&file).unwrap();
    assert_eq!(file["status"], "failed");
    assert_eq!(file["error"]["code"], "policy.violation");
}

#[tokio::test]
async fn a_check_that_fails_ends_with_exit_12_and_starts_no_agent() {
    type Change = fn(&mut Attempt);
    fn input(a: &mut Attempt) -> &mut pb::AgentExecutionInput {
        a.start.input.as_mut().unwrap()
    }
    fn permission(a: &mut Attempt, resource: &str, target: &str, access: &str) {
        let rule = json!({"resource": resource, "target": target, "access": access,
                          "effect": "allow"});
        let rule = serde_json::from_value(rule).unwrap();
        input(a).permissions = vec![rule];
    }
    fn tool(a: &mut Attempt, name: &str) {
        let tool = json!({"name": name, "kind": "framework_builtin", "approval": "never"});
        input(a).tools = vec![serde_json::from_value(tool).unwrap()];
    }
    let cases: [(&str, Change); 15] = [
        ("input.invalid", |a| {
            a.start.policy_snapshot = b"{}".to_vec()
        }),
        ("input.invalid", |a| {
            a.start.policy_snapshot_hash = format!("sha256:{}", "0".repeat(64))
        }),
        ("input.invalid", |a| input(a).policy_snapshot_id = u(9)),
        ("input.invalid", |a| {
            input(a).credential_mode = "cli-login".into()
        }),
        ("input.invalid", |a| input(a).timeout_ms = 0),
        // One above the wall clock of the snapshot.
        ("input.invalid", |a| input(a).timeout_ms = 1_800_001),
        ("input.invalid", |a| tool(a, "net.fetch")),
        ("input.invalid", |a| tool(a, "agent.delegate")),
        ("input.invalid", |a| permission(a, "secret", "k", "use")),
        ("input.invalid", |a| {
            permission(a, "shell", "echo other", "execute")
        }),
        ("input.invalid", |a| {
            permission(a, "filesystem", "/etc/passwd", "read")
        }),
        ("input.invalid", |a| input(a).prompt = "refuse".into()),
        ("input.invalid", |a| {
            input(a).agent_definition = None;
        }),
        ("policy.unsupported", |a| {
            a.snapshot.shell.mode = ShellMode::Approval;
            a.seal();
        }),
        ("policy.unsupported", |a| {
            a.snapshot.credential.mode = CredentialMode::CliLogin;
            a.snapshot.credential.secret_ref = None;
            a.seal();
            input(a).credential_mode = "cli-login".into();
        }),
    ];
    for (n, (code, change)) in cases.into_iter().enumerate() {
        let mut a = attempt("echo x > ../out/started");
        change(&mut a);
        let ran = a.run(None).await;
        assert_eq!((ran.code, ran.failure()), (REFUSED, code), "case {n}");
        assert_eq!(ran.events.len(), 1, "case {n}");
        assert!(!a.temp.path("out/started").exists(), "case {n}");
    }
}

#[tokio::test]
async fn a_value_of_the_wrong_type_is_reported_without_quoting_it() {
    let mut a = attempt("true");
    let marker = "wb-marker-7f3a";
    a.start.input.as_mut().unwrap().credential_mode = marker.into();
    let ran = a.run(None).await;
    let EventPayload::ExecutionFailed(p) = ran.last() else {
        panic!()
    };
    assert_eq!(p.error.message, "the input does not parse");
}

#[test]
fn the_tools_and_permissions_inside_the_snapshot_pass() {
    let snapshot = attempt("true").snapshot;
    let ok = |resource: &str, target: &str, access: &str, effect: &str| {
        let rule = json!({"resource": resource, "target": target, "access": access,
                          "effect": effect});
        let rule: Permission = serde_json::from_value(rule).unwrap();
        covered(&snapshot, Path::new("/w"), &[], &rule)
    };
    assert!(tool_allowed(&snapshot, "fs.read"));
    assert!(ok("tool", "shell.exec", "use", "allow"));
    assert!(ok("shell", "echo approved", "execute", "allow"));
    assert!(ok("network", "api.openai.com:443", "connect", "allow"));
    assert!(ok("filesystem", "src/**", "write", "allow"));
    assert!(ok("filesystem", "/opt/data", "read", "allow"));
    assert!(ok("secret", "anything", "use", "deny"));
    for (resource, target, access) in [
        ("tool", "agent.delegate", "use"),
        ("shell", "echo", "execute"),
        ("network", "evil.example", "connect"),
        ("network", "api.openai.com:80", "connect"),
        ("network", "api.openai.com", "connect"),
        ("network", "api.openai.com:443", "use"),
        ("tool", "shell.exec", "execute"),
        ("shell", "echo approved", "use"),
        ("filesystem", "src/**", "execute"),
        ("filesystem", "/opt/data", "write"),
        ("filesystem", "../x", "read"),
        ("filesystem", "~/.ssh", "read"),
        ("secret", "k", "use"),
    ] {
        assert!(
            !ok(resource, target, access, "allow"),
            "{resource} {target}"
        );
        assert!(!ok(resource, target, access, "ask"), "{resource} {target}");
    }
}

#[test]
fn delegation_needs_both_the_tool_and_the_subagents_of_the_policy() {
    let mut snapshot = attempt("true").snapshot;
    snapshot.tools.deny.clear();
    snapshot.tools.allow.push("agent.delegate".into());
    snapshot.subagents.allowed = true;
    assert!(tool_allowed(&snapshot, "agent.delegate"));
    snapshot.subagents.allowed = false;
    assert!(!tool_allowed(&snapshot, "agent.delegate"));
    snapshot.tools.deny.push("fs.read".into());
    assert!(!tool_allowed(&snapshot, "fs.read"));
}

#[test]
fn an_argument_with_a_space_covers_no_command_line() {
    let mut snapshot = attempt("true").snapshot;
    snapshot.shell.allow = vec![vec!["echo".into(), "a b".into()]];
    assert!(!covered(
        &snapshot,
        Path::new("/w"),
        &[],
        &rule("shell", "echo a b", "execute", "allow")
    ));
}

fn rule(resource: &str, target: &str, access: &str, effect: &str) -> Permission {
    let rule = json!({"resource": resource, "target": target, "access": access, "effect": effect});
    serde_json::from_value(rule).unwrap()
}

#[test]
fn a_denied_path_refuses_what_it_covers_and_needs_its_own_rule_below_a_target() {
    let mut snapshot = attempt("true").snapshot;
    snapshot.filesystem.read_only = vec!["/opt/data".into()];
    let ok = |deny: &str, target: &str, access: &str, all: &[Permission]| {
        let mut snapshot = snapshot.clone();
        snapshot.filesystem.deny = vec![deny.into()];
        let rule = rule("filesystem", target, access, "allow");
        covered(&snapshot, Path::new("/w/a"), all, &rule)
    };
    // Equal to the path or above it, for a relative and for an absolute target.
    for (deny, target) in [
        ("/w/a/src", "src"),
        ("/w/a/src", "src/**"),
        ("/w/a", "src/x"),
        ("/w", "**"),
        ("/opt/data", "/opt/data"),
        ("/opt", "/opt/data"),
    ] {
        assert!(!ok(deny, target, "read", &[]), "{deny} {target}");
    }
    // The same text in front is not the same segment.
    for (deny, target) in [
        ("/w/a/src", "srcs/**"),
        ("/w/ab", "**"),
        ("/w/a/srcs", "src/**"),
        ("/opt/dat", "/opt/data"),
    ] {
        assert!(ok(deny, target, "read", &[]), "{deny} {target}");
    }
    // Below the path: the input has to deny that entry itself, with the same access.
    for (deny, target) in [
        ("/w/a/src/key", "src/*.rs"),
        ("/w/a/x", "**"),
        ("/opt/data/k", "/opt/data"),
    ] {
        let narrowing =
            |target: &str, access: &str, effect: &str| [rule("filesystem", target, access, effect)];
        assert!(!ok(deny, target, "read", &[]), "{deny} {target}");
        assert!(ok(deny, target, "read", &narrowing(deny, "read", "deny")));
        for other in [
            narrowing(deny, "write", "deny"),
            narrowing(deny, "read", "allow"),
            narrowing("/w/a", "read", "deny"),
        ] {
            assert!(!ok(deny, target, "read", &other), "{deny} {target}");
        }
    }
}

#[test]
fn a_shell_that_is_denied_gives_no_shell_tool() {
    let mut snapshot = attempt("true").snapshot;
    assert!(tool_allowed(&snapshot, "shell.exec"));
    snapshot.shell.mode = ShellMode::Deny;
    assert!(!tool_allowed(&snapshot, "shell.exec"));
    for (resource, target, access) in [
        ("tool", "shell.exec", "use"),
        ("shell", "echo approved", "execute"),
    ] {
        let rule = rule(resource, target, access, "allow");
        assert!(
            !covered(&snapshot, Path::new("/w"), &[], &rule),
            "{resource}"
        );
    }
}

#[tokio::test]
async fn an_open_sandbox_ends_with_exit_30_and_no_event() {
    let mut a = attempt("true");
    a.start.sandbox_check_paths = vec![a.temp.path("out/x").display().to_string()];
    let ran = a.run(None).await;
    assert_eq!((ran.code, ran.events.len()), (SANDBOX, 0));
}

#[tokio::test]
async fn a_start_for_another_worker_ends_with_exit_31() {
    let mut a = attempt(r#"echo '{"text":"done"}'"#);
    a.launch.worker_id = Some(a.start.worker_id.clone());
    assert_eq!(a.run(None).await.code, COMPLETED);
    a.launch.worker_id = Some("0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b".into());
    let ran = a.run(None).await;
    assert_eq!((ran.code, ran.events.len()), (PROTOCOL, 0));
}

#[tokio::test]
async fn the_probe_takes_a_start_without_a_snapshot_and_sends_nothing() {
    let mut a = attempt("echo x > ../out/ran");
    a.launch.probe = true;
    a.launch.worker_id = Some(a.start.worker_id.clone());
    a.start = pb::IpcStart {
        ipc_version: a.start.ipc_version,
        worker_id: a.start.worker_id,
        sandbox_check_paths: a.start.sandbox_check_paths,
        sandbox_check_address: a.start.sandbox_check_address,
        ..Default::default()
    };
    // A test process is in no sandbox. So on Linux the probe fails here, although this attempt has
    // the switch that skips items of a run; on macOS only the targets are tried. The pass inside a
    // sandbox is the probe of the daemon.
    let outside = if cfg!(target_os = "linux") {
        SANDBOX
    } else {
        COMPLETED
    };
    let ran = a.run(None).await;
    assert_eq!((ran.code, ran.events.len(), ran.frames), (outside, 0, 0));
    assert!(!a.temp.path("out/ran").exists());
    let good_paths = a.start.sandbox_check_paths.clone();
    a.start.sandbox_check_paths = vec![a.temp.path("out/x").display().to_string()];
    // By name: on Linux every item ends with the same code here.
    assert_eq!(probed(&a.start, &a.launch), Err("blocked_path"));
    assert_eq!(a.run(None).await.code, SANDBOX);
    // The probe of a container that cannot read its cgroup is never a success. Not on Linux: there
    // it would set the file size limit of this test process.
    if !cfg!(target_os = "linux") {
        a.launch.container = true;
        a.start.sandbox_check_paths = good_paths;
        assert_eq!(a.run(None).await.code, SANDBOX);
        a.launch.container = false;
        a.start.sandbox_check_paths = vec![a.temp.path("out/x").display().to_string()];
    }
    let good = a.start.clone();
    a.start.worker_id = "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b".into();
    assert_eq!(a.run(None).await.code, PROTOCOL);
    a.start = good;
    a.start.ipc_version += 1;
    assert_eq!(a.run(None).await.code, PROTOCOL);
}

#[tokio::test]
async fn the_probe_without_a_frame_ends_with_exit_31() {
    let (send, received) = mpsc::channel(1);
    drop(send);
    let (out, _written) = mpsc::channel(1);
    let launch = Launch {
        probe: true,
        ..Launch::default()
    };
    let redactor = Arc::new(Redactor::new(None));
    let code = run(received, out, |_| None::<Shell>, redactor, launch).await;
    assert_eq!(code, PROTOCOL);
}

#[tokio::test]
async fn a_snapshot_with_a_wrong_hash_is_refused_before_the_self_check() {
    let mut a = attempt("true");
    a.start.policy_snapshot_hash = "0".repeat(64);
    a.start.sandbox_check_paths = vec![a.temp.path("out/x").display().to_string()];
    let ran = a.run(None).await;
    assert_eq!((ran.code, ran.failure()), (REFUSED, "input.invalid"));
}

#[tokio::test]
async fn a_relay_that_cannot_start_fails_the_run_before_the_agent() {
    let mut a = attempt("echo x > ../out/ran");
    a.start.egress_proxy_url = "http://192.0.2.1:3128".into();
    let ran = a.run(None).await;
    assert_eq!((ran.code, ran.failure()), (FAILED, "runtime.unavailable"));
    assert_eq!(ran.types().len(), 1);
    assert!(!a.temp.path("out/ran").exists());
}

#[tokio::test]
async fn the_scan_does_not_hold_up_the_runtime() {
    let temp = Temp::new();
    for dir in ["out", "run"] {
        std::fs::create_dir(temp.path(dir)).unwrap();
    }
    std::fs::write(temp.path("out/kept"), "x").unwrap();
    let heard = Arc::new(AtomicBool::new(false));
    let hear = heard.clone();
    // What the listener would do with a `Cancel` or the end of stdin.
    tokio::spawn(async move { hear.store(true, std::sync::atomic::Ordering::SeqCst) });
    let stop = move || {
        for _ in 0..200 {
            if heard.load(std::sync::atomic::Ordering::SeqCst) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    };
    let out = OutDir::open(&temp.path("out")).unwrap();
    let transcript = Transcript::create(&temp.path("run"), 1 << 20).unwrap();
    let transcript = Arc::new(Mutex::new(transcript));
    let redactor = Arc::new(Redactor::new(None));
    let found = scan(out, b"{}".to_vec(), transcript, redactor, 1 << 20, stop).await;
    assert!(found.iter().any(|e| e.logical_path == "kept"));
}

#[tokio::test]
async fn a_start_that_is_refused_ends_with_exit_31_and_no_event() {
    let mut a = attempt("true");
    a.start.kill_grace_ms = 0;
    let ran = a.run(None).await;
    assert_eq!((ran.code, ran.events.len()), (PROTOCOL, 0));
}

#[test]
fn a_snapshot_of_one_profile_never_gets_the_rules_of_the_other() {
    let mut snapshot = PolicySnapshot::from_json(SNAPSHOT.as_bytes()).unwrap();
    snapshot.isolation = IsolationProfile::Process;
    let deny = snapshot.filesystem.deny.clone();
    assert_eq!(rules(&snapshot), Rules::Process { deny: &deny });
    snapshot.isolation = IsolationProfile::Container;
    let of_container = Rules::Container {
        deny: &deny,
        max_file_bytes: snapshot.limits.max_file_bytes,
        probe: false,
    };
    assert_eq!(rules(&snapshot), of_container);
}

#[test]
fn the_memory_events_are_read_in_a_container_only() {
    use IsolationProfile::{Container, Process};
    let on = Switches::default();
    let skip = Switches {
        skip_self_check: true,
        ..Switches::default()
    };
    let not_read = || -> std::io::Result<String> { panic!("read") };
    assert_eq!(memory_hit(Process, &on, not_read), Some(false));
    assert_eq!(memory_hit(Container, &skip, not_read), Some(false));
    let events = |text: &'static str| move || Ok(text.to_owned());
    let podman = events("oom 0\noom_kill 1\n");
    assert_eq!(memory_hit(Container, &on, podman), Some(true));
    let docker = events("oom 1\noom_kill 1\n");
    assert_eq!(memory_hit(Container, &on, docker), Some(true));
    let calm = events("oom 0\noom_kill 0\n");
    assert_eq!(memory_hit(Container, &on, calm), Some(false));
    assert_eq!(memory_hit(Container, &on, events("")), None);
    let gone = || Err(std::io::ErrorKind::NotFound.into());
    assert_eq!(memory_hit(Container, &on, gone), None);
}

#[test]
fn a_memory_kill_fails_the_run_unless_a_reason_goes_first() {
    let output = |status, error: Option<ErrorCode>| AgentExecutionOutput {
        execution_id: AgentExecutionId::from_uuid(uuid::Uuid::nil()),
        status,
        result: None,
        error: error.map(|code| super::error(code, "x")),
        usage: None,
    };
    let done = output(OutputStatus::Completed, None);
    let crashed = output(OutputStatus::Failed, Some(ErrorCode::FrameworkCrashed));
    let too_much = output(OutputStatus::Failed, Some(ErrorCode::LimitOutput));
    let violation = output(OutputStatus::Failed, Some(ErrorCode::PolicyViolation));
    let code = |end: End| match end {
        End::Completed(_) => "completed",
        End::Cancelled => "cancelled",
        End::Failed(e) => e.code.as_str(),
    };
    let hit = Some(true);
    for (reason, output, expected) in [
        (None, &done, "limit.memory"),
        (Some(Reason::Output), &done, "limit.memory"),
        (None, &crashed, "limit.memory"),
        (Some(Reason::Output), &too_much, "limit.memory"),
        (Some(Reason::User), &done, "cancelled"),
        (Some(Reason::Timeout), &done, "limit.wall_clock"),
        (Some(Reason::Shutdown), &done, "node.shutdown"),
        (None, &violation, "policy.violation"),
    ] {
        assert_eq!(code(decide(reason, output, hit)), expected);
    }
    assert_eq!(code(decide(None, &done, Some(false))), "completed");
    // It cannot be told: no success, and a failure keeps its own code.
    assert_eq!(code(decide(None, &done, None)), "sandbox.setup_failed");
    assert_eq!(code(decide(None, &crashed, None)), "framework.crashed");

    let end = decide(None, &done, hit);
    let file = result_file(&end, &done, &Redactor::new(None));
    let file: Value = serde_json::from_slice(&file).unwrap();
    assert_eq!(file["status"], "failed");
    assert_eq!(file["error"]["code"], "limit.memory");
}

#[test]
fn only_the_probe_of_a_container_prints_a_line() {
    let read = |name: &str| Some(format!("{name}\n"));
    assert_eq!(probe_line(false, read), Ok(None));
    assert_eq!(probe_line(false, |_| None), Ok(None));
    let line = probe_line(true, read).unwrap().unwrap();
    assert_eq!(line.find('\n'), Some(line.len() - 1), "{line}");
    assert_eq!(probe_line(true, |_| None), Err("cgroup_limits"));
}
