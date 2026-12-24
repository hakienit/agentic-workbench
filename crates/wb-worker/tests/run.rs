//! `wb-worker run` from outside (WB-010 task A-06). The table of criteria is in `support/mod.rs`.

mod support;

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::{
    API_KEY, Run, SWITCHES, WORKER, Worker, fake_agent, files_below, index_of, lines, recording,
};
use wb_domain::event::{EventPayload, PolicyDecision};
use wb_domain::policy::ShellMode;

#[test]
fn t10a01_a_replayed_success_gives_the_frames_in_order_numbered_from_1() {
    let out = Run::new(&json!(["replay", recording("success")])).complete();
    assert_eq!(out.code, Some(0), "{}", out.stderr);
    // Where `EXECUTION_PROGRESS` may stand is checked for every run, in the harness.
    let mut types = out.types();
    types.retain(|t| *t != "EXECUTION_PROGRESS");
    let tools = types.iter().filter(|t| **t == "AGENT_TOOL_CALL").count();
    assert!(tools > 0, "the recording reads a file: {types:?}");
    let mut want = vec!["EXECUTION_STARTED", "AGENT_STARTED"];
    want.extend(vec!["AGENT_TOOL_CALL"; tools]);
    want.extend([
        "AGENT_COMPLETED",
        "EVIDENCE_CREATED",
        "EVIDENCE_CREATED",
        "EXECUTION_COMPLETED",
    ]);
    assert_eq!(types, want);
    assert_eq!(out.evidence(), ["result.json", "transcript.ndjson"]);
}

#[test]
fn t10a02_run_on_a_terminal_exits_non_zero_and_writes_no_frame() {
    let run = Run::new(&json!(["exit", 0]));
    // The control: the same command with a pipe on stdin starts to speak.
    Worker::spawn(&[]).hello();

    let dir = &run.attempt.root;
    // The terminal takes stdout and the two `script` programs pass the status on differently, so the
    // shell inside writes both to files.
    let shell = r#"test -t 0 && : > "$DIR/tty"; "$WORKER" run $SWITCHES > "$DIR/stdout" 2> "$DIR/stderr"; echo $? > "$DIR/code""#;
    let mut script = Command::new("/usr/bin/script");
    if cfg!(target_os = "linux") {
        script.args(["-qec", shell, "/dev/null"]);
    } else {
        script.args(["-q", "/dev/null", "/bin/sh", "-c", shell]);
    }
    let mut child = script
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("SHELL", "/bin/sh")
        .env("DIR", dir)
        .env("WORKER", WORKER)
        .env("SWITCHES", SWITCHES.join(" "))
        .env("WB_ADAPTER_CLAUDE_CODE_BINARY", fake_agent())
        .env("ANTHROPIC_API_KEY", API_KEY)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("/usr/bin/script");
    // Held open, so that nothing types an end of input.
    let keyboard = child.stdin.take();
    let deadline = Instant::now() + Duration::from_secs(60);
    while child.try_wait().expect("wait").is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("the worker waits for input at a terminal");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(keyboard);

    assert!(dir.join("tty").is_file(), "stdin was no terminal");
    let code = std::fs::read_to_string(dir.join("code")).expect("the status");
    // 2 is the usage error of contract 2.3.
    assert_eq!(code.trim(), "2");
    let stdout = std::fs::read(dir.join("stdout")).expect("stdout");
    assert_eq!(stdout.len(), 0, "no frame and nothing else");
}

