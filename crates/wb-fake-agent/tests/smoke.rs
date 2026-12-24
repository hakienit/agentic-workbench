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
