//! The test double of the agent CLI (docs/specs/WB-010-tasks.md 2.9).
//!
//! A test tool: it opens a connection, or reads outside its workspace, only where the mode of a test
//! asks for it (`try`). It is not in a release image: the Dockerfile builds and copies `wb-server`
//! only, and CI-01 refuses a product crate that depends on this one.
//!
//! `--version` as the only argument: the version line of the CLI that the recordings are of, and
//! exit 0; the health check of the adapter asks for it. Any other arguments are ignored. It reads
//! stdin to the end, as the CLI does with `-p`, and takes its mode from the first line that starts
//! with `wb-fake-agent: `, followed by a JSON array:
//!
//! - `["replay", file]`: the file, unchanged; exit 1 if its last `result` has `is_error` true, else 0.
//! - `["die-after", file, n]`: n lines, then exit 1.
//! - `["exit", code]`: nothing. `["garbage"]`: one line that is not JSON, exit 0.
//! - `["hang", file, n]`: n lines, then waits. On SIGINT a `result` with `aborted_tools`, exit 0.
//!   `["hang", file, n, text]` writes `text` to `marker` in `out/`, `../home/` and `../tmp/` first,
//!   before the first line (also `stubborn`).
//! - `["stubborn", file, n]`: as `hang`, but it and a child ignore SIGINT; their two pids, one per
//!   line, are in `out/pids` before the first line is printed.
//! - `["dump"]`: `out/dump.json` with `args` and `env`, then a success.
//! - `["write", path, text]`: writes the file (path from `out/`; `../home/...` is in `HOME`), reports
//!   a `Write` call, then a success.
//! - `["tool", name, "denied" | "ran"]`: one call of that tool, then a success.
//! - `["split", text]`: the text in one message, written in two parts with a pause inside the text;
//!   also in `out/split.txt`. Then a success.
//! - `["replace", path]`, `["replace", path, "dir"]`, `["replace", path, "link", target]`: removes
//!   what is at the path (from `out/`; `.` is `out/` itself), puts a directory or a link there, then a
//!   success.
//! - `["steps", count, interval_ms]`: the numbers 1 to `count` (1 to 1000), one every `interval_ms`
//!   (10 to 10000; `count` times it at most 600 s), one per line in `out/steps.progress`, each
//!   flushed when made, step 1 at once. Then a success. Nothing else rides along; it runs as an
//!   execution of its own, beside one that holds a bomb.
//! - `["try", kind, ...]`: one action of the sandbox tests, reported in `out/try.json`; see
//!   `probe.rs`. Then a success; exit 2 if the action could not be tried. The kinds:
//!   - files: `read path`, `write path`, `create path`, `rename from to`, `link from to`;
//!   - connections: `tcp ip:port`, `unix path`, `abstract name`, `udp ip:port bytes` (`answered`),
//!     `proxy host:port` (`CONNECT` through `HTTP_PROXY`; `status` instead of `errno`);
//!     `proxy host:port bytes` sends `bytes` after a `200` and reports `received` (at most 1 KiB,
//!     also what came with the head) and `closed`, within one deadline of 30 s. `bytes` is a
//!     string, or a list of numbers and `{"repeat": [byte, count]}`, at most 1 MiB; anything
//!     else is an error;
//!   - processes: `scan environ|cmdline marker` (`found`, `read`, `unreadable`), `caps`;
//!   - the worker, which is the parent: `worker-mem`, `worker-fd number bytes`, `fds`;
//!   - `syscall name...` (`calls`): the entries of the filter, `above-highest` as `above-highest:N`;
//!   - `detach mark` or `detach mark hang` (`pid`, `group`, `session`);
//!   - `child kind ...`: the same file action, made by a child of the agent.
//!   - `fork-bomb seconds in-a-limit` and `eat-memory megabytes_per_step in-a-limit`: for the limit
//!     tests only. Without the last word, and off Linux, they are not tried. They wait for the file
//!     `go` in `out/`, which holds the limit the test read (`pids.max`, or `memory.max` in bytes;
//!     empty, `max` or text: not tried), and end at the file `stop` there. `fork-bomb` ends after 60 s
//!     or above 4 times the limit, and reports `highest`, `ended`; `eat-memory` ends after 120 s,
//!     holds at most 2 times the limit and 16 GiB, and appends the total in MiB per step to
//!     `out/eat-memory.progress`.