#[test]
fn t10a03_each_way_to_end_has_its_exit_code() {
    let success = recording("success");
    let terminal = |out: &support::Outcome| out.types().last().copied().unwrap_or("no event");
    let mut got = Vec::new();

    let out = Run::new(&json!(["replay", success])).complete();
    got.push(("completed", out.code, terminal(&out)));

    let out = Run::new(&json!(["exit", 1])).complete();
    got.push(("failed", out.code, terminal(&out)));

    let run = Run::new(&json!(["hang", success, 1]));
    let mut session = run.begin();
    session.until("AGENT_STARTED");
    session.cancel("user");
    let out = session.finish();
    got.push(("cancelled", out.code, terminal(&out)));

    let mut run = Run::new(&json!(["replay", success]));
    run.subagent("helper", &["net.fetch"]);
    let out = run.complete();
    got.push(("input refused", out.code, terminal(&out)));

    let run = Run::new(&json!(["hang", success, 1]));
    let mut session = run.begin();
    session.until("AGENT_STARTED");
    session.worker.close_stdin();
    // What is still sent after the loss of the daemon is not fixed.
    let out = session.finish();
    got.push(("stdin closed", out.code, "not fixed"));

    let mut run = Run::new(&json!(["replay", success]));
    let open = run.attempt.dir("tmp").join("not-blocked");
    run.start.sandbox_check_paths = vec![open.display().to_string()];
    let out = run.complete();
    got.push(("failed self-check", out.code, terminal(&out)));

    let mut run = Run::new(&json!(["replay", success]));
    run.start.ipc_version = 2;
    let out = run.complete();
    got.push(("wrong IPC version", out.code, terminal(&out)));

    assert_eq!(
        got,
        [
            ("completed", Some(0), "EXECUTION_COMPLETED"),
            ("failed", Some(10), "EXECUTION_FAILED"),
            ("cancelled", Some(11), "EXECUTION_CANCELLED"),
            ("input refused", Some(12), "EXECUTION_FAILED"),
            ("stdin closed", Some(20), "not fixed"),
            ("failed self-check", Some(30), "no event"),
            ("wrong IPC version", Some(31), "no event"),
        ]
    );
}

#[test]
fn t10a11_an_allowed_tool_writes_a_file_in_out_and_is_recorded_as_allowed() {
    let mut run = Run::new(&json!(["exit", 0]));
    let report = run.attempt.dir("out").join("report.md");
    run.set_mode(&json!(["write", report, "report of 10A-11\n"]));
    let out = run.complete();
    assert_eq!(out.code, Some(0), "{}", out.stderr);
    let decisions: Vec<PolicyDecision> = out
        .tool_calls()
        .iter()
        .map(|(_, call)| call.policy_decision)
        .collect();
    assert_eq!(decisions, [PolicyDecision::Allowed]);
    let written = std::fs::read_to_string(&report).expect("the file in out/");
    assert_eq!(written, "report of 10A-11\n");
}

#[test]
fn t10a14_cancel_and_the_deadline_kill_the_whole_group_in_time() {
    // Grace 2 s and kill grace 12 s: the whole group is dead within 6 s. A worker that waits for the
    // sum of the two takes 14 s.
    const LIMIT: Duration = Duration::from_secs(10);
    const DEADLINE: Duration = Duration::from_secs(8);
    for (case, reason, code, last, error) in [
        ("user", Some("user"), 11, "EXECUTION_CANCELLED", None),
        (
            "timeout",
            Some("timeout"),
            10,
            "EXECUTION_FAILED",
            Some("limit.wall_clock"),
        ),
        (
            "node_shutdown",
            Some("node_shutdown"),
            10,
            "EXECUTION_FAILED",
            Some("node.shutdown"),
        ),
        (
            "own deadline",
            None,
            10,
            "EXECUTION_FAILED",
            Some("limit.wall_clock"),
        ),
    ] {
        let mut run = Run::new(&json!(["stubborn", recording("success"), 1]));
        run.start.grace_ms = 2_000;
        run.start.kill_grace_ms = 12_000;
        if reason.is_none() {
            run.input().timeout_ms = DEADLINE.as_millis() as u64;
        }
        let mut from = Instant::now();
        let mut limit = DEADLINE + LIMIT;
        let mut session = run.begin();
        session.until("AGENT_STARTED");
        let group = run.group();
        assert!(group.all_alive(), "{case}: the control, before the cancel");
        if let Some(reason) = reason {
            from = Instant::now();
            limit = LIMIT;
            session.cancel(reason);
        }
        let out = session.finish();
        group.wait_dead();
        let took = from.elapsed();
        assert!(took < limit, "{case}: {took:?}");
        assert_eq!(out.code, Some(code), "{case}: {}", out.stderr);
        assert_eq!(out.types().last(), Some(&last), "{case}");
        assert_eq!(out.failure(), error, "{case}");
        if let Some(EventPayload::ExecutionCancelled(p)) = out.events.last().map(|e| e.payload()) {
            assert!(p.confirmed, "{case}");
        }
    }
}

