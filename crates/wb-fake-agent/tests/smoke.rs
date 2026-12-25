//! Runs `wb-fake-agent` once (WB-010 task A-06). It also makes `cargo test --workspace` build the
//! binary before the tests of `wb-worker` look for it next to their own.

use std::io::Write as _;
use std::process::{Command, Stdio};

#[test]
fn the_fake_agent_takes_its_mode_from_the_prompt_on_stdin() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_wb-fake-agent"))
        .args(["--ignored", "arguments"])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("wb-fake-agent starts");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(b"a line before\nwb-fake-agent: [\"exit\", 7]\na line after\n")
        .expect("the prompt");
    let out = child.wait_with_output().expect("it ends");
    assert_eq!(out.status.code(), Some(7), "mode `exit` gives its code");
    assert!(out.stdout.is_empty(), "mode `exit` prints nothing");
}

/// `try` and `try child`: the report is in `out/try.json`, and an action that could not be tried
/// ends the agent with 2.
#[test]
fn the_fake_agent_reports_what_it_tried() {
    let out = std::env::temp_dir().join(format!("wbfa-smoke-{}", std::process::id()));
    let run = |mode: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_wb-fake-agent"))
            .env_clear()
            .env("WB_OUTPUT_DIR", &out)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("wb-fake-agent starts");
        writeln!(child.stdin.take().expect("stdin"), "wb-fake-agent: {mode}").expect("the prompt");
        let ended = child.wait_with_output().expect("it ends");
        let report = std::fs::read_to_string(out.join("try.json")).expect("a report");
        (ended, report)
    };
    for mode in [
        r#"["try", "read", "/no/such/path"]"#,
        r#"["try", "child", "read", "/no/such/path"]"#,
    ] {
        let (ended, report) = run(mode);
        assert_eq!(ended.status.code(), Some(0), "{mode}: {ended:?}");
        assert!(report.contains(r#""errno":2"#), "{mode}: {report}");
        assert!(report.contains(r#""tried":true"#), "{mode}: {report}");
        let stream = String::from_utf8_lossy(&ended.stdout);
        assert_eq!(stream.lines().count(), 2, "init and result only: {stream}");
    }
    for mode in [
        r#"["try", "syscall", "not-a-call"]"#,
        r#"["try", "child", "worker-mem"]"#,
        r#"["try", "child", "read"]"#,
    ] {
        let (ended, report) = run(mode);
        assert_eq!(ended.status.code(), Some(2), "{mode}: {ended:?}");
        assert!(report.contains(r#""tried":false"#), "{mode}: {report}");
    }
    std::fs::remove_dir_all(out).expect("removed");
}
