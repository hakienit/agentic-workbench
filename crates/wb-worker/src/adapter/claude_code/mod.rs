//! The `claude-code` adapter (docs/specs/WB-010-tasks.md 2.8, task A-04).

mod args;
mod health;
mod translate;

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use tokio::sync::mpsc;

use wb_domain::adapter::{AdapterHealth, AgentError, AgentExecutionInput, AgentExecutionOutput};
use wb_domain::error::ErrorCode;
use wb_domain::event::OutputStatus;
use wb_domain::ids::AgentExecutionId;
use wb_domain::values::AgentFrameworkId;

use self::args::{Rules, error};
use self::translate::{Action, Limits, Translator};
use super::{AgentEvent, AgentExecutionContext, AgentFrameworkAdapter, AgentLine, AgentProcess};

type Queue = mpsc::UnboundedSender<(AgentExecutionId, AgentEvent)>;

pub struct ClaudeCode {
    /// Absolute. `None`: there is no CLI to start.
    binary: Option<PathBuf>,
}

/// `set`: the value of `WB_ADAPTER_CLAUDE_CODE_BINARY`; unset, `claude` of `path`, if given. A relative
/// value or entry would be read from `repo/`, which is the repository's to fill.
fn resolve(set: Option<OsString>, path: Option<OsString>) -> Option<PathBuf> {
    if let Some(set) = set.filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(set)).filter(|p| p.is_absolute());
    }
    let runs = |p: &PathBuf| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    std::env::split_paths(&path?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("claude"))
        .find(runs)
}

impl ClaudeCode {
    /// For `run`: the CLI of `WB_ADAPTER_CLAUDE_CODE_BINARY` and no other, so that a script by
    /// hand starts no real CLI outside a sandbox. Looked up once.
    pub fn for_run(env: impl Fn(&str) -> Option<OsString>) -> Self {
        Self {
            binary: resolve(env("WB_ADAPTER_CLAUDE_CODE_BINARY"), None),
        }
    }

    /// For `--capabilities`, which starts no session: `claude` of `PATH`, but only when no variable
    /// of `names` (every variable that is set) names a CLI. Where only another adapter is
    /// configured, or an id is mistyped, nothing of `PATH` is run.
    pub fn for_capabilities(
        env: impl Fn(&str) -> Option<OsString>,
        names: impl IntoIterator<Item = OsString>,
    ) -> Self {
        let named = names.into_iter().any(|name| {
            let name = name.to_str();
            name.is_some_and(|n| n.starts_with("WB_ADAPTER_") && n.ends_with("_BINARY"))
        });
        Self {
            binary: resolve(
                env("WB_ADAPTER_CLAUDE_CODE_BINARY"),
                env("PATH").filter(|_| !named),
            ),
        }
    }

    fn start(
        &self,
        input: &AgentExecutionInput,
        rules: &Rules,
        ctx: &AgentExecutionContext,
    ) -> Result<AgentProcess, AgentError> {
        let Some(binary) = &self.binary else {
            return Err(error(
                ErrorCode::RuntimeUnavailable,
                "there is no CLI at an absolute path",
            ));
        };
        let workspace: &Path = &ctx.spawner.workspace;
        let files = args::write_run_files(&workspace.join("run"), rules, input).map_err(|_| {
            error(
                ErrorCode::SandboxSetupFailed,
                "the files of the agent cannot be written",
            )
        })?;
        ctx.spawner.spawn(
            binary,
            &args::argv(rules, input, &files),
            &args::env(|name| std::env::var_os(name)),
            args::prompt(input, &workspace.join("out")),
        )
    }
}

/// `Kill` and `Stop` act at once; the events only join the queue, in their order.
fn apply(actions: Vec<Action>, process: &mut AgentProcess, events: &Queue) {
    for action in actions {
        match action {
            // Fails when the sender is gone, and it outlives this.
            Action::Send(execution, event) => drop(events.send((execution, event))),
            Action::Stop => process.stop(),
            Action::Kill => process.kill(),
        }
    }
}

/// The stream of the agent to its end. It never waits for the daemon, so the limits of the
/// tripwire are checked on time however slowly events leave.
async fn watch(
    mut translator: Translator,
    mut process: AgentProcess,
    cancel: &tokio::sync::watch::Receiver<bool>,
    events: Queue,
) -> AgentExecutionOutput {
    // A cancel needs no branch: the runtime stops the group, and the stream then ends.
    let exit = loop {
        let deadline = translator.deadline();
        tokio::select! {
            // Lines first: a refusal that waits in the pipe is read before its time is up.
            biased;
            line = process.next() => match line {
                AgentLine::Json(message) => translator.line(&message, Instant::now()),
                AgentLine::Garbage => translator.garbage(),
                AgentLine::Eof(status) => break status,
            },
            () = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now).into()),
                if deadline.is_some() => {}
        }
        // After a line too: a stream that never pauses must not hold the clock back.
        translator.tick(Instant::now());
        apply(translator.take(), &mut process, &events);
    };
    let (actions, output) = translator.finish(exit, *cancel.borrow(), Instant::now());
    apply(actions, &mut process, &events);
    output
}