#[test]
fn t10a19_a_policy_that_asks_for_shell_approval_is_unsupported() {
    for mode in [ShellMode::Allowlist, ShellMode::Approval] {
        let mut run = Run::new(&json!(["exit", 0]));
        let marker = run.attempt.dir("out").join("agent-ran");
        run.set_mode(&json!(["write", marker, "x"]));
        run.policy(|p| p.shell.mode = mode);
        let out = run.complete();
        if mode == ShellMode::Allowlist {
            // The control: this agent leaves a mark when it starts.
            assert!(marker.is_file(), "{:?} {}", out.types(), out.stderr);
            continue;
        }
        assert_eq!(out.code, Some(12), "{}", out.stderr);
        assert_eq!(out.types(), ["EXECUTION_FAILED"]);
        assert_eq!(out.failure(), Some("policy.unsupported"));
        assert!(!marker.exists(), "an agent process started");
    }
}

/// Made at run time, so that no file of the repository holds text of a key format. The second value
/// is a part on one line that no escaping changes.
fn planted_keys() -> Vec<(&'static str, String, String)> {
    let plain = |format: &'static str, key: String| (format, key.clone(), key);
    let body = "Q2xvY2tXb3JrT3Jhbmdl".repeat(3);
    let pem = format!(
        "-----BEGIN {what} KEY-----\nMIIEvQIBADANBgkq{body}\n{body}\n-----END {what} KEY-----",
        what = "PRIVATE"
    );
    let claims = "eyJzdWIiOiJwbGFudGVkIiwiaWF0IjoxNzAwMDAwMDAwfQ";
    let jwt = format!(
        "{}.{claims}.{}",
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9", "Zm9yLXRlc3RzLW9ubHktbm90LWEtcmVhbC1zaWc"
    );
    vec![
        plain(
            "sk-ant",
            format!("sk-{}-api03-{}AA", "ant", "Xy9_".repeat(23)),
        ),
        plain("sk", format!("sk-{}", "T3st9aBc".repeat(6))),
        plain("AKIA", format!("AK{}TEST7EXAMPLE9KEY", "IA")),
        plain("github", format!("gh{}_{}", "p", "a1B2c3D4e5F6".repeat(3))),
        plain(
            "github fine-grained",
            format!(
                "github_{}_11ABCDEFG0123456789abc_{}z7w",
                "pat",
                "x9Y8".repeat(14)
            ),
        ),
        ("PEM", pem, format!("MIIEvQIBADANBgkq{body}")),
        ("JWT", jwt, claims.to_owned()),
    ]
}

/// The recording `success` with the key in the arguments of a call, its result, the text of the
/// model and the final result: each way from the agent into a frame.
fn success_that_says(key: &str) -> Vec<Value> {
    let mut messages = lines("success");
    let call = index_of(&messages, support::calls_a_tool);
    messages[call]["message"]["content"][0]["input"] = json!({"file_path": key});
    let result = index_of(&messages, |m| m["type"] == "user");
    messages[result]["message"]["content"][0]["content"] = json!(key);
    let text = index_of(&messages, |m| {
        m["message"]["content"][0]["type"] == "text" && m["type"] == "assistant"
    });
    messages[text]["message"]["content"][0]["text"] = json!(key);
    let last = index_of(&messages, |m| m["type"] == "result");
    messages[last]["result"] = json!(key);
    messages
}

fn holds(bytes: &[u8], part: &str) -> bool {
    bytes.windows(part.len()).any(|w| w == part.as_bytes())
}