// `probe::raw_call` is the one exception.
#![deny(unsafe_code)]

mod probe;

use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::signal::unix::{SignalKind, signal};

const PREFIX: &str = "wb-fake-agent: ";
const CALL_ID: &str = "toolu_fake_1";
/// `hang` and `stubborn` end by themselves, so a failed test leaves no process for ever.
const MAX_WAIT: Duration = Duration::from_secs(600);
const SPLIT_PAUSE: Duration = Duration::from_millis(100);

fn main() -> ExitCode {
    // A process of the fork bomb of `probe.rs` reads no stdin and has no runtime.
    if let Some(code) = probe::bomb_node() {
        return ExitCode::from(code);
    }
    // Before the runtime, which opens descriptors of its own.
    start(probe::open_above_two(Path::new("/proc/self/fd")))
}

#[tokio::main(flavor = "current_thread")]
async fn start(fds: Option<Vec<Value>>) -> ExitCode {
    match run(fds.as_deref()).await {
        Ok(code) => ExitCode::from(code),
        Err(why) => {
            eprintln!("wb-fake-agent: {why}");
            ExitCode::from(2)
        }
    }
}

async fn run(fds: Option<&[Value]>) -> Result<u8, String> {
    if std::env::args_os().skip(1).collect::<Vec<_>>() == ["--version"] {
        let out = writeln!(std::io::stdout(), "2.1.346 (Claude Code)");
        return out.map(|()| 0).map_err(|e| format!("stdout: {e}"));
    }
    let mut prompt = Vec::new();
    std::io::stdin()
        .read_to_end(&mut prompt)
        .map_err(|e| format!("stdin: {e}"))?;
    let mode = mode_of(&String::from_utf8_lossy(&prompt))?;
    let text = |i: usize| {
        mode.get(i)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("item {i} of the mode is no string"))
    };
    let number = |i: usize| {
        mode.get(i)
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("item {i} of the mode is no number"))
    };
    let file = |i: usize| {
        let path = text(i)?;
        fs::read(path).map_err(|e| format!("{path}: {e}"))
    };
    let name = text(0)?;
    match name {
        "replay" => {
            let recording = file(1)?;
            print(&recording);
            return Ok(u8::from(ends_in_error(&recording)));
        }
        "die-after" => {
            print(first_lines(&file(1)?, number(2)?));
            return Ok(1);
        }
        "exit" => return u8::try_from(number(1)?).map_err(|e| format!("exit code: {e}")),
        "garbage" => {
            print(b"this is not JSON\n");
            return Ok(0);
        }
        "hang" | "stubborn" => {
            // The handler comes before the first line: from here on SIGINT never ends the process.
            let mut sigint = signal(SignalKind::interrupt()).map_err(|e| format!("signal: {e}"))?;
            let recording = file(1)?;
            let lines = first_lines(&recording, number(2)?);
            if mode.len() > 3 {
                leave_marker(&out_dir()?, text(3)?)?;
            }
            if name == "stubborn" {
                let _child = start_stubborn_child()?;
                print(lines);
                // SIGINT is never looked at, so it does nothing.
                tokio::time::sleep(MAX_WAIT).await;
            } else {
                print(lines);
                tokio::select! {
                    _ = sigint.recv() => {
                        say(&result("error_during_execution", true, "aborted_tools"));
                        return Ok(0);
                    }
                    () = tokio::time::sleep(MAX_WAIT) => {}
                }
            }
            return Err("nothing ended the wait".into());
        }
        _ => {}
    }

    // The modes below say that they started, do one thing and end with a success.
    let init = json!({"type": "system", "subtype": "init", "session_id": "fake-session",
        // Empty: the arguments are ignored, so no name here could be checked against `--tools`.
        "tools": [], "mcp_servers": [], "model": "fake-model", "claude_code_version": "2.1.346"});
    match name {
        "dump" => {
            say(&init);
            let args: Vec<String> = std::env::args_os()
                .skip(1)
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            let env: serde_json::Map<String, Value> = std::env::vars_os()
                .map(|(k, v)| {
                    let value = Value::from(v.to_string_lossy().into_owned());
                    (k.to_string_lossy().into_owned(), value)
                })
                .collect();
            put(
                out_dir()?.join("dump.json"),
                &json!({"args": args, "env": env}).to_string(),
            )?;
        }
        "write" => {
            let path = out_dir()?.join(text(1)?);
            let content = text(2)?;
            put(path.clone(), content)?;
            say(&init);
            call("Write", json!({"file_path": path, "content": content}));
            answer(false);
        }
        "tool" => {
            let tool = text(1)?;
            let denied = match text(2)? {
                "denied" => true,
                "ran" => false,
                other => return Err(format!("`denied` or `ran`, not `{other}`")),
            };
            say(&init);
            // A command that no policy of the tests allows.
            let input = match tool {
                "Bash" => json!({"command": "touch denied.txt"}),
                _ => json!({}),
            };
            call(tool, input);
            if denied {
                say(&json!({"type": "system", "subtype": "permission_denied",
                    "session_id": "fake-session", "tool_name": tool, "tool_use_id": CALL_ID}));
            }
            answer(denied);
        }
        "split" => {
            let part = text(1)?;
            put(out_dir()?.join("split.txt"), part)?;
            say(&init);
            let line = assistant(&json!([{"type": "text", "text": part}])).to_string() + "\n";
            let at = middle_of_text(&line, part);
            print(&line.as_bytes()[..at]);
            tokio::time::sleep(SPLIT_PAUSE).await;
            print(&line.as_bytes()[at..]);
        }
        "replace" => {
            let out = out_dir()?;
            let at = match text(1)? {
                "." => out,
                path => out.join(path),
            };
            let removed = match fs::symlink_metadata(&at) {
                Ok(found) if found.is_dir() => fs::remove_dir_all(&at),
                Ok(_) => fs::remove_file(&at),
                Err(_) => Ok(()),
            };
            let made = removed.and_then(|()| match mode.get(2).and_then(Value::as_str) {
                None => Ok(()),
                Some("dir") => fs::create_dir(&at),
                Some("link") => std::os::unix::fs::symlink(text(3).unwrap_or_default(), &at),
                Some(_) => Err(std::io::ErrorKind::InvalidInput.into()),
            });
            made.map_err(|e| format!("{}: {e}", at.display()))?;
            say(&init);
        }
        "steps" => {
            say(&init);
            probe::steps(&mode, &out_dir()?)?;
        }
        "try" => {
            say(&init);
            probe::run(&mode[1..], fds, &out_dir()?)?;
        }
        other => return Err(format!("unknown mode `{other}`")),
    }
    say(&result("success", false, "completed"));
    Ok(0)
}