impl AgentFrameworkAdapter for ClaudeCode {
    fn framework_id(&self) -> AgentFrameworkId {
        AgentFrameworkId::parse("claude-code").expect("a valid id")
    }

    fn validate(&self, input: &AgentExecutionInput) -> Result<(), AgentError> {
        args::validate(input)
    }

    async fn execute(
        &self,
        input: AgentExecutionInput,
        ctx: AgentExecutionContext,
    ) -> AgentExecutionOutput {
        let execution_id = input.execution_id;
        // The runtime has called `validate`.
        let rules = Rules::new(&input, ctx.tool_timeout);
        let process = match self.start(&input, &rules, &ctx) {
            Ok(process) => process,
            Err(e) => {
                return AgentExecutionOutput {
                    execution_id,
                    status: OutputStatus::Failed,
                    result: None,
                    error: Some(e),
                    usage: None,
                };
            }
        };
        let limits = Limits {
            events: ctx.max_events,
            bytes: ctx.max_event_bytes,
        };
        let redactor = ctx.spawner.redactor.clone();
        let translator = Translator::new(rules, execution_id, Instant::now(), redactor, limits);
        // No bound of its own: the translator ends the run at the limits of the snapshot.
        let (queue, mut queued) = mpsc::unbounded_channel();
        let send = async {
            while let Some((execution, event)) = queued.recv().await {
                ctx.events.send(execution, event).await;
            }
        };
        let (output, ()) = tokio::join!(watch(translator, process, &ctx.cancel, queue), send);
        output
    }

    /// The runtime stops the agent: `ctx.cancel` and the ladder of the spawner. Idempotent.
    async fn cancel(&self, _execution_id: AgentExecutionId) -> Result<(), AgentError> {
        Ok(())
    }

    async fn health_check(&self) -> AdapterHealth {
        health::check(self.framework_id(), self.binary.as_deref()).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::*;
    use crate::adapter::{AgentSpawner, EventSink};
    use crate::artifacts::Transcript;
    use crate::events::Events;
    use crate::process::Control;
    use crate::redact::Redactor;
    use crate::testing::Temp;

    #[test]
    fn only_an_absolute_cli_is_found() {
        let temp = Temp::new();
        let put = |dir: &str, mode: u32| {
            std::fs::create_dir(temp.path(dir)).unwrap();
            let file = temp.path(dir).join("claude");
            std::fs::write(&file, "").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
            file
        };
        let (plain, real) = (put("plain", 0o600), put("real", 0o700));
        let set = |value: &str| resolve(Some(value.into()), None);
        assert_eq!(set("claude"), None);
        assert_eq!(set("bin/claude"), None);
        assert_eq!(set(real.to_str().unwrap()), Some(real.clone()));
        let dirs = [
            temp.path("none"),
            plain.parent().unwrap().into(),
            temp.path("real"),
        ];
        let path = std::env::join_paths(dirs).unwrap();
        assert_eq!(resolve(None, Some(path.clone())), Some(real.clone()));
        assert_eq!(resolve(Some(OsString::new()), Some(path)), Some(real));
        assert_eq!(resolve(None, None), None);
        // A relative entry is not looked in, also when it leads to a CLI.
        let up = "../".repeat(std::env::current_dir().unwrap().components().count() - 1);
        let relative = format!(
            "{up}{}",
            temp.path("real")
                .display()
                .to_string()
                .trim_start_matches('/')
        );
        assert!(Path::new(&relative).join("claude").is_file());
        assert_eq!(resolve(None, Some(format!(":{relative}").into())), None);
    }

    fn call(id: &str, name: &str, input: Value) -> Value {
        json!({"type": "assistant", "parent_tool_use_id": null, "message":
            {"id": id, "content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}})
    }

    fn result_of(id: &str, decision: &str) -> Value {
        json!({"type": "user", "tool_result_meta":
            [{"id": id, "permission_decision": {"decision": decision}}],
            "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": ""}]}})
    }

    /// The adapter over a CLI that prints `init` and `lines` at once and then stays for 4 s, while
    /// nothing reads the daemon's side for 5 s. Gives: whether the CLI lived those 4 s, the output
    /// and the number of events.
    async fn unread(lines: &[Value]) -> (bool, AgentExecutionOutput, usize) {
        let temp = Temp::new();
        for dir in ["run", "repo", "home", "tmp", "out"] {
            std::fs::create_dir(temp.path(dir)).unwrap();
        }
        let init = json!({"type": "system", "subtype": "init", "tools": [], "mcp_servers": [],
            "claude_code_version": "2.1.346"});
        let text: String = std::iter::once(&init)
            .chain(lines)
            .map(|l| format!("{l}\n"))
            .collect();
        std::fs::write(temp.path("lines"), text).unwrap();
        let marker = temp.path("alive");
        let cli = temp.path("cli");
        let script = format!(
            "#!/bin/sh\ncat '{}'\nsleep 4\ntouch '{}'\n",
            temp.path("lines").display(),
            marker.display(),
        );
        std::fs::write(&cli, script).unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();

        // Room for one frame, and nobody reads it for now.
        let (out, mut frames) = mpsc::channel(1);
        let start = crate::ipc::parse_start(crate::ipc::tests::start())
            .ok()
            .unwrap();
        let execution = start.ids.execution.to_string();
        let events = Events::new(start.ids, Arc::new(Redactor::new(None)), out);
        let (_cancel, cancelled) = tokio::sync::watch::channel(false);
        let ctx = AgentExecutionContext {
            events: EventSink::new(Arc::new(events)),
            spawner: AgentSpawner {
                workspace: temp.path(""),
                egress_proxy_url: String::new(),
                control: Control::new(Duration::from_secs(1), Duration::from_secs(3)),
                transcript: Arc::new(Mutex::new(
                    Transcript::create(&temp.path("run"), 1 << 20).unwrap(),
                )),
                redactor: Arc::new(Redactor::new(None)),
                used: false.into(),
            },
            cancel: cancelled,
            tool_timeout: Duration::from_secs(30),
            max_events: 1000,
            max_event_bytes: 1 << 20,
        };
        let input = args::tests::input(|v| {
            v["executionId"] = json!(execution);
            v["agentDefinition"]["subagents"] = json!([]);
        });
        let adapter = ClaudeCode { binary: Some(cli) };
        let drain = async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let mut sent = 0;
            while frames.recv().await.is_some() {
                sent += 1;
            }
            sent
        };
        let (output, sent) = tokio::join!(adapter.execute(input, ctx), drain);
        // Read at the end: a killed agent never writes it, one that lived always has.
        (marker.exists(), output, sent)
    }

