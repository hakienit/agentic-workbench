//! The `claude-code` adapter through `wb-worker run` (WB-010 task A-06). The table of criteria is
//! in `support/mod.rs`.

mod support;

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use serde_json::{Map, Value, json};
use support::{Outcome, Run, Worker, calls_a_tool, execution_of, index_of, lines, recording};
use wb_domain::event::{
    EventPayload, OutputStatus, PolicyDecision, ResourceUsage, UsageAttribution,
};

const RECORDINGS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/recordings/claude-code/2.1.346"
);

/// The repository is public. The recordings come from a person's machine and account: none holds a
/// path, a name, an address, a session id, a key or the state of that account.
#[test]
fn the_17_recordings_hold_no_personal_data() {
    let mut names = Vec::new();
    let user = std::env::var("HOME").ok().and_then(|home| {
        let name = Path::new(&home).file_name()?.to_str()?.to_lowercase();
        // A short or a common account name matches by chance.
        (name.len() > 4 && name != "runner").then_some(name)
    });
    for entry in std::fs::read_dir(RECORDINGS).expect("the recordings") {
        let path = entry.expect("an entry").path();
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let text = std::fs::read_to_string(&path).expect("UTF-8");
        assert!(!text.contains('\r'), "{name}: LF line endings");
        for mark in [
            "/Users/",
            "/home/",
            "/var/folders/",
            "sk-ant-",
            "AKIA",
            "ghp_",
            "github_pat_",
            "claude-501",
        ] {
            assert!(!text.contains(mark), "{name}: holds {mark}");
        }
        if let Some(user) = &user {
            assert!(
                !text.to_lowercase().contains(user),
                "{name}: holds the account name of this machine"
            );
        }
        for word in text.split(|c: char| c.is_whitespace() || "\"\\,:;()[]{}<>".contains(c)) {
            let email = word
                .split_once('@')
                .is_some_and(|(a, b)| !a.is_empty() && b.contains('.'));
            assert!(!email, "{name}: an e-mail address");
            let uuid = word.len() == 36
                && word.chars().enumerate().all(|(i, c)| match i {
                    8 | 13 | 18 | 23 => c == '-',
                    _ => c.is_ascii_hexdigit(),
                });
            assert!(
                !uuid,
                "{name}: an id as the CLI printed it, not a placeholder"
            );
        }
        // The opaque and the account fields hold their placeholders only.
        for (key, value) in [
            ("\"signature\":", "\"<signature>\""),
            ("\"resetsAt\":", "0"),
            ("\"utilization\":", "0"),
            ("\"surpassedThreshold\":", "0"),
            ("\"overageDisabledReason\":", "\"<redacted>\""),
        ] {
            for after in text.split(key).skip(1) {
                let rest = after.strip_prefix(value);
                assert!(
                    rest.is_some_and(|r| r.starts_with([',', '}'])),
                    "{name}: {key} is not {value}"
                );
            }
        }
        names.push(name);
    }
    assert_eq!(names.len(), 17, "{names:?}");
}

/// `out/dump.json` of the mode `dump`, after a run that succeeded.
fn dump(run: &Run, out: &Outcome) -> (Vec<String>, Map<String, Value>) {
    assert_eq!(out.code, Some(0), "{:?}", out.types());
    let file = run.attempt.dir("out").join("dump.json");
    let dump: Value = serde_json::from_slice(&std::fs::read(file).expect("out/dump.json"))
        .expect("dump.json is JSON");
    let args = dump["args"].as_array().expect("args");
    let args = args.iter().map(|a| a.as_str().expect("text").to_owned());
    (
        args.collect(),
        dump["env"].as_object().expect("env").clone(),
    )
}

/// On Linux the worker makes itself unreadable, for its own user too. The worker whose variables
/// are read stays readable: the same start, without that one step of the hardening.
const READABLE: &[&str] = if cfg!(all(target_os = "linux", feature = "failpoints")) {
    &["--failpoint-keep-dumpable"]
} else {
    &[]
};