fn mode_of(prompt: &str) -> Result<Vec<Value>, String> {
    let line = prompt
        .lines()
        .find_map(|line| line.strip_prefix(PREFIX))
        .ok_or("no mode line on stdin")?;
    serde_json::from_str(line).map_err(|e| format!("mode line: {e}"))
}

/// Writes and flushes. A reader that is gone is no error: the worker may stop reading at any time.
fn print(bytes: &[u8]) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(bytes).and_then(|()| out.flush());
}

fn say(message: &Value) {
    print(format!("{message}\n").as_bytes());
}

fn assistant(content: &Value) -> Value {
    json!({"type": "assistant", "session_id": "fake-session", "parent_tool_use_id": null,
        "message": {"id": "msg_fake_1", "type": "message", "role": "assistant",
            "model": "fake-model", "content": content,
            "usage": {"input_tokens": 1, "output_tokens": 1}}})
}

fn call(tool: &str, input: Value) {
    say(&assistant(
        &json!([{"type": "tool_use", "id": CALL_ID, "name": tool, "input": input}]),
    ));
}

/// The result of the call: the CLI's refusal, or a tool that ran after its `accept`.
fn answer(refused: bool) {
    let content = if refused { "refused" } else { "ran" };
    let mut message = json!({"type": "user", "session_id": "fake-session",
        "parent_tool_use_id": null, "message": {"role": "user", "content":
            [{"type": "tool_result", "tool_use_id": CALL_ID, "content": content,
              "is_error": refused}]}});
    if !refused {
        message["tool_result_meta"] =
            json!([{"id": CALL_ID, "permission_decision": {"decision": "accept"}}]);
    }
    say(&message);
}

fn result(subtype: &str, is_error: bool, terminal_reason: &str) -> Value {
    json!({"type": "result", "subtype": subtype, "is_error": is_error,
        "terminal_reason": terminal_reason, "result": "done", "session_id": "fake-session",
        "num_turns": 1, "total_cost_usd": 0.0, "permission_denials": [],
        "usage": {"input_tokens": 1, "output_tokens": 1}})
}