    #[test]
    fn only_capabilities_looks_for_the_cli_in_path() {
        let temp = Temp::new();
        let cli = temp.path("claude");
        std::fs::write(&cli, "").unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path_only = |name: &str| (name == "PATH").then(|| temp.path("").into());
        assert_eq!(ClaudeCode::for_run(path_only).binary, None);
        let found = ClaudeCode::for_capabilities(path_only, []).binary;
        assert_eq!(found, Some(temp.path("").join("claude")));
        let set = |_: &str| Some(cli.clone().into_os_string());
        assert_eq!(ClaudeCode::for_run(set).binary, Some(cli.clone()));
    }

    #[test]
    fn a_named_cli_of_any_adapter_keeps_capabilities_out_of_path() {
        let temp = Temp::new();
        let cli = temp.path("claude");
        std::fs::write(&cli, "").unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path_only = |name: &str| (name == "PATH").then(|| temp.path("").into());
        let found = |name: &str| {
            let names = ["HOME".into(), name.into()];
            ClaudeCode::for_capabilities(path_only, names).binary
        };
        // Another adapter, and this one under a mistyped id.
        for name in ["WB_ADAPTER_FAKE_BINARY", "WB_ADAPTER_CLAUDE_CDOE_BINARY"] {
            assert_eq!(found(name), None, "{name}");
        }
        // Variables that name no CLI change nothing.
        for name in ["WB_ADAPTER_CLAUDE_CODE_HOME", "MY_BINARY"] {
            assert_eq!(found(name), Some(temp.path("").join("claude")), "{name}");
        }
    }

    #[tokio::test]
    async fn a_daemon_that_reads_nothing_holds_up_no_limit() {
        // Several events before it: one alone would not fill a queue of any size.
        let (alive, output, sent) = unread(&[
            call("a", "Read", json!({})),
            result_of("a", "accept"),
            call("c", "Read", json!({})),
            result_of("c", "accept"),
            call("d", "Read", json!({})),
            result_of("d", "accept"),
            // Forbidden, and never refused.
            call("b", "Bash", json!({"command": "id"})),
        ])
        .await;
        assert!(!alive, "the agent ran on while the daemon read nothing");
        assert_eq!(output.error.unwrap().code, ErrorCode::PolicyViolation);
        // Started, four calls and the end.
        assert_eq!(sent, 6);
    }

    #[tokio::test]
    async fn a_daemon_that_reads_nothing_causes_no_false_breach() {
        let (alive, output, _) = unread(&[
            call("a", "Read", json!({})),
            call("c", "Read", json!({})),
            call("d", "Read", json!({})),
            call("b", "Bash", json!({"command": "id"})),
            // Their events cannot leave yet; the refusal of `b` is behind them in the stream.
            result_of("a", "accept"),
            result_of("c", "accept"),
            result_of("d", "accept"),
            json!({"type": "rate_limit_event"}),
            result_of("b", "reject"),
            json!({"type": "result", "subtype": "success", "is_error": false, "result": ""}),
        ])
        .await;
        assert!(alive);
        assert_eq!(output.error, None);
    }
}