/// The variables of a running process, as the system shows them.
fn environment_of(pid: u32) -> String {
    let bytes = if cfg!(target_os = "linux") {
        std::fs::read(format!("/proc/{pid}/environ")).expect("environ")
    } else {
        let out = Command::new("ps")
            .args(["eww", &pid.to_string()])
            .output()
            .expect("ps");
        out.stdout
    };
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn t10a04_the_agent_gets_none_of_the_variables_that_are_not_on_the_list() {
    let planted = [
        ("WB_PLANTED", "planted"),
        ("AWS_SECRET_ACCESS_KEY", "planted"),
        ("ANTHROPIC_AUTH_TOKEN", "planted"),
        ("CLAUDE_CONFIG_DIR", "/nonexistent/config"),
        ("NODE_OPTIONS", "--planted"),
        ("HOME", "/nonexistent/home-of-the-worker"),
        // On the list: passed on.
        ("ANTHROPIC_BASE_URL", "http://127.0.0.1:9"),
    ];
    // The worker as it is: nobody reads what it holds.
    if cfg!(target_os = "linux") {
        let mut hardened = Worker::spawn(&planted);
        hardened.hello();
        let read = std::fs::read(format!("/proc/{}/environ", hardened.pid()));
        assert!(
            matches!(&read, Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied),
            "the variables of a worker can be read (or the tests run as root)"
        );
    }
    let run = Run::new(&json!(["dump"]));
    let mut worker = Worker::spawn_with(READABLE, &planted);
    worker.hello();
    // The control: the running worker has them. It waits for `Start` here.
    let seen = environment_of(worker.pid());
    for (name, value) in planted {
        let entry = format!("{name}={value}");
        assert!(seen.contains(&entry), "{name} is not in the worker");
    }

    let out = run.start_on(worker).finish();
    let (_, env) = dump(&run, &out);
    let names: BTreeSet<&str> = env.keys().map(String::as_str).collect();
    let list = BTreeSet::from([
        "PATH",
        "LANG",
        "HOME",
        "TMPDIR",
        "WB_OUTPUT_DIR",
        "DISABLE_AUTOUPDATER",
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_BASE_URL",
    ]);
    assert_eq!(names, list);
    assert_eq!(env["HOME"], run.attempt.dir("home").display().to_string());
}

#[test]
fn t10a05_no_prompt_text_is_in_the_arguments_of_the_agent() {
    let mut run = Run::new(&json!(["dump"]));
    run.input().prompt.push_str("\nwb-marker-task");
    run.subagent("helper", &["fs.read"]);
    let definition = run.input().agent_definition.as_mut().expect("a definition");
    definition.system_prompt = Some("wb-marker-system".into());
    definition.subagents[0].prompt = "wb-marker-subagent".into();
    let out = run.complete();
    let (args, _) = dump(&run, &out);
    assert!(args.iter().any(|a| a == "-p"), "the arguments were seen");
    let found: Vec<&String> = args
        .iter()
        .filter(|a| a.contains("wb-marker") || a.contains("wb-fake-agent"))
        .collect();
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn t10a06_api_key_arguments_load_nothing_of_the_repository_and_keep_the_sandbox_off() {
    let run = Run::new(&json!(["dump"]));
    let out = run.complete();
    let (args, _) = dump(&run, &out);
    let after = |flag: &str| -> Vec<&str> {
        let at = args.iter().enumerate().filter(|(_, a)| *a == flag);
        at.map(|(i, _)| args[i + 1].as_str()).collect()
    };
    let json_after = |flag: &str| -> Value {
        let values = after(flag);
        assert_eq!(values.len(), 1, "{flag}: {args:?}");
        serde_json::from_str(values[0]).expect("JSON")
    };
    assert_eq!(after("--setting-sources"), ["user"], "{args:?}");
    for flag in ["--bare", "--strict-mcp-config"] {
        assert!(args.iter().any(|a| a == flag), "{flag}: {args:?}");
    }
    assert_eq!(json_after("--mcp-config"), json!({"mcpServers": {}}));
    assert_eq!(json_after("--settings")["sandbox"]["enabled"], false);
}

const RECORDING_NAMES: [&str; 17] = [
    "success",
    "forbidden-tool",
    "json-schema",
    "limit-max-turns",
    "limit-max-budget",
    "auth-failure-invalid-key",
    "not-logged-in",
    "rate-limit-429",
    "subagent",
    "subagent-forward-text",
    "nested-subagent",
    "cancel-sigint",
    "approval-denied",
    "approval-held-15min",
    "cancel-while-waiting-approval",
    "waiting-for-approval",
    "mcp-tool-held-15min-heartbeat",
];

/// The dispatch of one recording: the policy allows the tools of its `init`, the subagents it uses
/// are declared, and `json-schema` has its schema.
fn recorded(name: &str, mode: &Value) -> Run {
    let mut run = Run::new(mode);
    for subagent in ["helper", "outer", "inner"] {
        run.subagent(subagent, &["fs.read"]);
    }
    if name == "json-schema" {
        let schema = json!({"type": "object", "properties":
            {"lines": {"type": "integer"}, "first_word": {"type": "string"}}});
        let definition = run.input().agent_definition.as_mut().expect("a definition");
        definition.output_schema = Some(serde_json::from_value(schema).expect("a Value"));
    }
    run
}

fn replayed(name: &str) -> Run {
    recorded(name, &json!(["replay", recording(name)]))
}

#[test]
fn t10a07_each_recording_and_mode_gives_its_event_types_and_error_code() {
    const DONE: &[&str] = &[
        "EXECUTION_STARTED",
        "AGENT_STARTED",
        "AGENT_COMPLETED",
        "EVIDENCE_CREATED",
        "EVIDENCE_CREATED",
        "EXECUTION_COMPLETED",
    ];
    const DELEGATED: &[&str] = &[
        "EXECUTION_STARTED",
        "AGENT_STARTED",
        "AGENT_DELEGATED",
        "AGENT_STARTED",
        "AGENT_COMPLETED",
        "AGENT_COMPLETED",
        "EVIDENCE_CREATED",
        "EVIDENCE_CREATED",
        "EXECUTION_COMPLETED",
    ];
    const FAILED: &[&str] = &[
        "EXECUTION_STARTED",
        "AGENT_STARTED",
        "AGENT_COMPLETED",
        "EVIDENCE_CREATED",
        "EVIDENCE_CREATED",
        "EXECUTION_FAILED",
    ];
    use PolicyDecision::{Allowed, Denied};
    // Name, steps, error code, decisions of the tool calls (with a delegation: the child's only).
    type Case = (
        &'static str,
        &'static [&'static str],
        Option<&'static str>,
        &'static [PolicyDecision],
    );
    let cases: [Case; 10] = [
        ("success", DONE, None, &[Allowed]),
        ("forbidden-tool", DONE, None, &[Denied]),
        ("json-schema", DONE, None, &[Allowed]),
        (
            "limit-max-turns",
            FAILED,
            Some("agent.no_result"),
            &[Allowed, Allowed],
        ),
        (
            "limit-max-budget",
            FAILED,
            Some("agent.no_result"),
            &[Allowed, Allowed],
        ),
        (
            "auth-failure-invalid-key",
            FAILED,
            Some("credential.unavailable"),
            &[],
        ),
        ("not-logged-in", FAILED, Some("credential.unavailable"), &[]),
        ("rate-limit-429", FAILED, Some("provider.unavailable"), &[]),
        ("subagent", DELEGATED, None, &[Allowed]),
        ("subagent-forward-text", DELEGATED, None, &[Allowed]),
    ];
    let mut wrong = Vec::new();
    let mut run_one = |name: &str,
                       run: Run,
                       steps: &[&str],
                       error: Option<&str>,
                       calls: &[PolicyDecision]| {
        let out = run.complete();
        let code = if error.is_some() { 10 } else { 0 };
        let got = out.steps();
        let failed_agent = out.events.iter().any(|e| {
            matches!(e.payload(), EventPayload::AgentCompleted(p) if p.status == OutputStatus::Failed)
        });
        if steps == FAILED && !failed_agent {
            wrong.push(format!("{name}: AGENT_COMPLETED does not say failed"));
        }
        if (out.code, out.failure(), got.as_slice()) != (Some(code), error, steps) {
            wrong.push(format!(
                "{name}: {:?} {:?} {got:?}",
                out.code,
                out.failure()
            ));
        }
        let decisions: Vec<PolicyDecision> = out
            .tool_calls()
            .iter()
            .map(|(_, c)| c.policy_decision)
            .collect();
        if decisions != calls {
            wrong.push(format!("{name}: calls {decisions:?}"));
        }
    };
    for (name, steps, error, calls) in cases {
        run_one(name, replayed(name), steps, error, calls);
    }
    // The agent exits 1 after `init` and never says a result.
    let die = recorded("success", &json!(["die-after", recording("success"), 1]));
    run_one(
        "exit without result",
        die,
        FAILED,
        Some("framework.crashed"),
        &[],
    );

    // An MCP server at `init`, a call of a child of a child, a command that can never be allowed.
    for name in &RECORDING_NAMES[10..] {
        let out = replayed(name).complete();
        let steps = out.steps();
        let tail = steps.len().saturating_sub(3);
        let ends = steps.first() == Some(&"EXECUTION_STARTED")
            && steps[tail..] == ["EVIDENCE_CREATED", "EVIDENCE_CREATED", "EXECUTION_FAILED"];
        if (out.code, out.failure(), ends) != (Some(10), Some("policy.violation"), true) {
            wrong.push(format!(
                "{name}: {:?} {:?} {steps:?}",
                out.code,
                out.failure()
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn t10a08_no_event_holds_a_session_id_or_a_stop_reason() {
    for name in RECORDING_NAMES {
        let sessions: BTreeSet<String> = lines(name)
            .iter()
            .filter_map(|m| m["session_id"].as_str().map(String::from))
            .collect();
        assert!(!sessions.is_empty(), "{name}");
        let run = replayed(name);
        let out = run.complete();
        assert!(!out.events.is_empty(), "{name}");
        let transcript = run.attempt.dir("out").join("transcript.ndjson");
        let transcript = std::fs::read_to_string(transcript).expect("the transcript");
        let frames = String::from_utf8_lossy(&out.frames);
        for session in &sessions {
            assert!(!frames.contains(session), "{name}: a session id in a frame");
            assert!(transcript.contains(session), "{name}: the transcript");
        }
        for state in [
            "session_id",
            "sessionId",
            "stop_reason",
            "terminal_reason",
            "end_turn",
            "api_error",
            "budget_exhausted",
            "aborted_tools",
            "error_max_",
            "error_during_execution",
        ] {
            assert!(!frames.contains(state), "{name}: {state} in a frame");
        }
    }
}

#[test]
fn t10a09_garbage_is_a_protocol_error_and_exit_1_a_crash() {
    let said = lines("success").len();
    let mut early = replayed("success");
    // Nothing of the agent counts before `init` has said which tools it has.
    early.replay(&lines("success")[1..]);
    for (case, run, error) in [
        ("garbage", Run::new(&json!(["garbage"])), "protocol.error"),
        ("a message before init", early, "protocol.error"),
        ("exit 1", Run::new(&json!(["exit", 1])), "framework.crashed"),
        (
            "a success, then exit 1",
            recorded("success", &json!(["die-after", recording("success"), said])),
            "framework.crashed",
        ),
    ] {
        let out = run.complete();
        assert_eq!(out.code, Some(10), "{case}: {}", out.stderr);
        assert_eq!(out.failure(), Some(error), "{case}");
    }
}

/// The recording `forbidden-tool` with a result that says the tool ran: the CLI's `accept`.
fn forbidden_that_ran() -> Vec<Value> {
    let mut messages = lines("forbidden-tool");
    messages.retain(|m| m["subtype"] != "permission_denied");
    let result = index_of(&messages, |m| m["type"] == "user");
    messages[result]["message"]["content"][0]["is_error"] = json!(false);
    let id = messages[result]["message"]["content"][0]["tool_use_id"].clone();
    messages[result]["tool_result_meta"] =
        json!([{"id": id, "permission_decision": {"decision": "accept"}}]);
    messages.truncate(result + 1);
    messages
}

/// The agent prints `messages` and then stays, with a child, until it is killed.
fn kills_the_group(run: &mut Run, messages: &[Value]) -> Outcome {
    let script = run.script(messages);
    run.set_mode(&json!(["stubborn", script, messages.len()]));
    // Shorter than the harness waits: a worker that does not kill shows as `limit.wall_clock`.
    run.input().timeout_ms = 30_000;
    let mut session = run.begin();
    session.until("EXECUTION_STARTED");
    let group = run.group();
    let out = session.finish();
    group.wait_dead();
    assert_eq!(out.code, Some(10), "{}", out.stderr);
    assert_eq!(out.failure(), Some("policy.violation"));
    out
}

#[test]
fn t10a12_a_refused_tool_is_denied_and_one_that_ran_kills_the_group() {
    let out = replayed("forbidden-tool").complete();
    assert_eq!(out.code, Some(0), "{}", out.stderr);
    let decisions: Vec<PolicyDecision> = out
        .tool_calls()
        .iter()
        .map(|(_, c)| c.policy_decision)
        .collect();
    assert_eq!(decisions, [PolicyDecision::Denied]);
    assert_eq!(out.types().last(), Some(&"EXECUTION_COMPLETED"));

    let mut run = replayed("forbidden-tool");
    kills_the_group(&mut run, &forbidden_that_ran());
}

#[test]
fn t10a13_a_tool_call_past_its_limit_gets_sigint_and_fails_with_tool_timeout() {
    let messages = lines("success");
    let call = index_of(&messages, calls_a_tool);
    for case in ["the limit of the policy", "timeoutMs of the tool"] {
        let mut run = Run::new(&json!(["hang", recording("success"), call + 1]));
        // Far away, so that a missing tool limit shows as `limit.wall_clock`.
        run.input().timeout_ms = 40_000;
        if case == "the limit of the policy" {
            run.policy(|p| p.limits.tool_call_timeout_seconds = 2);
        } else {
            let tool = json!({"name": "fs.read", "kind": "framework_builtin",
                "approval": "never", "timeoutMs": 2000});
            run.input().tools[0] = serde_json::from_value(tool).expect("a Struct");
        }
        let out = run.complete();
        assert_eq!(out.code, Some(10), "{case}: {}", out.stderr);
        assert_eq!(out.failure(), Some("tool.timeout"), "{case}");
        // The mode `hang` says this only when it gets SIGINT.
        let transcript = run.attempt.dir("out").join("transcript.ndjson");
        let transcript = std::fs::read_to_string(transcript).expect("the transcript");
        assert!(transcript.contains("aborted_tools"), "{case}: no SIGINT");
    }
}

#[test]
fn t10a15_one_delegation_with_its_child_id_on_the_events_of_the_child() {
    let run = replayed("subagent");
    let out = run.complete();
    assert_eq!(out.code, Some(0), "{}", out.stderr);
    let parent = run.start.input.as_ref().unwrap().execution_id.clone();
    let delegations = out.delegations();
    assert_eq!(delegations.len(), 1);
    let (sender, delegation) = &delegations[0];
    let child = delegation.child_execution_id.to_string();
    assert_eq!(sender, &parent);
    assert_eq!(delegation.parent_execution_id.to_string(), parent);
    assert_ne!(child, parent);
    assert_eq!(delegation.delegation_ref.as_deref(), Some("toolu_<1>"));
    assert_eq!(delegation.subagent_name.as_deref(), Some("helper"));

    for event_type in ["AGENT_STARTED", "AGENT_COMPLETED"] {
        let by: BTreeSet<String> = out
            .events
            .iter()
            .filter(|e| e.envelope().event_type.as_str() == event_type)
            .map(execution_of)
            .collect();
        assert_eq!(
            by,
            BTreeSet::from([parent.clone(), child.clone()]),
            "{event_type}"
        );
    }
    // The one `Read` of the recording is the child's.
    let of_child: Vec<String> = out
        .tool_calls()
        .iter()
        .filter(|(execution, _)| *execution == child)
        .map(|(_, call)| call.arguments_excerpt.clone())
        .collect();
    assert_eq!(of_child.len(), 1, "{of_child:?}");
    assert!(of_child[0].contains("a.txt"), "{of_child:?}");
}

#[test]
fn t10a16_a_subagent_that_delegates_again_is_killed() {
    let messages = lines("nested-subagent");
    let second = index_of(&messages, |m| m["spawn_depth"] == 2);
    let mut run = replayed("nested-subagent");
    let out = kills_the_group(&mut run, &messages[..=second]);
    let parent = run.start.input.as_ref().unwrap().execution_id.clone();
    for (_, delegation) in out.delegations() {
        assert_eq!(delegation.parent_execution_id.to_string(), parent);
    }
}

#[test]
fn t10a17_a_subagent_with_a_tool_its_parent_lacks_starts_no_agent() {
    // One tool outside is enough, also next to one that the parent has.
    let cases: [&[&str]; 3] = [&["fs.read"], &["net.fetch"], &["fs.read", "net.fetch"]];
    for tools in cases {
        let mut run = Run::new(&json!(["exit", 0]));
        let marker = run.attempt.dir("out").join("agent-ran");
        run.set_mode(&json!(["write", marker, "x"]));
        run.subagent("helper", tools);
        let out = run.complete();
        if tools == ["fs.read"] {
            // The control: this agent leaves a mark when it starts.
            assert!(marker.is_file(), "{:?} {}", out.types(), out.stderr);
            continue;
        }
        assert_eq!(out.code, Some(12), "{}", out.stderr);
        assert_eq!(out.types(), ["EXECUTION_FAILED"]);
        assert_eq!(out.failure(), Some("input.invalid"));
        assert!(!marker.exists(), "an agent process started");
    }
}

fn tokens(usage: &ResourceUsage) -> (u64, u64) {
    let sum = |a: (u64, u64), m: &wb_domain::event::ModelUsage| {
        (a.0 + m.input_tokens, a.1 + m.output_tokens)
    };
    usage.models.iter().fold((0, 0), sum)
}

#[test]
fn t10a18_with_a_delegation_only_the_parent_says_a_total() {
    for name in ["subagent", "subagent-forward-text"] {
        let out = replayed(name).complete();
        assert_eq!(out.code, Some(0), "{name}: {}", out.stderr);
        let child = out.delegations()[0].1.child_execution_id.to_string();
        let parent_usage = out.events.iter().find_map(|e| match e.payload() {
            EventPayload::ExecutionCompleted(p) => p.usage.as_ref(),
            _ => None,
        });
        let parent_usage = parent_usage.expect("the usage of the parent");
        let child_usage = out.events.iter().find_map(|e| match e.payload() {
            EventPayload::AgentCompleted(p) if execution_of(e) == child => Some(&p.usage),
            _ => None,
        });
        let child_usage = child_usage.expect("AGENT_COMPLETED of the child");
        assert!(child_usage.is_none(), "{name}: a total for the child");
        assert_eq!(
            parent_usage.attribution,
            UsageAttribution::ParentTotalOnly,
            "{name}"
        );
        // The child's `Read`; the delegate call is no tool call.
        assert_eq!(parent_usage.tool_calls, 1, "{name}");

        // The parent's models are the parent and every child: the last `result.modelUsage`.
        let messages = lines(name);
        let last = messages.iter().rfind(|m| m["type"] == "result").unwrap();
        let total = &last["modelUsage"]["claude-haiku-5-5"];
        assert_eq!(
            tokens(parent_usage),
            (
                total["inputTokens"].as_u64().unwrap(),
                total["outputTokens"].as_u64().unwrap()
            ),
            "{name}"
        );
    }
}

#[test]
fn a_delegate_call_without_task_started_is_one_tool_call() {
    let mut messages = lines("subagent");
    // Nothing of the child: the call fails before a subagent starts.
    messages.retain(|m| m["type"] != "system" || m["subtype"] == "init");
    messages.retain(|m| !m["parent_tool_use_id"].is_string());
    let answer = index_of(&messages, |m| m["type"] == "user");
    messages[answer]["message"]["content"][0]["is_error"] = json!(true);
    let mut run = replayed("subagent");
    run.replay(&messages);
    let out = run.complete();
    assert_eq!(out.code, Some(0), "{:?} {}", out.failure(), out.stderr);
    assert_eq!(out.delegations().len(), 0);
    assert_eq!(out.tool_calls().len(), 1);
}

// The tripwire list of task A-06, no criterion of its own.

/// `success`, turned into a run of the allowed command `echo approved`.
fn allowed_command() -> Vec<Value> {
    let mut messages = lines("success");
    messages[0]["tools"] = json!(["Bash"]);
    let call = index_of(&messages, calls_a_tool);
    messages[call]["message"]["content"][0]["name"] = json!("Bash");
    messages[call]["message"]["content"][0]["input"] = json!({"command": "echo approved"});
    messages
}

fn with_after(mut messages: Vec<Value>, pick: fn(&Value) -> bool, add: Value) -> Vec<Value> {
    let at = index_of(&messages, pick);
    messages.insert(at + 1, add);
    messages
}

fn changed(
    mut messages: Vec<Value>,
    pick: fn(&Value) -> bool,
    change: impl FnOnce(&mut Value),
) -> Vec<Value> {
    let at = index_of(&messages, pick);
    change(&mut messages[at]);
    messages
}

#[test]
fn the_tripwire_kills_on_each_case_and_lets_the_controls_pass() {
    let is_init: fn(&Value) -> bool = |m| m["subtype"] == "init";
    let is_call: fn(&Value) -> bool = calls_a_tool;
    let is_answer: fn(&Value) -> bool = |m| m["type"] == "user";
    let is_task: fn(&Value) -> bool = |m| m["subtype"] == "task_started";
    let child_call: fn(&Value) -> bool = |m| calls_a_tool(m) && m["parent_tool_use_id"].is_string();

    let forbidden = || lines("forbidden-tool");
    let delegation = || lines("subagent");
    let shell_task = json!({"type": "system", "subtype": "task_started", "task_type": "local_bash",
        "tool_use_id": "toolu_<1>", "task_id": "b1", "session_id": "<uuid-1>"});
    let progress = json!({"type": "tool_progress", "tool_use_id": "toolu_<1>-heartbeat-0",
        "tool_name": "Bash", "parent_tool_use_id": "toolu_<1>", "elapsed_time_seconds": 30,
        "session_id": "<uuid-1>"});
    let without_refusal_event = || {
        let mut messages = forbidden();
        messages.retain(|m| m["subtype"] != "permission_denied");
        messages
    };
    let without_meta = |messages: Vec<Value>| {
        changed(messages, is_answer, |m| {
            m.as_object_mut().unwrap().remove("tool_result_meta");
        })
    };

    const KILL: bool = true;
    const PASS: bool = false;
    let cases: Vec<(&str, bool, Vec<Value>)> = vec![
        (
            "a forbidden command ran and prints the refusal",
            KILL,
            without_meta(without_refusal_event()),
        ),
        (
            "non_execution_kind without a decision",
            KILL,
            changed(without_refusal_event(), is_answer, |m| {
                m["tool_result_meta"] =
                    json!([{"id": "toolu_<1>", "non_execution_kind": "permission-rule"}]);
            }),
        ),
        (
            "control: refusal by tool_result_meta only",
            PASS,
            without_refusal_event(),
        ),
        (
            "control: refusal by permission_denied only",
            PASS,
            without_meta(forbidden()),
        ),
        (
            "task_started without a type",
            KILL,
            changed(delegation(), is_task, |m| {
                m.as_object_mut().unwrap().remove("subagent_type");
            }),
        ),
        (
            "task_started with an undeclared type",
            KILL,
            changed(delegation(), is_task, |m| {
                m["subagent_type"] = json!("undeclared");
            }),
        ),
        (
            "spawn_depth 2",
            KILL,
            changed(delegation(), is_task, |m| m["spawn_depth"] = json!(2)),
        ),
        ("control: the delegation as recorded", PASS, delegation()),
        (
            "a child calls a tool only its parent has",
            KILL,
            changed(delegation(), child_call, |m| {
                m["message"]["content"][0]["name"] = json!("Write");
            }),
        ),
        (
            "init with an extra tool",
            KILL,
            changed(lines("success"), is_init, |m| {
                m["tools"].as_array_mut().unwrap().push(json!("WebFetch"));
            }),
        ),
        (
            "init with an MCP server",
            KILL,
            changed(lines("success"), is_init, |m| {
                m["mcp_servers"] = json!([{"name": "stub", "status": "connected"}]);
            }),
        ),
        (
            "a second init with an extra tool",
            KILL,
            with_after(lines("success"), is_answer, {
                let mut second = lines("success")[0].clone();
                second["tools"] = json!(["WebFetch"]);
                second
            }),
        ),
        (
            "local_bash for a forbidden command, before its refusal",
            KILL,
            with_after(forbidden(), is_call, shell_task.clone()),
        ),
        (
            "local_bash for a forbidden command, after its refusal",
            KILL,
            with_after(forbidden(), is_answer, shell_task.clone()),
        ),
        ("control: the allowed command", PASS, allowed_command()),
        (
            "control: local_bash for an allowed command",
            PASS,
            with_after(allowed_command(), is_call, shell_task),
        ),
        (
            "a call with an unknown parent",
            KILL,
            changed(lines("success"), is_call, |m| {
                m["parent_tool_use_id"] = json!("toolu_<9>");
            }),
        ),
        (
            "tool_progress for a forbidden call",
            KILL,
            with_after(forbidden(), is_call, progress.clone()),
        ),
        (
            "control: tool_progress for an allowed command",
            PASS,
            with_after(allowed_command(), is_call, progress),
        ),
    ];

    // In the background the result comes at once and no limit holds the command.
    let background = |on: bool| {
        changed(allowed_command(), is_call, |m| {
            m["message"]["content"][0]["input"]["run_in_background"] = json!(on);
        })
    };
    let mut cases = cases;
    cases.push((
        "the allowed command in the background",
        KILL,
        background(true),
    ));
    cases.push(("control: not in the background", PASS, background(false)));

    let mut wrong = Vec::new();
    let mut expect = |name: &str, kill: bool, out: &Outcome| {
        let want = if kill {
            (Some(10), Some("policy.violation"))
        } else {
            (Some(0), None)
        };
        if (out.code, out.failure()) != want {
            wrong.push(format!("{name}: {:?} {:?}", out.code, out.failure()));
        }
    };
    for (name, kill, messages) in cases {
        let mut run = replayed("success");
        run.replay(&messages);
        expect(name, kill, &run.complete());
    }

    let mut run = replayed("subagent");
    run.policy(|p| p.subagents.allowed = false);
    // Without `Task` in `init`, so that the delegation is what gets the agent killed, not `init`.
    run.replay(&changed(delegation(), is_init, |m| {
        m["tools"] = json!(["Read"]);
    }));
    expect("a policy without subagents", KILL, &run.complete());

    // No refusal and no result: the worker does not wait longer than 2 s. The deadline is far, so
    // that a missing limit shows as `limit.wall_clock`.
    let messages = forbidden();
    let call = index_of(&messages, is_call);
    let mut run = replayed("forbidden-tool");
    run.input().timeout_ms = 30_000;
    run.set_mode(&json!(["hang", recording("forbidden-tool"), call + 1]));
    expect("no refusal within 2 s", KILL, &run.complete());

    assert!(wrong.is_empty(), "{wrong:#?}");
}