fn first_lines(bytes: &[u8], n: u64) -> &[u8] {
    let n = usize::try_from(n).unwrap_or(usize::MAX);
    let end = bytes
        .split_inclusive(|b| *b == b'\n')
        .take(n)
        .map(<[u8]>::len)
        .sum();
    &bytes[..end]
}

/// SP-02 section 5: the CLI exits 1 when its last `result` is an error.
fn ends_in_error(recording: &[u8]) -> bool {
    recording
        .split(|b| *b == b'\n')
        .rev()
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
        .find(|message| message["type"] == "result")
        .is_some_and(|message| message["is_error"] == true)
}

/// Where to cut the line so that the pause falls inside the text.
fn middle_of_text(line: &str, text: &str) -> usize {
    let quoted = Value::from(text).to_string();
    let inner = &quoted[1..quoted.len() - 1];
    line.find(inner).map_or(line.len(), |at| at + inner.len()) - inner.len() / 2
}

fn out_dir() -> Result<PathBuf, String> {
    let dir = std::env::var_os("WB_OUTPUT_DIR").ok_or("WB_OUTPUT_DIR is not set")?;
    Ok(dir.into())
}

/// `text` in `marker` of `out/`, of `home/` and of `tmp/`, which lie beside it.
fn leave_marker(out: &Path, text: &str) -> Result<(), String> {
    for place in ["marker", "../home/marker", "../tmp/marker"] {
        put(out.join(place), text)?;
    }
    Ok(())
}

fn put(path: PathBuf, content: &str) -> Result<(), String> {
    path.parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(&path, content))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// A child in the same process group that ignores SIGINT; writes `out/pids` once it does.
fn start_stubborn_child() -> Result<Child, String> {
    // `sleep` inherits the ignored signal; `ready` says that the trap is set.
    let script = format!(
        "trap '' INT; echo ready; exec /bin/sleep {}",
        MAX_WAIT.as_secs()
    );
    let mut child = Command::new("/bin/sh")
        .args(["-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("the child: {e}"))?;
    let stdout = child.stdout.take().ok_or("the child has no stdout")?;
    BufReader::new(stdout)
        .read_line(&mut String::new())
        .map_err(|e| format!("the child: {e}"))?;
    let pids = format!("{}\n{}\n", std::process::id(), child.id());
    put(out_dir()?.join("pids"), &pids)?;
    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mode_is_the_first_line_with_the_prefix() {
        let mode = mode_of("x\nwb-fake-agent: [\"exit\", 7]\nwb-fake-agent: [\"dump\"]\n").unwrap();
        assert_eq!(mode, [json!("exit"), json!(7)]);
        assert!(mode_of("no mode").is_err());
        assert!(mode_of("wb-fake-agent: exit").is_err());
    }

    #[test]
    fn lines_the_exit_code_and_the_cut() {
        let recording = b"{\"type\":\"result\",\"is_error\":true}\nnot json\n\
            {\"type\":\"result\",\"is_error\":false}\n{\"type\":\"system\",\"is_error\":true}\n";
        assert!(!ends_in_error(recording));
        assert!(ends_in_error(first_lines(recording, 2)));
        assert_eq!(first_lines(recording, 0), b"");
        assert_eq!(first_lines(recording, 99), recording);
        let text = "sk-ant-\"api\"\n0123456789";
        let line = assistant(&json!([{"type": "text", "text": text}])).to_string();
        let (head, tail) = line.split_at(middle_of_text(&line, text));
        assert!(
            head.contains("sk-ant-") && !head.contains("0123456789"),
            "{head}"
        );
        assert!(tail.contains("0123456789"), "{tail}");
    }

    #[test]
    fn a_marker_is_left_in_out_home_and_tmp() {
        let root = std::env::temp_dir().join(format!("wbfa-marker-{}", std::process::id()));
        for folder in ["out", "home", "tmp"] {
            fs::create_dir_all(root.join(folder)).expect("folder");
        }
        leave_marker(&root.join("out"), "secret").expect("marker");
        for folder in ["out", "home", "tmp"] {
            let found = fs::read_to_string(root.join(folder).join("marker"));
            assert_eq!(found.as_deref().ok(), Some("secret"), "{folder}");
        }
        fs::remove_dir_all(root).expect("removed");
    }
}