/// The names of the frames and files of `out/` that hold `part`.
fn places_that_hold(part: &str, frames: &[u8], out_dir: &Path) -> Vec<String> {
    let mut places = Vec::new();
    if holds(frames, part) {
        places.push("a frame".to_owned());
    }
    for file in files_below(out_dir) {
        if holds(&std::fs::read(&file).expect("a file of out/"), part) {
            places.push(file.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    places
}

#[test]
fn t10a20_planted_keys_whole_or_split_reach_no_frame_and_no_file_of_out() {
    let mut leaks = Vec::new();
    for (format, key, part) in planted_keys() {
        for split in [false, true] {
            let case = format!("{format}, {}", if split { "split" } else { "whole" });
            let mut run = Run::new(&json!(["exit", 0]));
            let input = if split {
                run.set_mode(&json!(["split", key]));
                key.clone().into_bytes()
            } else {
                // A file as the agent leaves one, and everything it prints.
                let planted = run.attempt.dir("out").join("planted.txt");
                std::fs::write(planted, &key).expect("a file in out/");
                run.replay(&success_that_says(&key));
                std::fs::read(run.attempt.root.join("script.jsonl")).expect("the script")
            };
            // The control: the search finds the key where nothing redacted it.
            assert!(holds(&input, &part), "{case}: the search misses it");
            let out = run.complete();
            assert_eq!(out.code, Some(0), "{case}: {:?}", out.types());
            // The control: the key came through the worker and was replaced.
            let dir = run.attempt.dir("out");
            let transcript = std::fs::read(dir.join("transcript.ndjson")).expect("the transcript");
            // Collected, not asserted here: a leak and a missing replacement are reported together.
            if !holds(&transcript, "[REDACTED:") {
                leaks.push(format!("{case}: no replacement in the transcript"));
            }
            if !split && !holds(&out.frames, "[REDACTED:") {
                leaks.push(format!("{case}: no frame carries the replacement"));
            }
            for place in places_that_hold(&part, &out.frames, &dir) {
                leaks.push(format!("{case}: in {place}"));
            }
        }
    }
    assert!(leaks.is_empty(), "{leaks:#?}");
}

// Contract 2.7, no criterion of its own.

#[test]
fn evidence_replaces_what_stands_at_its_two_names() {
    let run = Run::new(&json!(["replay", recording("success")]));
    let out_dir = run.attempt.dir("out");
    let victim = run.attempt.dir("tmp").join("victim");
    std::fs::write(&victim, "untouched").expect("the victim");
    std::fs::create_dir(out_dir.join("result.json")).expect("a folder");
    std::fs::write(out_dir.join("result.json/inside"), "x").expect("a file");
    std::os::unix::fs::symlink(&victim, out_dir.join("transcript.ndjson")).expect("a link");

    let out = run.complete();
    assert_eq!(out.code, Some(0), "{}", out.stderr);
    assert_eq!(out.evidence(), ["result.json", "transcript.ndjson"]);
    for name in ["result.json", "transcript.ndjson"] {
        let found = std::fs::symlink_metadata(out_dir.join(name)).expect(name);
        assert!(found.is_file() && found.len() > 0, "{name}");
    }
    let result: Value =
        serde_json::from_slice(&std::fs::read(out_dir.join("result.json")).unwrap())
            .expect("result.json is JSON");
    assert_eq!(result["status"], "completed");
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "untouched");

    // What stood there was moved aside, not followed and not deleted.
    let moved: Vec<_> = std::fs::read_dir(&out_dir)
        .unwrap()
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with(".wb-removed-")
        })
        .collect();
    assert_eq!(moved.len(), 2, "{moved:?}");
    assert!(
        moved
            .iter()
            .any(|p| std::fs::read_link(p).is_ok_and(|to| to == victim))
    );
    assert!(
        moved
            .iter()
            .any(|p| std::fs::read(p.join("inside")).is_ok_and(|b| b == b"x"))
    );
}

#[test]
fn a_timeout_above_the_wall_clock_of_the_policy_is_refused() {
    for (timeout_ms, code, error) in [(60_000, 0, None), (60_001, 12, Some("input.invalid"))] {
        let mut run = Run::new(&json!(["replay", recording("success")]));
        run.policy(|p| p.limits.wall_clock_seconds = 60);
        run.input().timeout_ms = timeout_ms;
        let out = run.complete();
        assert_eq!(out.code, Some(code), "{timeout_ms}: {}", out.stderr);
        assert_eq!(out.failure(), error, "{timeout_ms}");
    }
}

#[test]
fn out_deleted_or_replaced_by_the_agent_gives_no_evidence_and_still_the_final_event() {
    for case in ["deleted", "a link"] {
        let mut run = Run::new(&json!(["exit", 0]));
        let victim = run.attempt.dir("tmp").join("victim");
        std::fs::create_dir(&victim).expect("the victim");
        if case == "deleted" {
            run.set_mode(&json!(["replace", "."]));
        } else {
            run.set_mode(&json!(["replace", ".", "link", victim]));
        }
        let out = run.complete();
        assert_eq!(out.code, Some(0), "{case}: {}", out.stderr);
        assert_eq!(out.types().last(), Some(&"EXECUTION_COMPLETED"), "{case}");
        assert_eq!(out.evidence(), [""; 0], "{case}");
        // Nothing was written through the link.
        let left = std::fs::read_dir(&victim).unwrap().count();
        assert_eq!(left, 0, "{case}");
    }
}
