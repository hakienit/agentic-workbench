# WB-010 tasks: part A (the worker and the `claude-code` adapter) and part B (the daemon supervises workers)

Part A is sections 1 to 8, part B sections 9 to 15.

Spec: `docs/specs/WB-010.md` (approved 2026-12-24). Architect: 2026-12-24. Scope of sections 1 to 8: criteria 10A-01 to 10A-20 only; parts C to E get their split later. Security review of this split: 2026-12-24, its findings are in the text. Status (2026-12-24): A-01 to A-05 built; security review of A-01, A-03 and A-04 accepted, code review of A-03 done; the rest open. No new ADR, crate, route, migration or process. Contracts: C1 and C2 change once (entry 6 of `docs/p0/contracts/change-procedure.md`); C3 to C6 stay.

"Believed" marks a fact that nobody checked. The task that needs it proves it.

## 1. Order

| Step | Tasks | Notes |
|---|---|---|
| 1 | A-01, A-02 | One merge: without A-02 the tests of `wb-proto` do not compile |
| 1b | Architect | Copies the C1 and C2 hashes from the freeze test into `freeze.json`. Until then that test is red (planned) |
| 2 | A-03 step 1 | Manifests, `adapter/mod.rs` (2.4) and a compiling skeleton. Small, merged first |
| 3 | A-03 rest, A-04, A-05, A-06 | In parallel, no common file. A-06 can write the harness from section 2 and turn green as the others land |

It can run beside WB-009: the only common file is `Cargo.lock`. One cargo build at a time on the Mac.

## 2. Contracts

### 2.1 C1 and C2 (A-01, A-02)

The fields are those of entry 6 of `change-procedure.md` and of WB-010 "10-T-4", to the letter. In `DispatchTaskPayload` (domain) the three ids stand first. In `command_from_proto` an empty id is `ConvertError::Missing("organizationId")` (`"workspaceId"`, `"projectId"`), a malformed one `ConvertError::Invalid` with the same name. `IpcStart` has no converter; the worker checks it (2.3).

### 2.2 `crates/wb-domain/src/adapter.rs` (A-01)

The types of 03 §3, serde camelCase with `deny_unknown_fields`, words by `str_enum!`, no IO: `AgentExecutionInput`, `AgentDefinitionSpec`, `SubagentSpec`, `ToolDefinition`, `Permission`, `AgentError`, `AgentExecutionOutput`, `AdapterHealth`, and the enums they name. Differences from 03:
- `AgentError.code` is the existing `ErrorCode`. No second list of codes.
- No `framework_detail`: the event payloads have no field for it, and 10A-08 forbids it there. The detail is in the transcript.
- Usage is the existing `event::ResourceUsage`.
- `AgentExecutionOutput` has no serde: it stays inside the worker, which turns it into events and `result.json`.
- `AdapterHealth` also holds `repoConfigPaths` (03 §11.6).
- `workspacePath` is a string, empty until the daemon fills it.
- `ModelUsage` has no cache token counts, because the frozen `event.rs` (C3) has none.

The words (03 §3 names the variants, not their JSON form; fixed here on 2026-12-24):

| Field | Words |
|---|---|
| `ToolDefinition.kind` | `framework_builtin`, `platform` |
| `ToolDefinition.approval` | `never`, `required` |
| `Permission.resource` | `filesystem`, `network`, `shell`, `tool`, `secret` |
| `Permission.access` | `read`, `write`, `execute`, `connect`, `use` |
| `Permission.effect` | `allow`, `deny`, `ask` |
| `AdapterHealth.status` | `healthy`, `degraded`, `unavailable` |
| `AdapterHealth.capabilities` | `subagents`, `structured_output`, `in_band_approval`, `token_usage` |
| `AdapterHealth.implementation` | `claude_code`, `acp` (the existing `entity::AdapterImpl`) |

The types also read the JSON that `pbjson` writes for C1, so nobody copies field by field: `timeoutMs`, `attempt` and `fence` of the input as a number or as decimal text; `timeoutMs` of a tool also as a float, because `tools` travel as `google.protobuf.Struct`; `prompt`, `context`, `tools`, `permissions` and `workspacePath` may be absent. A negative number, a fraction or text that is not a number is refused. `version` and `maxTurns` need no such reader: `AgentDefinitionSpec` is a proto message and its 32-bit numbers arrive as JSON integers.

Not frozen: it belongs to C7, open until G2.

### 2.3 `wb-worker` from outside (A-03)

Commands: `run`, `--capabilities`, `--version`. Anything else, or `run` with a terminal on stdin: usage error, exit 2, nothing on stdout.

`run`, in this order:
1. Write `Hello`.
2. Read `Start`. Another first frame, a frame above 4 MiB, a wrong `ipc_version`, a missing or malformed id, or `grace_ms` or `kill_grace_ms` of 0: exit 31, no event. An empty or relative `workspacePath`: exit 31. stderr names the field, never its value. A parse error is reported as a fixed text, never serde's message. No type of `adapter.rs` and no IPC frame is printed with `{:?}`.
3. Self-check: try to open each of `sandbox_check_paths` for writing (create, never truncate) and to connect to `sandbox_check_address` (`std::net::SocketAddr`, limit 1 s). One success, an empty list, a relative path or an unreadable address: exit 30, no event. `sandbox_check_address` with port 0, an unspecified or a multicast address: exit 30. `NotFound` and `ConnectionRefused` count as blocked, so the daemon first proves outside the sandbox that each path is writable and that the address listens (part B). The checks of ADR-0029 come in part C.
4. Checks before the adapter: hash of the snapshot, input equal to the snapshot (`policySnapshotId`, `credentialMode`), `tools` and `permissions` a subset of it. Then the adapter's `validate`. A failure: `EXECUTION_FAILED`, exit 12. `shell.mode = approval` and `cli-login` are `policy.unsupported` (approval is M5, 10-PM-6 (a)).
5. `EXECUTION_STARTED`, the adapter, evidence, final event, exit.

**The subset check of step 4.** The projection is the table in 08 §3; M4 computes it, the worker checks that the input is not wider. Everything that is not named here is refused with `input.invalid`.
- A tool: in `tools.allow`, not in `tools.deny`; `agent.delegate` only if `subagents.allowed`; `shell.exec` only if `shell.mode` is not `deny`. The same test holds for a `tool` permission, access `use`.
- A permission with effect `deny` always passes: it only narrows. `ask` is checked like `allow`.
- `shell`, access `execute`: the target equals one allowed argv, joined by one space. An argv with a space in a word never matches.
- `network`, access `connect`: the target is `host:port`, host and port of the same entry, the host compared as text. A target without a port is refused, because it reads as every port.
- `filesystem`, access `read` or `write`, relative target without `~` at the start and without a `..` segment: inside the workspace, so allowed, subject to the deny rule.
- `filesystem`, access `read`, absolute target: equal to one `readOnly` entry, subject to the deny rule.
- Deny rule. The path of a target is the absolute target itself, or `workspacePath` plus the segments before the first one with `*` or `?`. Compare whole segments, never text prefixes. A `filesystem.deny` entry equal to the path or above it: refused. An entry below it: allowed only if the input also holds a `deny` permission for exactly that entry and the same access.
- `secret`: refused, because `secrets` is always empty in P0.

Step 4 also refuses, with `input.invalid`, a `timeoutMs` above `limits.wallClockSeconds` × 1000. Equal passes.

This check follows no link. The sandbox enforces `filesystem.deny`, not this check.

Exit codes: 04 §11. A panic is 70 and prints the place, never the message. EOF on stdin at any time: SIGKILL to the agent's group, exit 20.

| End | Event | Exit |
|---|---|---|
| Output completed | `EXECUTION_COMPLETED` | 0 |
| Output failed | `EXECUTION_FAILED` with its code | 10 |
| `Cancel` `user` | `EXECUTION_CANCELLED`, `confirmed` true | 11 |
| `Cancel` `timeout`, or the own deadline (`timeoutMs` from `Start`) | `EXECUTION_FAILED`, `limit.wall_clock` | 10 |
| `Cancel` `node_shutdown` | `EXECUTION_FAILED`, `node.shutdown` | 10 |

The first reason wins; a later `Cancel` changes nothing. `resolve_approval` is ignored in part A.

Envelope: three ids, node, worker and stream from `IpcStart`; run = `correlation_id`; task, execution and fence from the input. Build every event with `PlatformEvent::new`, so a wrong event cannot leave. One writer gives `sequence` from 1. Nothing but frames goes to stdout; logs go to stderr, redacted. A line of the agent's stderr carries the prefix `agent: `.

The worker reads two kinds of variables of its own: `WB_ADAPTER_CLAUDE_CODE_BINARY` (absolute path of the CLI), read under `adapter/` only, and those it passes on (2.5). `run` needs the first; without it the run ends with `runtime.unavailable`. Only `--capabilities` may search `claude` in `PATH` when it is unset. In part B the daemon always sets it, from `[adapters.claude-code] binary` only (10.8; it does not search by itself). The CLI is resolved once, to an absolute path, and that path is used for every start. Empty and relative entries of `PATH` are ignored, and the agent gets `PATH` without them. A relative value of the variable means `Unavailable`.

`--capabilities` prints `{"adapters": [<AdapterHealth>]}` and exits 0, also when an adapter is `Unavailable`. It runs `<binary> --version`, limit 5 s, with the environment of 2.5 but without `ANTHROPIC_API_KEY`. Below 2.1.346 or no answer: `Unavailable`. Equal: `Healthy`. Above: `Degraded`. `credentialModes` is `["api-key"]`; `capabilities` is `structured_output` and `token_usage`. `in_band_approval` is absent (M5), and so is `subagents`: `api-key` runs use `--bare`, which gave no delegate tool in SP-02 (question 4). It is added only when a real `api-key` run has shown a delegation (part E records it), or together with `cli-login`.

### 2.4 `crates/wb-worker/src/adapter/mod.rs` (A-03 step 1; A-04 codes against it)

```rust
pub trait AgentFrameworkAdapter {
    fn framework_id(&self) -> AgentFrameworkId;
    fn validate(&self, input: &AgentExecutionInput) -> Result<(), AgentError>;
    async fn execute(&self, input: AgentExecutionInput, ctx: AgentExecutionContext) -> AgentExecutionOutput;
    async fn cancel(&self, execution_id: AgentExecutionId) -> Result<(), AgentError>;
    async fn health_check(&self) -> AdapterHealth;
}

pub struct AgentExecutionContext {
    pub events: EventSink,
    pub spawner: AgentSpawner,
    /// Becomes true on `Cancel` and at the deadline.
    pub cancel: tokio::sync::watch::Receiver<bool>,
    /// `limits.toolCallTimeoutSeconds`; a smaller `ToolDefinition.timeoutMs` wins.
    pub tool_timeout: Duration,
}

/// The only events an adapter can send. The runtime sends all `EXECUTION_*` that end a run.
pub enum AgentEvent { Started(..), ToolCall(..), Delegated(..), Completed(..), Progress(..) }

impl EventSink {
    /// `execution`: the parent, or a child announced before with `Delegated`.
    pub async fn send(&self, execution: AgentExecutionId, event: AgentEvent);
}

impl AgentSpawner {
    pub fn spawn(&self, program: &Path, args: &[OsString], env: &[(&str, OsString)], stdin: Vec<u8>)
        -> Result<AgentProcess, AgentError>;
}

impl AgentProcess {
    /// Next line of stdout, already redacted and in the transcript. Also drives the stop ladder,
    /// so the adapter keeps reading until `Eof`.
    pub async fn next(&mut self) -> AgentLine; // Json(Value) | Garbage | Eof(ExitStatus)
    /// SIGINT now, SIGTERM after grace, SIGKILL after one third of kill grace. Calling twice is harmless.
    pub fn stop(&mut self);
    /// SIGKILL to the group now.
    pub fn kill(&mut self);
}
```

- The payloads of `AgentEvent` are the existing payload types of `wb_domain::event`.
- The trait keeps the shape of 03 §2. Native `async fn` replaces `async-trait`: there is one adapter, chosen by a `match`. SP-05 decides again when a second one exists.
- No `ToolGate`, MCP server or `ArtifactSink` in part A: approval is M5, and the runtime alone scans `out/`.
- Events go through a queue between the reader of the agent's stdout and the daemon, so a slow daemon does not stop the tripwire. The bounds are `limits.maxEvents` and `limits.maxEventBytes` of the snapshot. The worker counts an event when it joins the queue, after redaction and cut; each new turn and each new call also counts towards `maxEvents`. Arguments and descriptions of open calls count towards `maxEventBytes` until the calls close, so the worker's byte count can exceed the daemon's by at most 16 KiB per open call. Above either limit the run is killed with `limit.output`. The reader is never blocked and no event is dropped. If the daemon reads nothing until its own kill, `result.json` may be missing; that is accepted (decided with both reviewers, 2026-12-24).
- One thread (`tokio` `current_thread`).

### 2.5 The agent process (A-03)

- Own process group (`process_group(0)`; signals go to the group). No `setsid` and no `unsafe` here: a child that leaves the group is the sandbox's job (10C-09). Working directory `repo/`.
- Environment from empty: `PATH`, `LANG` (from the worker), `HOME` = `home/`, `TMPDIR` = `tmp/`, `WB_OUTPUT_DIR` = `out/`, `HTTP_PROXY` and `HTTPS_PROXY` if `egress_proxy_url` is not empty, plus what the adapter gives. The adapter gives `DISABLE_AUTOUPDATER=1`, `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`, and, passed on from the worker, `ANTHROPIC_BASE_URL` and `ANTHROPIC_API_KEY`. Nothing else.
- `Eof` comes at the end of stdout, and at the latest 1 s after the process ended, when a detached child still holds the pipe. After `Eof` the group gets SIGKILL.
- A line above 4 MiB or not JSON is `Garbage`. stderr: 1 MiB, redacted, to the worker's stderr.

### 2.6 Redaction (A-03)

One module, pure functions, no new crate. Formats of 08 §9: provider keys (`sk-ant-`, `sk-`), `AKIA`, GitHub tokens, PEM private key blocks, JWT; plus the exact value of `ANTHROPIC_API_KEY`, if set. Replacement `[REDACTED:<format>]`.
- Applied to each string and key inside the parsed JSON, so escapes cannot hide a key, before an event or a transcript line is written; to stderr and to every text file in `out/`, both read in blocks that overlap.
- A key split over two chunks of one line is joined, because a line is read whole first. Text is UTF-8 without a NUL byte in the first 8 KiB.
- It is a net against accidents. Only the daemon's redaction counts (10-C-7).

### 2.7 Evidence (A-03)

- Before the agent starts, the worker opens `out/` and keeps that descriptor; every later step starts from it, never from the path. It also creates the transcript file in `run/`, removes its name at once and keeps the descriptor, so the agent cannot open it by name.
- After the agent's group is dead, the worker writes `result.json` and `transcript.ndjson` into `out/`. It first moves whatever stands at these two names, directories too, to `.wb-removed-<uuid>` in `out/`, without following links; then it creates them new (`O_EXCL`, `O_NOFOLLOW`). Nothing named `.wb-removed-*` at the top level of `out/` is evidence, for the worker or the daemon.
- If the agent deleted `out/` itself, writing there fails. The worker logs that, sends no `EVIDENCE_CREATED` for what it could not write, and still sends its final event with the normal exit code.
- `result.json` is `{"status", "error"?, "result"?}`. So a run that ended as `policy.violation` is marked in its evidence; the event payload has no field for that, and C1 and C3 stay as they are. Such a run never counts as a good result.
- One scan of `out/`, `O_NOFOLLOW | O_NONBLOCK`: only regular files with one link; at most `limits.maxArtifactBytes` in total. `result.json`, then the transcript count first; a transcript that does not fit is cut after a whole line, and the cut is logged; names that break the rules of 06 §2.1 or start with `_daemon/` are skipped and logged. A redacted file is replaced by a new one, never written through.
- Limits of the scan: at most 10,000 entries, and 100 MiB per file. What is above them is left out and logged once.
- The scan runs off the runtime thread. After a `Cancel` or the deadline it ends at the time of that request + grace + two thirds of kill grace, so before the daemon's own kill. The run's own deadline limits the scan too. `result.json` and the transcript are always taken.
- After the SIGKILL, the waits for the end of stdout and of stderr share one second.
- What a short kill grace costs. From the SIGKILL to the end of the scan there is one third of kill grace, and that second comes out of it. With grace and kill grace of 3 s, an agent that ignores the signals and leaves a detached child with the pipe open uses all of it. Then only `result.json` and the transcript are sure; the agent's own files may be missing. The default of 15 s leaves about 4 s for the scan.
- Lower limit: `kill_grace_ms` is at least 3000, because below it the second does not fit. The worker keeps refusing only 0, since its unit tests use shorter times. The daemon refuses less than 3000 before the start (part B, section 7), and `wb-server` refuses such a `WB_KILL_GRACE_MS` at start in the ticket that first reads it (M4). 3000 is the test value of `docs/p0/10` §7.1, so a test that expects the agent's own files after a forced stop (AT-15) sets a longer one.
- A name that starts with `.wb-removed-` at the top level of `out/` is refused as evidence.
- `result.json` and the transcript are redacted when they are written, and not a second time in the scan.
- `EVIDENCE_CREATED` for each file, sorted by path, also after a failure or a cancel. Then the final event.
- Output above 64 KiB: the reference of 03 §3.2.

### 2.8 The adapter (A-04)

Arguments, `api-key`: `-p --output-format stream-json --verbose --bare --no-session-persistence --setting-sources user --strict-mcp-config --mcp-config {"mcpServers":{}} --settings {"sandbox":{"enabled":false},"disableAllHooks":true} --permission-prompts none --tools <list> --allowedTools <list>`; if set `--model`, `--max-turns`, `--json-schema`; `--agents <file>` and `--append-system-prompt-file <file>`, both files in `run/`, mode 0600, so no prompt is in an argument. The last flag was seen in `--help`, not tried: part E proves it. The task prompt goes to stdin: the fixed first line `Your task follows.` (so a prompt that starts with `/` is not at the start), the prompt, `context` JSON-encoded in a block marked as data with every `@` written as `\u0040`, the platform line about `out/` (03 §8a).

Tool names, closed table; a tool outside it is forbidden:

| Platform | Claude Code |
|---|---|
| `fs.read` | `Read`, `Glob`, `Grep` |
| `fs.write` | `Write`, `Edit`, `NotebookEdit` |
| `shell.exec` | `Bash` |
| `net.fetch` | `WebFetch` |
| `agent.delegate` | `Agent` (`Task` in `init.tools`) |

One exception: `StructuredOutput`, which the CLI calls itself for `--json-schema` (seen in recording `json-schema`). It is allowed only when `outputSchema` is set, and gives no `AGENT_TOOL_CALL`.

A shell permission becomes `Bash(<exact command>)`. A word with a character outside `A-Za-z0-9_@%+=:,./-` is not translated, so that command stays forbidden. A `Bash` call with `run_in_background: true` is forbidden, also for an allowed command; `false` stays allowed. The CLI probably runs such a call instead of refusing it, so it ends in `policy.violation`.

**Tripwire** (security review, 2026-12-24; field names checked in the 17 recordings). Every kill here is `policy.violation`.

*Start.* At every `system/init` (there can be two), kill if `tools` holds a name that we did not pass in `--tools` (`Task` equals `Agent`; `StructuredOutput` only with a schema), or if `mcp_servers` is not empty.

*Calls.* One pure function decides allowed or forbidden per call. A forbidden call waits for the CLI's own refusal: then one `AGENT_TOOL_CALL` `denied`, and the run goes on. A refusal is only one of these, for the same call:
- `system/permission_denied` with this `tool_use_id`;
- an entry of `tool_result_meta[]` with this `id` and `permission_decision.decision` equal to `reject`.

Never the text, `is_error` or `non_execution_kind`: a cancelled call has the last one without any decision. Any other result, `tool_progress` or `task_started` for that call, or 2 s without a refusal: kill.

*Subagents.* `system/task_started` with `task_type` `local_bash`, for a `Bash` call that we judged allowed, is a shell command, not a subagent (recording `cancel-sigint`). For any other `Bash` call: kill, also after a refusal, so also when the call is already recorded as `denied`. Every other `task_started` is a delegation. Kill if:
- its `subagent_type` is missing or not in `subagents`;
- the policy forbids subagents;
- `spawn_depth` is 2 or more, or an `Agent` call has a parent.

The type of a child comes from `task_started`, never from the arguments of the call. A child's call is judged by the child's own `tools`. A tool call whose `parent_tool_use_id` is not the `tool_use_id` of an accepted delegation: kill. This rule is for tool calls only: in `tool_progress`, `parent_tool_use_id` names the running call itself, and its own id ends in `-heartbeat-<n>`, n counting up from 0. So match `tool_progress` to its call by `parent_tool_use_id`.

Mapping of messages, errors, usage and cancel: 03 §7, §8, §9, §11.3. Fixed here: `model_not_found` is `input.invalid`; `--json-schema` without `structured_output` is `agent.output_invalid`; `tool.timeout` uses `stop()`; a run that the worker stopped is cancelled whatever the CLI prints. `cpu_ms` and `max_rss_bytes` stay empty: the daemon measures them (04 §11).

Four points decided on 2026-12-24, after the tests of A-06 (details in 03 §6, §7, §11.3):
- **Usage with subagents.** Never `Exact` when there was a delegation: the child's `usage` is empty and the parent says `ParentTotalOnly`. Summing the child's messages gives false totals (16 of 339 and 18 of 146 output tokens in the two recordings). No delegation: `Exact`. No `modelUsage`: empty `models`, `Unavailable`. `models` come from the `modelUsage` of the last `result`, never from a sum over several.
- **`EXECUTION_PROGRESS` `turn` is sent**, with `turns` and `toolCalls` and no tokens. A turn is a new `message.id` of the parent. It is sent when a turn arrives at least 2 s after the parent's `AGENT_STARTED` or the previous one; no timer. It may stand anywhere between the parent's `AGENT_STARTED` and `AGENT_COMPLETED`, nowhere else. A short run sends none.
- **`AGENT_COMPLETED` of the parent** is sent exactly once whenever its `AGENT_STARTED` was sent, also after a failure, a cancel, a tripwire kill or a crash of the CLI. It has the status and usage of the adapter's Output and is the adapter's last event. After a timeout it can say `cancelled` while the final event is `EXECUTION_FAILED`: only the final event counts. A child that did not finish gets none.
- **The delegate call.** With `task_started` it is recorded by `AGENT_DELEGATED`, without `AGENT_TOOL_CALL`, and does not count in `toolCalls`. Without `task_started` (refused, failed, unfinished) it gets one `AGENT_TOOL_CALL` like any tool.

Four more, decided on 2026-12-24 after A-04 was built:
- **Subagents declared, but the CLI has no delegate tool.** `validate` does not refuse and the run goes on without subagents: `init` without `Task` is no error, no `AGENT_DELEGATED` comes, `usage.subagents` is 0. A refusal here would also stop the recordings of 10A-15, 16 and 18. The refusal belongs before the dispatch: from M4 on, a definition with subagents needs a node whose adapter reports `subagents` (section 7).
- **Time limit of a delegate call.** `toolCallTimeoutSeconds` (or its `timeoutMs`) holds only until `task_started` is accepted; then the call has no limit of its own. The run's own limit holds, and every tool call of the child keeps its limit. A refused or forbidden call keeps the 2 s rule.
- **`init.capabilities` is copied into `AGENT_STARTED` and not checked.** The recordings name features of other interfaces (interrupts by control message, UI, voice), none that the adapter uses. The exact version and the tripwire on `tools` and `mcp_servers` do that work.
- **An unknown CLI flag is `framework.crashed`**, because the adapter gets no stderr and 10A-09 wants that code for exit 1. The text is in the worker's stderr. With version 2.1.346 the flags are fixed, so this can only happen with a `Degraded` CLI, except for `--append-system-prompt-file`, which part E still has to prove.

Rules added by the two reviews of A-04 (2026-12-24):
- A message of the agent before the first `init` (`assistant`, `user`, `result`, `task_started`): kill, `protocol.error`.
- A version in `init` that is below 2.1.346 or cannot be read: kill, `runtime.unavailable` (09 §1: may be retried, because another node can have a newer CLI).
- More events, turns and calls than `limits.maxEvents`, or more bytes than `limits.maxEventBytes`: kill, `limit.output` (2.4).
- A success needs a good last `result` and exit code 0. Otherwise it is `framework.crashed`.
- A `result` after which the parent goes on is not the end. Its `num_turns` is added to the total. Tokens and cost come from the last `result` alone, because the CLI already accumulates them.

A shell permission is one string, and the adapter needs no second check: the worker accepts it only if it equals an allowed argv without a space in any word (2.3), so `["echo", "a b"]` never becomes `Bash(echo a b)`. The adapter must therefore never run on an input that did not pass 2.3.

`validate`: `input.invalid` for an unknown tool, a subagent tool outside the parent's or equal to `agent.delegate`, an unknown key in `frameworkOptions`, a `model` that starts with `-`, `context` above 256 KiB. `validate` refuses a subagent without tools, also when its list becomes empty only after the policy is applied (`input.invalid`); `--agents` always states `tools`.

### 2.9 `wb-fake-agent` (A-05)

`--version` as its only argument: one line `2.1.346 (Claude Code)`, exit 0, before it reads anything. It ignores other arguments. It takes its mode from the first line of stdin that starts with `wb-fake-agent: ` followed by a JSON array, because the environment is a closed list. The tests put that line into the prompt.

| Mode | Behaviour |
|---|---|
| `["replay", "<absolute file>"]` | Prints the recording, no waiting. Exit code as SP-02 §5: 1 if the last `result` has `is_error` true, else 0 |
| `["die-after", "<file>", n]` | n lines, then exit 1 |
| `["exit", code]`, `["garbage"]` | Nothing, then the code; one line that is not JSON |
| `["hang", "<file>", n]` | n lines, then waits. On SIGINT: a `result` with `aborted_tools`, exit 0 |
| `["stubborn", "<file>", n]` | As `hang`, but it and a child process ignore SIGINT; writes both pids to `out/pids` |
| `["dump"]` | Arguments and environment to `out/dump.json`, then a success |
| `["write", "<path in out/>", "<text>"]` | Writes the file, reports it as a `Write` call, then a success |
| `["tool", "<name>", "denied" or "ran"]` | One call of that tool, refused or executed |
| `["split", "<text>"]` | The text in one message, in two writes with a pause inside the text; also in a file in `out/` |
| `["replace", "<path from out/>"]` | Deletes the path (`"."` is `out/` itself), then a success |
| `["replace", "<path from out/>", "dir"]`, `["replace", "<path from out/>", "link", "<target>"]` | Puts a directory, or a link to the target, in place of the path, then a success |

The fake agent reads stdin to the end, so the worker closes stdin after the prompt. It is never shipped: the release build names only `wb-server`, `wb-daemon` and `wb-worker`, and CI-01 forbids a product crate to depend on it.

The other modes of `docs/p0/10` §7.4 come with the parts that need them.

## 3. Tasks

**A-01 Contract change and adapter types**
- Owner: backend-engineer. Tier: critical. securityReview: true (the self-check address).
- Files: `proto/workbench/node/v1/command.proto`, `proto/workbench/node/v1/worker_ipc.proto`, `crates/wb-domain/src/command.rs`, `crates/wb-domain/src/lib.rs`, `crates/wb-domain/src/adapter.rs` (new), `crates/wb-proto/src/convert.rs`.
- Do 2.1 and 2.2, with the unit tests inside these files. Run `proto_check` **before** any re-bless: it must report no breaking change.
- Covers: base for all of part A.

**A-02 Conversion tests and baseline**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-proto/tests/convert.rs`, `crates/wb-proto/tests/baseline/workbench.node.v1.binpb`.
- Round trip with the three ids; one refusal per empty and per malformed id. Then re-bless once, and run `proto_check` again without the variable.
- Covers: the checks of entry 6.

**A-03 Worker runtime**
- Owner: backend-engineer. Tier: critical. securityReview: true (process start, environment, redaction, files written by the agent).
- Files: `Cargo.lock`, `crates/wb-worker/Cargo.toml`, `crates/wb-fake-agent/Cargo.toml`, `crates/wb-worker/src/main.rs`, `src/ipc.rs`, `src/run.rs`, `src/run/tests.rs`, `src/events.rs`, `src/self_check.rs`, `src/redact.rs`, `src/artifacts.rs`, `src/process.rs`, `src/adapter/mod.rs` (all in `crates/wb-worker/`, new except `main.rs`).
- Step 1: manifests, 2.4 with bodies that return an error, an empty `src/adapter/claude_code/mod.rs` handed to A-04. Dependencies from the workspace only (`tokio`, `serde`, `serde_json`, `sha2`, `uuid`, `time`, `rustix`; the fake agent `tokio` and `serde_json`). A new crate in `Cargo.lock` is a reason to stop and ask.
- Step 2: 2.3, 2.5, 2.6, 2.7. Unit tests: redaction of each format, whole, escaped in JSON and at a block border; the ladder's times; the scan with a link, a hard link and a FIFO; writing evidence after `out/` was deleted.
- Covers (product side): 10A-01, 02, 03, 04, 11, 14, 19, 20.

**A-04 `claude-code` adapter**
- Owner: backend-engineer. Tier: critical. securityReview: true (arguments, tripwire).
- Files: `crates/wb-worker/src/adapter/claude_code/mod.rs`, `args.rs`, `translate.rs`, `health.rs` (all in that directory).
- Do 2.8 and the adapter half of `--capabilities`. The translator is pure: messages and clock in, events and output out. Unit tests on lines written in the test, not on the recordings (those are A-06), among them: `local_bash` for an allowed, a forbidden and an already denied call; a tool call with an unknown parent; `tool_progress` of an allowed and of a forbidden call.
- If a recording contradicts 03 §11.3, report it; do not bend the translator to one file.
- Covers (product side): 10A-05 to 10A-10, 10A-12, 10A-13, 10A-15 to 10A-18.

**A-05 Fake agent**
- Owner: backend-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-fake-agent/src/main.rs`.
- Do 2.9.
- Covers: test side of 10A-01, 04, 05, 07, 09, 11 to 14, 20.

**A-06 Harness, recordings and criteria**
- Owner: qa-engineer. Tier: critical. securityReview: false.
- Files: `crates/wb-worker/tests/support/mod.rs`, `tests/run.rs`, `tests/adapter.rs`, `tests/capabilities.rs`, `tests/recordings/claude-code/2.1.346/*.jsonl` (all in `crates/wb-worker/`), `crates/wb-fake-agent/tests/smoke.rs`.
- Copy the 17 recordings of `spikes/sp-02-claude-cli/fixtures/2.1.346/` unchanged; look at each for a key or a personal path before the copy.
- The harness plays the daemon: builds the folders of 04 §5, sends `Start`, reads frames, checks the envelope of every event. Blocked targets: a path below a folder that does not exist, and a loopback port that was just closed. Short times: grace and kill grace 3 s.
- `smoke.rs` runs the fake agent once. It also makes `cargo test --workspace` build that binary before any test runs (believed). The harness takes it from the directory of `CARGO_BIN_EXE_wb-worker` and fails with a clear text if it is missing.
- 10A-10 uses three small shell scripts that print a version. 10A-03 needs all seven codes in one parameterised test. Positive control for 10A-14: the child is alive before the cancel. For 10A-20: the same keys are found when redaction is not applied to a copy of the input. For 10A-04: the planted variable is present in the worker.
- Expected codes of 10A-07: turn and budget limit `agent.no_result`; bad key and not logged in `credential.unavailable`; rate limit `provider.unavailable`; exit without result `framework.crashed`; `forbidden-tool` completes with one `denied` call. The policy of each case allows the tools in the `init` of its recording. `forbidden-tool` allows `Bash` for a different command.
- Six recordings must end in `policy.violation`. Five start with an MCP server: `approval-denied`, `approval-held-15min`, `cancel-while-waiting-approval`, `waiting-for-approval`, `mcp-tool-held-15min-heartbeat`. In `cancel-sigint` the command has quotes, so it can never be allowed (2.8). The cancel path is tested with the mode `hang`.
- Tripwire cases, as `replay` of a file that the test writes: a forbidden command that ran and prints the refusal sentence, with `is_error` true; `task_started` without a type, with an undeclared type, and with a policy without subagents; a child that calls a tool only its parent has; `init` with an extra tool and with an MCP server. Also: a `local_bash` task for a forbidden command, before and after its refusal; a tool call with an unknown parent; `tool_progress` for a forbidden call, matched by `parent_tool_use_id`. Each ends in `policy.violation`. Controls: a real refusal goes on; a `local_bash` task and a `tool_progress` of an allowed command go on.
- The harness sends the projection of 08 §3 as `permissions`, not only `tools`. Without the `shell` permission no command is allowed, and the controls with `echo approved` cannot pass.
- For the four points at the end of 2.8: `t10a01` leaves out `EXECUTION_PROGRESS` when it compares the order, and checks that each one stands between the parent's `AGENT_STARTED` and `AGENT_COMPLETED`. `t10a07` requires `AGENT_COMPLETED` with status `failed` in the failed cases, and fixes the decisions of the two subagent cases (the child's calls only). `t10a18` accepts only `ParentTotalOnly` with an empty child usage, and no `Exact`.
- For 2.7: a directory and a link at the two reserved names, `out/` itself replaced by a link, and `out/` deleted (the final event still arrives).
- Covers: 10A-01 to 10A-20.

## 4. Criteria

| Criteria | Product | Test |
|---|---|---|
| 10A-01 to 04, 11, 14, 19, 20 | A-03 | A-06 |
| 10A-05 to 10, 12, 13, 15 to 18 | A-04 | A-06 |

10A-08 also asserts that the session id of each recording occurs in the transcript and in no event.

## 5. Risks and who verifies

| Risk | Verifies |
|---|---|
| The agent runs beside the worker as the same user. Until part C it can read the worker's memory and forge frames through `/proc`. Part A runs no real agent | security-reviewer (accepts it for part A only) |
| Files in `out/` are chosen by the agent: links, FIFO, swapped paths | security-reviewer on `artifacts.rs`; the daemon repeats the defence in part B |
| A key leaves through an error text, stderr, a panic or a hash | security-reviewer on `redact.rs` and every place that writes |
| A process survives, or a signal hits a reused process id: signal the group only before the exit was collected, or while a member is known to live | code-reviewer on `process.rs` |
| Deadlock: the worker blocks on stdout while the agent blocks on its own | code-reviewer; stdin, stdout and the ladder never wait for each other |
| A forbidden tool may run up to 2 s before the kill | accepted by the security-reviewer, 2026-12-24. The sandbox is the barrier, not the tripwire |
| C2 gains required fields | architect; entry 6 names the condition that makes it safe |

## 6. Gates

- Every task: `cargo fmt`, `clippy -D warnings`, `cargo test --workspace`; at the end `scripts/check.sh` (CI-01, CI-02, CI-11, freeze) and `scripts/check-extra.sh deny`.
- The Linux half of the criteria runs only in CI. A macOS run alone does not prove part A.
- `buf` is not used (OQ-8 (b)); `proto_check` replaces it. Not here: a real CLI, a container, isolation, Postgres.

## 7. Decided here, and open points for part B

Settled on 2026-12-24 by the split of part B. The bullets below stay as the source of the duties. Missing id, grace times, `filesystem.deny` at or above the workspace: 10.2. Missing `result.json` or transcript (`evidence.missing`), reserve for evidence and end event, stderr, kill after every end, adapter variable: 10.6. NDJSON, hashes, `.wb-removed-*`, `run/`: 10.7. Isolation switch: 10.1. Moved to part C: the outside proof of the self-check targets (10.6).

- Result schema: part A trusts the CLI's own check and only requires `structured_output`. A second check in the worker (03 §11.1) needs a JSON Schema crate; decide it before AT-11 (h) (M5). Until then this is a gap, not a pass, and no code may assume that the output matches its schema.
- Part B, daemon: a `DISPATCH_TASK` with a missing id starts nothing and logs an error (06 §7.2). A `graceMs` or `killGraceMs` of 0 would make the worker exit 31, so the daemon must refuse it before the start, and also a `killGraceMs` below 3000 (2.7); the closed list of `TASK_REJECTED` reasons has no fitting word. Settle this in the split of part B.
- Part B or C, daemon: a `filesystem.deny` entry equal to the workspace root or above it makes the worker refuse every run with `input.invalid` (2.3). The daemon knows the path first and should answer `TASK_REJECTED` `policy_unsatisfiable`. Part C must also show that the sandbox enforces a deny entry inside the workspace.
- Part B, daemon, three duties from the code review of A-03 (2026-12-24):
  - A run that ends without the evidence of `result.json` is an error for the daemon, not a success, also when the worker sent `EXECUTION_COMPLETED` and exited with 0 (2.7: the agent can delete `out/`). The split of part B names the error code and how it reaches the control plane.
  - The daemon always drains the worker's stderr, also after its log limit is reached. A full pipe blocks `log()`, and a blocked `log()` stops the worker's cancel ladder.
  - The sandbox kill also covers an agent that lives on because the worker died between `spawn` and `set_group`. The worker cannot do it: nobody has recorded that group yet. The daemon therefore kills the whole sandbox after every end of a worker, not only the worker's process.
- Part B, daemon, duties from the security review of A-03 (2026-12-24):
  - A missing `transcript.ndjson` is an error like a missing `result.json`.
  - It redacts NDJSON line by line, and in each line every parsed string and key, never the file as one text: an escape can hide a key from a search in the text.
  - It hashes every evidence file again and never trusts the worker's hash.
  - Before it starts the worker, it proves outside the sandbox that each path of the self-check is writable and that its address listens. Otherwise a blocked target proves nothing, because `NotFound` and `ConnectionRefused` count as blocked.
  - It never takes `.wb-removed-*` at the top level of `out/` as evidence (2.7).
  - Open for the split: the daemon and the control plane count the evidence events and the final event towards the same limits (06 §5.1). A run that ends just below a limit can therefore still be refused there with `limit.output`. Decide whether the worker keeps a reserve for them.
  - It always sets `WB_ADAPTER_CLAUDE_CODE_BINARY` for `run`, to an absolute path (2.3).
  - The switch that skips isolation (10-T-3) works only when the agent binary is `wb-fake-agent`.
- Part C, duties from the same review:
  - Before it starts the worker, the daemon proves outside the sandbox that each path of the self-check is writable and that its address listens (moved here from part B, 2026-12-24). Without that proof no profile is reported, because `NotFound` and `ConnectionRefused` count as blocked.
  - Before `collect`, the worker sends SIGKILL to all processes and reaps them, but only if `getpid() == 1`. Anywhere else that call would kill every process of the user.
  - `filesystem.deny` is enforced from the entries of the snapshot, never from `permissions`. Read, write, create, rename and link fail for the agent and its children, below `/work` and below a `readOnly` mount.
  - It is done with mounts, because Landlock only adds rights and cannot take a part out of an allowed folder. The mask must refuse to be opened, not look like an empty folder, and the agent must not be able to change its mode or remove it.
  - An entry that does not exist at the start, or that is a link, is masked or the run is refused. It is never skipped.
  - The self-check of the worker tries to read each deny entry; one success is exit 30. The entries come from the snapshot, so the worker checks its hash before this step; today the self-check runs first.
  - A deny entry hides a path, not a content: a tracked file stays readable through `.git`. This is documented in 08 §3, not refused, because the daemon cannot find every copy of a content.
- Part E: no real CLI runs with a non-empty `filesystem.deny` before part C is done. The script of the run refuses such a policy.
- Later duties from the security review of A-04 (2026-12-24):
  - Part B: the daemon deletes `run/` after the run. It holds the subagent and system prompts; the adapter does not delete it.
  - Part C: an empty read-only settings file is mounted at `HOME/.claude/settings.json`, because `HOME` is writable and `--setting-sources user` reads it.
  - Part E proves with the real CLI, and records each answer:
    - Settings written into `HOME` during the run change nothing: allow rules and `env.ANTHROPIC_BASE_URL` too, not only the hooks of 10E-03. Whether `disableAllHooks` in `--settings` works.
    - Whether `Bash(x)` also matches `x > file`, `x && y` or `timeout 5 x`, and how a comma inside the brackets is read.
    - `--tools ""`, `"tools": []` of a subagent, `--agents <file>` and `--append-system-prompt-file` do what the adapter expects.
    - What `/` and `@` in the prompt do.
    - What background commands do.
    - Whether `--max-turns` counts the turns of children.
    - Whether refusals arrive within 2 s.
    - Whether the children of `Bash` see the key.
    - Whether `--bare` ignores `CLAUDE.md`, skills and plugins.
    - Whether `--max-budget-usd` counts the cost of children.
    - Whether a broad `Ask` rule such as `"Bash"` sends every shell command to the approval gate (R3). This test joins the moved items of B-01 and B-03 in `WB-002.md` and, like them, runs before the run of part E.
  - Part E, two fixed limits in the adapter, built before the run: `--max-budget-usd` for each run, and a cap on the number of children of a run (one more child stops the run). The PM decides both numbers before part E starts. No snapshot field and no contract change.
- Before M4 brings real keys, daemon: a stop deletes `home/`, `tmp/` and `out/` of each attempt within the 60 s of `STOP_LIMIT` (security review of part B, 2026-12-24).
- **Before M4 dispatches anything, daemon: the submitter is the owner of the personal node** (04 §8.2 row 7, approved; security review of C-06, 2026-12-25). Not built: the daemon knows neither the kind nor the owner of its node. Design: `EnrollResponse` gets the kind of the node and, for a personal node, the user id of its owner (additive, C1, own entry in `change-procedure.md`); `enroll` writes both into `node.toml`. At step 7 a personal node refuses with `consent_missing` when `submitterUserId` of the snapshot is another user. A `node.toml` without the kind refuses every dispatch until the node is enrolled again. Limit: the submitter comes from the control plane, so this stops a wrong dispatch, not a compromised control plane.
- Before M4 dispatches a task: files that git ignores stay out of the workspace (PM, "Duyệt lần 48"; also before part E). Design: `WB-010-tasks-ignored-files.md`; status: `WB-010.md`, "Files that git ignores, results". Left for M4: before anything takes over a commit or patch of the agent, it finds the deletions of files that were left out and does not apply them silently; and the field `ignoredEntries` of `WORKER_STARTED`.
- Before M4, three duties from part D (added 2026-12-25, not built): the refusal of `credentialInjection = env` for `container`, the lock of `filesystem.deny` in the container, and the consent as a condition of the dispatcher in both profiles. Text: `WB-010-tasks-d.md` section 8, "Duties before M4".
- M4, dispatcher: a definition with subagents goes only to a node whose adapter reports the capability `subagents`; without such a node the user gets a clear refusal. Until then no `api-key` node reports it. M4 also tells the user when an allowed argv is left out of the projection because a word has a space (08 §3).
- Part C: from then on the harness must start the worker inside the sandbox on Linux (WB-010, "What SP-08 changes").

## 8. Criteria for the deny rule

The PM approved 10C-19, 10C-20 and 10C-21 on 2026-12-24 ("Duyệt lần 42"). Their text is in `WB-010.md`, part C.

# Part B: the daemon supervises workers

Split written 2026-12-24 by the architect, revised the same day with the code review and the security review of the split; the findings of both are in the text. Scope: criteria 10B-01 to 10B-18 only. State on 2026-12-24: the product code of B-01 to B-04 is written and not merged; its tests may still change. Sections 10.2, 10.3, 10.5 and 10.6 were compared with the code of `supervisor/` that day, by reading only. Part A is accepted ("Duyệt lần 45").

New in total: one additive line in C2 (`pub mod redact;`, entry 7 of `change-procedure.md`), the dated note of 10-T-3 in ADR-0003, two keys of `daemon.toml`. No new ADR, crate, third-party dependency, migration, route, permission, process type, proto field or error code. C1 and C3 to C6 stay.

## 9. Order

| Step | Tasks | Notes |
|---|---|---|
| 1 | B-01 | Moves the redaction, sets the manifests, adds the empty modules with the signatures of section 10. Merged first |
| 1b | Architect | Copies the C2 hash (entry 7). Until then the freeze test is red (planned) |
| 2 | B-02, B-03, B-04, B-05 | In parallel, no common file. B-05 writes the harness from section 10 and turns green as the others land |
| 3 | B-06 | `check.sh`; last, because it demands all 18 tests |

One cargo build at a time on the Mac.

## 10. Contracts

Part C changes some of these contracts (2026-12-25). `WB-010-tasks-c.md` then wins over the text here:

| Here | Changed by part C |
|---|---|
| 10.1 | With the skip on, the worker is the test build with `--failpoint-skip-self-check` (its section 12, choice 2). The launcher gets faults of its own (its section 9) |
| 10.2 | Consent and the refusals for `deny` and `readOnly` (its sections 3 and 4); step 5 with the real profile |
| 10.3 | The line `ended` also holds `cpuMs` and `maxRssBytes`, both optional (its section 6) |
| 10.6 | Start through the launcher; how a kill and a restart find the worker on Linux (its sections 1 and 7); limits and usage (its section 6) |
| 10.7 | `openat2` is not needed; denied files are not copied (its sections 3.3 and 8) |
| 10.8 | The adapter check also runs hourly and at SIGHUP, with the probe of the profile; the version of the worker is checked (its section 1.5) |
| 10.9 | The product worker gets a test build with three switches (its section 12, choice 2) |
| Section 14, "Part C" | Answered in its sections 7 and 8 |

### 10.1 What starts a worker

Only the test feed. In a build without `failpoints` the feed function returns nothing, and a server that sends `DISPATCH_TASK` still ends the session as it does today (`session.rs`): that behaviour gets a unit test. So no server, user, route, argument or config key can start a worker before M4. M4 replaces the source of the commands and nothing behind it.

All variables below are read in `failpoint.rs` only, and only with `failpoints` (which does not compile without `debug_assertions`):

| Variable | Meaning |
|---|---|
| `WB_TEST_FEED` | Absolute path of the feed file |
| `WB_TEST_FEED_SECRETS` | Absolute path of a JSON object `{"<secretRefId>": "<value>"}`: the secrets that the daemon "knows". Values are never logged. The file follows the same rules as the feed |
| `WB_TEST_SKIP_ISOLATION=1` | Skips the profile check. Refused at the start (exit 2) without the feed, or unless the resolved path of every configured agent binary is `wb-fake-agent` next to the daemon's executable. Checked again before each start of a worker; a mismatch then is `sandbox.setup_failed` (`setup`) |
| `WB_TEST_WORKER_BIN` | Absolute path of another worker, for the misbehaving one of 10.9. Refused without the feed |
| `WB_TEST_DISK_DELAY_MS` | Sleep before each fsync of the spool |
| `WB_FAILPOINTS` | Two new names: `daemon.after_exit_handled` and `daemon.crash_in_workspace_prep`; the daemon sends SIGKILL to itself there |

Feed file: a regular file of the own user, mode 0600, opened without following a link; anything else ends the start with exit 2. Content: frames of 4 bytes big-endian length and one C1 `Command` in protobuf, at most 4 MiB each. The test only appends. The daemon polls every 100 ms and keeps its position in memory; an incomplete last frame is read later. After a restart it reads from the first byte again, which is the redelivery case of 10B-04. Reading starts after the first adapter report (10.8). Commands other than `DISPATCH_TASK` are logged and ignored.

While the feed is on, the outbox sends no event; session, heartbeat and capability reports go on. The feed needs a throwaway data directory.

With the skip on, the daemon prints `warning: isolation is off (test build)`, reports no profile, and writes `WORKER_STARTED` with `isolation` = `none`. `none` is not a word of C2: the event is built with a valid word and the string is replaced in the protobuf message just before the spool. The server's converter refuses it, which is intended (10-T-3).

The field `skip_isolation`, its branch in step 5 of 10.2, the word `none` and the two dummy self-check targets (10.6) are compiled only with `failpoints`. In a normal build `Feed` is an enum without variants, so the compiler knows that no feed can exist. There, a start without self-check targets ends as `sandbox.setup_failed` (`setup`) before any process is started; part C supplies real targets.

Every descriptor of the daemon is close-on-exec, and a test proves that the worker inherits none. The daemon and the worker also mark every descriptor above 2 that they inherited themselves, first in `main` (2026-12-25, after a macOS run in which the daemon passed on four descriptors of the test program). This needs one `unsafe` line in each crate, in a file of its own; both crates deny it everywhere else. Known limit on macOS: a socket or a pipe that the daemon opens at the very moment of a start can still be inherited; closing it is a condition of the ticket that first reports a macOS profile.

### 10.2 Accepting an execution

Steps of 04 §8.2, on the raw protobuf message, because a changed snapshot never becomes a domain `Command`:

| # | Check | Result |
|---|---|---|
| 0 | Every id of the envelope and the three scope ids are UUIDs, fence, deadline and task id present, the fence is from 1 to 2^63 − 1, `node_id` is this node | Nothing starts, no event, one error line that names the field |
| 1 | `command_id` or (execution, fence) is in `commands.log` | Nothing new |
| 2 | Deadline passed (local clock; the offset of `Welcome` comes with M4) | `deadline_exceeded` |
| 3 | `max_workers` reached, spool high, or the daemon is stopping | `capacity` |
| 4 | `command_from_proto`: a `PolicyError`, a hash or id mismatch of the snapshot | `snapshot_invalid` |
| 4b | Any other conversion error | As step 0 |
| 5 | The snapshot's profile is not among the usable ones. In part B the usable set is empty | `isolation_unavailable`. Only with `failpoints`: passes when the skip is on |
| 6 | The adapter of `frameworkId` has a configured binary and is `healthy` or `degraded` | `adapter_unavailable` |
| 7 | `graceMs` 0, `killGraceMs` below 3000, or `leaseMs` 0 | `policy_unsatisfiable`, and a log line that names the field |
| 8 | An absolute `filesystem.deny` entry equal to the workspace of this attempt or above it. Whole segments; compared as written and resolved | `policy_unsatisfiable`, and a log line |

Consent (`consent_missing`) is part C.

Order of writes. Refused: first `TASK_REJECTED` in the spool, then the line in `commands.log`. A crash between them gives a second refusal, which is harmless; the other order would lose the answer. Accepted: first the line, then `TASK_ACCEPTED`, then the workspace, then the worker. A crash there never gives a second worker, and the next start writes a missing `TASK_ACCEPTED` (10.3).

Before the line `accepted`, the slot is taken under the lock that `stop_all` also takes, and the stop is checked again under it. So a stop either waits for this attempt, or came first; then the command is refused with `capacity`.

### 10.3 Files for a restart

`commands.log` (0600): one JSON line per step, fsync before the daemon acts.
- `{"state":"accepted"|"rejected", nodeId, commandId, executionId, fence, attempt, deadline, organizationId, workspaceId, projectId, correlationId, taskId, workerId, streamId, eventId}`. `eventId` is the id of `TASK_ACCEPTED` or `TASK_REJECTED`. These are all the ids an event needs, so events can be written after a restart. No prompt, path of the repository or policy.
- `{"state":"spawned", commandId, runtimeSocket?, acceptRootful?}`, before the start of the worker. The two optional fields (added 2026-12-25, part D) are there only for `container`, always together: the runtime that was used. A line without them means `process`. They count when the record of the worker cannot be read (`WB-010-tasks-d.md` 1.6).
- `{"state":"ended", commandId, exitedEventId, failedEventId?, occurredAt, durationMs, exitCode?, signal?, finalWorkerSeq, lastReadSeq?, code?, reason?, workerSpawned?}` (`lastReadSeq` only after a cut, 10.6): the chosen result, before its events are appended. No `exitedEventId` when no worker was started.
- `{"state":"closed", commandId}`, after the end events are in the spool.

A last line without a newline is cut off at the start. Any other unreadable line ends the start with exit 1, because guessing could start a worker twice. Unreadable also means a value that no event could carry: a fence outside 1 to 2^63 − 1, a `finalWorkerSeq` above 2^63 − 1, a `code` or `reason` that has not the form of one. The file is not compacted before M4 (04 §8.1 needs acknowledgements).

`workers/<worker_id>.json` (0600): `{bootId, machineBootId, commandId, attemptDir, pid?, startedAt?}`. Written without `pid` before the start and again with it right after. The loop of the attempt does the second write: without room it tries again every 100 ms while the clocks run, and gives up when the worker is dead. If the daemon dies before that write, the next start finds the worker only by the marker in its environment (10.6). `machineBootId` is the boot of the machine (Linux: `/proc/sys/kernel/random/boot_id`; macOS: `/usr/sbin/sysctl -n kern.bootsessionuuid`, believed). If it differs, no pid matches. A process group is not recorded, because after a restart its number alone may select nothing.

At the start, before the first connection, for each accepted line without `closed`, in this order:
1. Kill what is left (10.6), then delete `run/`. All attempts together have 30 s for `run/`; one that could not be deleted is logged and goes first in the list of old workspaces.
2. `nodeId` is another node (the directory was enrolled again): no event; go to step 5. Its spool was moved aside already.
3. No `ended` line: choose the result and write that line. With `spawned`: `WORKER_EXITED` with the last number of the stream and, if the stream has no end event, `EXECUTION_FAILED` `worker.orphaned` (`daemon_restart`, `workerSpawned` true). Without `spawned`: `EXECUTION_FAILED` `worker.spawn_failed` (`daemon_restart`, `workerSpawned` false).
4. Append those events of the lines that the daemon streams in the spool do not hold, with the ids of the lines: `TASK_ACCEPTED` (only without `spawned`; with it the event is in the spool already), then the events of `ended`. The same id twice is one event. M4 must treat it so in ingest too, because by then the first copy may be acknowledged and deleted here.
5. Line `closed`, delete the record.

At the start, for every open attempt and before the first new one, the daemon deletes the `.part-*` files in `artifacts/<execution_id>/`: copies that the crash cut off. A later try does not, because a newer attempt of the same execution may be copying there.

**Old workspaces** (changed 2026-12-24, reviews of B-04). Deleting `work/` is not part of the start. The start deletes only `run/` of the recovered attempts, which holds the prompts, and notes the other entries that are left in `work/`. A thread of its own deletes the noted entries (10.7), at most 30 s per pass, again after 60 s, and each pass begins with a different entry, so one that cannot be deleted does not starve the others. A workspace that could not be deleted later joins the list. The thread ends promptly on a stop. An error is logged; it never ends the daemon, blocks the start or keeps a slot.

If a process survives the kill, the daemon logs it, writes nothing for that attempt, keeps record and workspace, counts the slot as used and tries again every 60 s.

**No room at the start.** If a line or an event of these steps fails with `StorageFull` or `QuotaExceeded` (own backlog at the cap, or a full disk), the start does not wait: the attempt stays open exactly as above, with one log line, and the daemon connects. Sending the backlog is what frees room. A failed line of `commands.log` is cut back to the old length first; if that fails, exit 1. Each new try starts from what `commands.log` holds by then, not from the copy read at the start, so an `ended` line is never chosen twice. When there is no room, the daemon also deletes the workspace of that attempt at once, because it may be what fills the disk; its processes are dead, and a recovery copies no evidence. The next try, 60 s later, uses the room. This is the one case in which the start deletes more than `run/`, so a full disk can delay the first connection. All attempts of one pass share the 30 s that `run/` has too; what times out joins the list of old workspaces.

**Damage.** An end event behind a damaged record cannot be read and counts as lost: the run becomes `worker.orphaned`, with the last readable number.

**Thread.** `serve` runs `supervise` on a `std` thread of its own and waits for its result or for a signal; a result that is ready is taken first. A signal ends the daemon at once with exit 0. That is safe because every step can be repeated after a crash. The lock of `run` is held until the process ends, because threads of the supervisor can still write `commands.log` when `serve` returns. `Spool::open` before it stays on the runtime thread (the residual on slow starts in `WB-008-tasks` 2.14 remains for that part).

### 10.4 Threads

The session keeps its one `tokio` thread. The supervisor uses `std` threads, so no slow disk, copy or worker can delay a heartbeat, and the daemon needs no new `tokio` feature:
- one short thread for the start-up work of 10.3;
- one supervisor thread: the feed, 10.2, and every 60 s the attempts that stayed open (10.3);
- one short thread per read of the process table (10.6), at most one at a time for each table;
- one thread per attempt, alive as long as its worker (04 §14.4 needs that for part C);
- three helpers per attempt: readers of stdout and stderr, and a writer of stdin, because a worker that reads nothing must not stop the clocks;
- one short thread for the adapter check, and one for `stop_all` (10.6);
- one thread that deletes old workspaces (10.3).

A panic in one of them ends the daemon with exit 70, and a permanent disk error with exit 1 (10.5). The workers see the end of stdin; the next start cleans up (10.3).

```rust
// supervisor/mod.rs (B-03)
pub struct Setup {
    pub data: PathBuf,
    pub node_id: Uuid,
    pub boot_id: Uuid,
    pub max_workers: u32,
    pub worker: PathBuf,                 // absolute
    pub adapters: Arc<Adapters>,         // 10.8
    pub spool: Arc<Mutex<Spool>>,
    pub gauge: Arc<Gauge>,
    pub feed: Option<Feed>,              // failpoint.rs; None in every normal build
}
impl Supervisor {
    /// Returns after the start-up work of 10.3. Blocks, so never on the runtime thread.
    pub fn start(setup: Setup) -> Result<Supervisor, Failure>;
    pub fn running(&self) -> u32;
    /// No new execution; `Cancel(node_shutdown)` to all. Blocks until every attempt is closed or
    /// `STOP_LIMIT` is over, so it is never called on the runtime thread. `reason`: `disabled` or
    /// `stopped`, for an `EXECUTION_FAILED` that the daemon writes itself.
    pub fn stop_all(&self, reason: &'static str);
}
pub const STOP_LIMIT: Duration = Duration::from_secs(60);   // the sum in 10.6

// config.rs and adapters.rs (B-02)
pub struct Config { pub max_workers: u32, pub binaries: BTreeMap<AgentFrameworkId, PathBuf> }
pub fn read(data: &Path) -> Result<Config, Failure>;
#[derive(Clone)]
pub struct Adapter { pub binary: PathBuf, pub health: AdapterHealth }  // holds `repo_config_paths`
impl Adapters {
    pub fn new(worker: PathBuf, binaries: BTreeMap<AgentFrameworkId, PathBuf>) -> Adapters;
    /// Runs the worker once. Blocks for at most 10 s.
    pub fn check(&self);
    /// The check is done, whatever it found.
    pub fn checked(&self) -> bool;
    /// Configured, and `healthy` or `degraded`.
    pub fn usable(&self, framework: &AgentFrameworkId) -> Option<Adapter>;
    /// `WB_ADAPTER_<ID>_BINARY` for each configured binary.
    pub fn variables(&self) -> Vec<(String, PathBuf)>;
    pub fn capabilities(&self) -> Vec<pb::Capability>;
}

// failpoint.rs (B-02)
pub struct Feed { /* only with failpoints; else `pub enum Feed {}` */ }
impl Feed {
    pub fn next(&mut self) -> io::Result<Option<pb::Command>>;
    pub fn secrets(&self) -> Vec<(String, String)>;
}
/// Looks at the path of the binary again, at each call. Only with failpoints.
pub fn skip_isolation(feed: &Feed, binary: &Path) -> bool;
/// The two blocked targets of `Start`. `None` in a normal build.
pub fn self_check_targets(attempt: &Path) -> Option<(PathBuf, SocketAddr)>;
pub fn feed(env: Env, binaries: &[PathBuf]) -> Result<Option<Feed>, Failure>;
pub fn worker_bin(env: Env) -> Option<PathBuf>;
pub fn hit(name: &str);                  // the two names of WB_FAILPOINTS

// spool.rs (B-02)
/// The one place that counts used bytes. The percentage and `high` are over both counts.
pub struct Gauge { /* atomics: daemon bytes, worker bytes, cap, damaged */ }
impl Gauge { pub fn used_percent(&self) -> u32; pub fn high(&self) -> bool; pub fn damaged(&self) -> bool; }
impl WorkerStream {
    /// Directory and `meta` appear in one rename.
    pub fn create(spool: &Mutex<Spool>, stream: Uuid, worker: Uuid) -> io::Result<WorkerStream>;
    /// All or nothing, one fsync, without the lock of `Spool`: it takes its bytes from `Gauge`.
    /// `StorageFull` when the room of living workers is used up.
    pub fn append(&mut self, events: &[pb::PlatformEvent]) -> io::Result<()>;
    /// The same without the cap. Only after the worker is dead.
    pub fn append_rest(&mut self, events: &[pb::PlatformEvent]) -> io::Result<()>;
    pub fn last(&self) -> u64;
}
impl Spool {
    /// The count that this spool and its worker streams share. For `Setup.gauge`.
    pub fn gauge(&self) -> Arc<Gauge>;
    /// Last number, and whether the last event ends the execution. (0, false) without a stream.
    pub fn worker_end(&self, stream: Uuid) -> io::Result<(u64, bool)>;
    /// Which of these event ids the daemon streams hold. For the start only: it reads them all.
    pub fn held(&self, events: &[Uuid]) -> io::Result<BTreeSet<Uuid>>;
}

// workspace.rs and evidence.rs (B-04)
pub struct Attempt { /* descriptors of the attempt directory and of `out/` */ }
impl Attempt {
    pub fn create(work: &Path, name: &str) -> io::Result<Attempt>;
    /// `stopped` is asked between entries and blocks; true ends the copy with `Interrupted`.
    pub fn copy_repo(&self, source: &Path, stopped: &dyn Fn() -> bool) -> io::Result<()>;
    pub fn move_config(&self, names: &[String]) -> io::Result<()>;
    /// `run/` only, for a stop.
    pub fn delete_run(&self) -> io::Result<()>;
    /// `run/` first. After an error the thread of 10.3 tries again.
    pub fn delete(self) -> io::Result<()>;
}
/// One noted entry of `work/`, for the thread of 10.3. Ends at `until`, also with entries left.
pub fn delete_leftover(work: &Path, name: &OsStr, until: Instant) -> io::Result<()>;
pub fn delete_run_of(work: &Path, name: &str, until: Instant) -> io::Result<()>; // only `run/`
// evidence.rs: pub fn delete_parts(artifacts: &Path, execution: Uuid) -> io::Result<()>;
pub struct Evidence { /* descriptor of `out/`, target, redactor, bytes left */ }
impl Evidence {
    /// Makes `<artifacts>/<execution>/`. `max_bytes`: `limits.maxArtifactBytes`.
    pub fn open(attempt: &Attempt, artifacts: &Path, execution: Uuid, redactor: Arc<Redactor>, max_bytes: u64)
        -> io::Result<Evidence>;
    /// Copies one announced file. `stopped` as above.
    pub fn collect(&mut self, declared: &EvidenceCreatedPayload, stopped: &dyn Fn() -> bool) -> Result<(), Refused>;
}
/// No variant holds a path or content.
pub enum Refused {
    Name,            // `.wb-removed-*`, `_daemon/`, not relative
    Missing,         // also a link on the way
    NotPlain,        // no regular file, or more than one link
    TooLarge,
    Changed,         // hash or size is not the declared one
    Secret,          // a known secret in a file that is not text
    Stopped,
    Disk(io::Error), // reading or writing failed
}
```

### 10.5 The spool

- `spool/<stream_id>/` of a worker holds `meta` (04 §10): `{"kind":"worker","workerId","lastSeq":0,"ackedSeq":0}`. It is made under a name that is no UUID, then renamed, so a worker stream without `meta` never exists. No `meta` still means a daemon stream. The last number is the last valid record; `meta` is rewritten only by an acknowledgement (M4).
- Worker streams are never declared in `Hello` or sent before M4, also not by a later normal build. They count towards the cap.
- `Spool::load`, `declared` and `all_stored` skip worker streams (a directory with `meta`): today `load` would forget an empty one, and `all_stored` would never be true again. Their bytes still go into `Gauge`.
- Reserve: one 64th of the cap (16 MiB of 1 GiB, and proportional for a small test cap). The two sides are checked apart, and each check and its count are one atomic step:
  - A living worker appends while the bytes of all streams, with the new ones, stay within cap minus reserve.
  - The daemon appends while its own bytes alone, with the new ones, stay within the cap. "Its own bytes" are those of all daemon streams, old boots too. Worker bytes never count here, so neither living nor dead workers can stop the daemon's events, also not after `load`.
  - `high` and the percentage count everything. The arithmetic saturates, and both counts are rebuilt at `load`, where `meta` tells the streams apart. With daemon streams only (WB-008, part D) nothing changes.
- Corrected 2026-12-24 (code review of B-02): the first rule, own bytes + min(worker bytes, cap − reserve) below the cap, let the leftovers of dead workers block `WORKER_EXITED`, and with it the next start.
- Disk bound, all streams together: daemon at most the cap; workers at most cap − reserve + `max_workers` × 4.3 MiB (leftovers, below). For 1 GiB and one worker that is about 2,036 MiB, for 64 workers about 2,307 MiB. That is the hard limit and needs a daemon backlog of a whole cap. Expected is little above the cap: while `high` holds, the daemon writes only a few small events per open attempt and one `TASK_REJECTED` per offered command. `artifacts/` and `work/` are not in this bound.
- A worker's events are written in groups: at most 64, or 50 ms. An end event is written at once, except `EXECUTION_COMPLETED`, which waits for its files (10.6).
- Full, worker alive: the attempt keeps its events in memory, stops reading the pipe and tries again every 100 ms, while its clocks go on. Nothing is dropped.
- Worker dead: what is left in memory and in the pipe is always written, also above the cap, so nothing is dropped and the attempt ends. From the worker's death at most 64 held events plus 256 KiB from the pipe are taken; more is `worker.crashed` (`protocol`). The reader hands over one event at a time, without a queue; that event counts as pipe. So one attempt leaves at most about 4.3 MiB. Above 80 percent of the cap, counted over all streams, no new execution is accepted, so the excess is at most that times `max_workers`. The percentage reported stays at most 100.
- Only a disk that is really full can cut the stream of a dead worker. It then ends at the last event written, with one log line, and `finalWorkerSeq` is that number. The daemon goes on reading and checking what it cannot store (result: 10.6).
- Full for the daemon's own events, a line of `commands.log` or the first worker record: try again every second. The slot stays used; while the supervisor thread itself waits (`TASK_ACCEPTED`, `TASK_REJECTED` and their lines), no new command is read from the feed. `WORKER_STARTED` and the second worker record are tried again every 100 ms in the loop of the attempt, so its clocks run meanwhile. The start-up work does not wait like this (10.3).
- Any write error other than `StorageFull` and `QuotaExceeded`, among them the closed or damaged own stream (`spool.rs:423`): one log line, and the daemon ends with exit 1. The service starts it again, with a new own stream, and 10.3 cleans up.
- `Outbox` holds `Arc<Mutex<Spool>>` and a copy of `own`. The runtime thread never waits for the lock, since the daemon's own append holds it during its fsync:
  - `capacity()`, `Hello`, the heartbeat and `say_damage` read `Gauge` only.
  - `next` and `answered` use `try_lock`. If it is taken, the turn or the answer is kept, and a timer branch of the loop tries again after 50 ms. No new batch leaves while an answer waits.
  - `declared` runs before `Hello`: it tries every 50 ms, and a stop signal is heard meanwhile.
- `ponytail`: M4, which sends while workers write, adds a wake-up for new events.

### 10.6 One attempt

**Start.** Workspace (10.7), `WorkerStream::create`, record, line `spawned`, then the worker: absolute path, argument `run`, own process group, stdio pipes. The path is `wb-worker` next to the daemon's own executable. The environment is built from empty: `PATH` and `LANG` of the daemon, `HOME` = `home/`, `TMPDIR` = `tmp/`, `WB_OUTPUT_DIR` = `out/`, `WB_ADAPTER_<ID>_BINARY`. No key, ever, in part B. Then `WORKER_STARTED`. A failure before the start: `worker.spawn_failed` (`workspace`; a worker that cannot be executed uses `sandbox.setup_failed`, `setup`), `workerSpawned` false.

`Hello` must come within 10 s (80 s in `container`: 10 s and seven calls of the runtime of at most 10 s each; added 2026-12-25, `WB-010-tasks-d.md` 1.2) with `ipc_version` 1 and the pid of the child. Then `Start`: the ids and times of the command, `workspace_path` filled in, and the two blocked targets: a path below a folder that does not exist, and a loopback port that was just closed. (Duty "prove that each target works outside the sandbox": without a sandbox there is nothing to prove, so it is built with the sandbox, in part C, before any profile is reported.)

**Frames.** The reader accepts at most 64 KiB + 16 bytes per frame. For each event, in this order: `event_from_proto` as a worker event; number = previous + 1; stream, worker, node, run, fence, organization, workspace, project, correlation id, task; execution = the parent or a child announced before; the source (below); no daemon-only field or `policy.denied` (`host`, `port` and `denials` of `EXECUTION_PROGRESS` are daemon-only and refused; its token numbers never drive a limit); the first event is `EXECUTION_STARTED`, once, or `EXECUTION_FAILED` as the only event (the worker sends that when a check refuses the input or it cannot open its workspace); nothing after the end event; no logical path twice; no `eventId` twice in this stream (the daemon compares only within the stream; other streams are the duty of ingest, section 14). `APPROVAL_REQUIRED` is refused until M5. Then redaction (10.7), then conversion again. Any failure: stop reading, kill the tree, `worker.crashed` (`protocol`). One exception: if redaction makes `EXECUTION_COMPLETED` larger than 64 KiB, its output becomes the reference of 03 §3.2 (`truncated`, `evidencePath` `result.json`; until T19 of `WB-012-tasks-2.md`, 2026-12-27, also its announced `sha256`), as the worker does.

Source: `EXECUTION_STARTED`, `EXECUTION_COMPLETED`, `EXECUTION_FAILED`, `EXECUTION_CANCELLED` and `EVIDENCE_CREATED` have source `worker`, this worker's id and the parent's execution. `AGENT_*` and `EXECUTION_PROGRESS` have source `agent` and their own execution as id. (The security review put `EXECUTION_PROGRESS` with `worker`; the accepted worker sends it as `agent`, `events.rs:258`, and 06 §2 wants that.) In `AGENT_DELEGATED` the parent is this execution, and the child id is new in this stream and not in `commands.log`.

An incomplete last frame of a worker that is dead is dropped and logged. It is no broken rule: the kill cut it off.

**Counting.** The daemon counts events and encoded bytes after redaction against `maxEvents` and `maxEventBytes`. `EXECUTION_STARTED`, `EVIDENCE_CREATED` and the end event do not count. They have their own fixed allowance: at most 10,002 evidence events (the 10,000 entries of the worker's scan and its two files) and 32 MiB together. Above either: kill, `limit.output`. The control plane uses the same rule from M4 (06 §5.1). So the worker needs no reserve and does not change.

**Clocks.** Hard clock `wallClockSeconds` × 1000 + lease + grace + kill grace from the start: kill, `limit.wall_clock`. After a `Cancel`: grace + kill grace, then kill. After the end event or the end of stdout: 10 s, then kill (`hung`).

**End.** In this order:
1. Read stdout to its end. If the worker is dead and there is no end within 1 s, kill the tree and read on. If the pipe is still open 12 s after the death, a process outside the tree holds it: one log line, and the daemon stops reading.
2. Kill the tree, also after a normal exit. If something survives, copy nothing: log it, leave the attempt open and treat it as in 10.3, every 60 s.
3. Copy the announced evidence (10.7), `result.json` and the transcript first. Nothing of the attempt is alive, so no pipe waits for the copy and no kill clock runs.
4. Write a held `EXECUTION_COMPLETED` as soon as its two files are copied; the other files follow.
5. Decide the result by the table below. Line `ended`.
6. `WORKER_EXITED` and, if needed, `EXECUTION_FAILED` (`causationId` = the first) in one append. Usage stays empty until the watchdog of part C.
7. Line `closed`, delete the record, delete the workspace, free the slot.

No room for the line `ended` or for the events of step 6: the workspace is deleted first, then the write is tried again every second. The workspace may be what fills the disk, and the evidence is copied by then. During a stop only `run/` goes, as always.

| What happened (first match) | Daemon records |
|---|---|
| The worker's end event is in the spool | Nothing more; a different exit code is logged |
| The daemon stopped it: protocol, limit, clock, hung | That code and reason of 04 §11 |
| Stopped with `node_shutdown` | `node.shutdown` (`disabled` or `stopped`); `workerSpawned` false if the stop came before the start |
| A full disk cut the worker's stream or stopped the copy of the two files | `spool.full` (`stall`), `workerSpawned` true |
| `EXECUTION_COMPLETED` was held back (below) | `evidence.missing` (`result_missing` or `transcript_missing`), `workerSpawned` true |
| Exit 0 | `worker.crashed` (`exit_without_result`) |
| Exit 30 | `sandbox.setup_failed` (`self_check`), `workerSpawned` false |
| Exit 31 | `worker.crashed` (`exit`), `workerSpawned` false |
| Other code, or a signal | `worker.crashed` (`exit` or `signal`) |

**After a cut** (`StorageFull` of the disk, 10.5). The daemon goes on reading and checking what it cannot store. If the lost end event is `EXECUTION_FAILED`, the daemon's event takes its code instead of `spool.full`, if it has the form of a code; the reason stays `stall`. Every daemon `EXECUTION_FAILED` after a cut says in `message`: `worker stream cut after <last written> of <last read>`.

**A success without its evidence.** The daemon holds `EXECUTION_COMPLETED`, the only event it holds, in memory. It writes the event when `result.json` and `transcript.ndjson` were announced and copied, also when the worker then had to be killed because it did not exit. A broken rule after the event discards it (`protocol`). Without the two files the event is not written, its number does not count in `finalWorkerSeq`, and the daemon records its own failure. Price: if the daemon dies between reading the event and copying the two files, a finished run is recorded as `worker.orphaned`. This keeps the rule of 06 §4: the daemon writes `EXECUTION_FAILED` only when the worker's stream has no end event. No new code or field. `evidence.missing` is right because the usual cause is an agent that deleted `out/`; its class is not retried by default, while `worker.crashed` would be. After a failed or cancelled run the worker's own event stays, and missing files are only logged.

**Killing the tree** (`tree.rs`). Until part C there is no sandbox that holds all processes, and the agent has its own group. The daemon takes the process table (Linux: `/proc`; macOS: `/bin/ps`, absolute path) and selects:
- the worker, and its group while the worker is not collected;
- every process with `WB_OUTPUT_DIR=<this attempt>/out` in its environment. On macOS `ps` rewrites bytes outside printable ASCII, so there the end of the path after the last such byte is compared, which always holds the folder of the attempt;
- every process that an earlier look of this attempt selected (a root), by pid and start time;
- every descendant of a selected process, and every member of a group whose id is the pid of a selected process. Within one kill, a selected group stays selected while it has a member, also after its leader is gone.

A living worker is stopped in this order:
1. One look at the table. What it selects becomes a root for every later look: once the worker is dead, nothing else names a child that left its group and its environment. This look holds the kill back for at most 1 s; without a table in that time the daemon goes on.
2. SIGKILL to the worker alone, whatever the look gave. It needs no table and no start time, because the pid of a child that is not collected cannot be reused.
3. The kill of the tree: look, kill what is selected, look again after 50 ms. It ends when two looks in a row select nothing and no process changed while its environment was read. What it selects becomes a root too.
4. While the worker still lives, all of this again, 1 s after the last kill ended.

A worker that is already dead (it ended by itself, or a recovery) has only step 3. A recovery finds the worker by its record.

The table is read on a helper thread. A read that does not return is waited for again and not started twice, and each `ps` is ended after 5 s. If step 3 gets no table within 5 s, the kill counts as failed and the attempt stays open.

Rules for all of it: After a restart nothing is selected by a group number alone; an old worker is matched by machine boot, pid and start time. SIGKILL goes to single pids of the daemon's own user, never to a group, and the start time is compared again right before each signal (Linux: through a pidfd). The limit of step 3 is 5 s, checked between two looks. One look can itself wait 5 s, so a kill can take about 15 s (three looks of up to 5 s) when the table is slow, and on macOS longer, because the start time before each signal is one more `ps`. This also finds the agent of a worker that died before it knew its group. The daemon's own pid is never selected, and never anything by the number of the daemon's own group; a marked process or a descendant that moved into that group is selected one by one. Known gap: a child that no look saw, because it left group and environment and lost its parent before the first look, is not found. That includes every worker that ends by itself, since no look comes before its death. Environments are compared in memory and never logged. Limit: a process that left the group and hides its environment (on macOS: system binaries) escapes. That is accepted for test builds only; 10C-09 closes it.

**Stopping the daemon.** `serve` calls `stop_all` once, right after `attempts` returned, for every result: a signal (exit 0), `node_disabled` (3), enroll again (4), identity changed or any other failure (1). The exit code stays as today. `stop_all` runs on its own thread; `serve` waits for it or for the next signal, which ends the daemon at once. For that, `run` hands `serve` the signals themselves, not a future that is used up by the first one. After `node_disabled` and enroll again, one deletion pass of at most 30 s follows on the same thread (section 13); it deletes nothing while an attempt has not ended. Without workers and old workspaces nothing takes longer than today.

A stop has an upper limit, `STOP_LIMIT`, 60 s, whatever the command asked for:

| Step | At most |
|---|---|
| `Cancel` with `graceMs`, but at most 30 s | 30 s |
| `killGraceMs`, but at most 15 s, then the kill | 15 s |
| Tree dead | 5 s |
| Copy the evidence, write the events | 10 s |

An attempt that still prepares its workspace stops there. One that waits for `Hello` is killed at once. When the time for the copy is over, files not yet copied are logged and left out; if one of the two required files is among them, the attempt stays open. Whatever is open after 60 s is left to the next start (10.3). A stop deletes only `run/`, which holds the prompts, and leaves the rest of the workspace: line `closed` is written, and after the next start the thread of 10.3 deletes the rest, no longer before the daemon connects (for a disabled node see section 13). Until then the repository copy stays on the disk, in folders with mode 0700.

**stderr** of the worker is always read to its end. The first MiB goes, redacted and with control bytes escaped, to the daemon's stderr behind `worker <id>: `. The rest is dropped.

### 10.7 Files

All work starts from held descriptors and opens one component at a time with `O_NOFOLLOW`; a directory on another device is neither entered nor deleted. This one path serves both systems. `openat2` (04 §13) would add protection against bind mounts, which nobody can make in part B; part C decides again.

- **Layout** of 04 §5, all 0700. `work/<execution>-<fence>` must not exist before (`fence`, not `attempt`: row 1 of 10.2 knows an attempt by execution and fence).
- **Copy.** Only `repoPath`; `repoUrl` or neither: `worker.spawn_failed` (`workspace`). The path is absolute, resolved once, a directory, and neither inside the data directory nor above it. Files are copied by content, links as links, without reading the target; FIFO, socket and device are skipped. Modes keep only the owner's bits. At most 1,000,000 entries and 100 levels. An entry of the source that disappears during the copy is skipped. `.git` is copied as plain files; the daemon starts no program (10C-18).
- **Agent configuration.** With `repoAgentConfig` = `ignore`: every entry of `repo/`, at any depth and of any type, whose name equals one of `repoConfigPaths` (ASCII case ignored, because macOS ignores it) moves by `renameat` to `repo-agent-config/<n>-<name>`. A folder moves whole. `repo-agent-config/` is new. After the move, each name is looked up in every folder of `repo/`, without following a link; what the file system still finds is moved too, until it finds nothing (on macOS `AGENTſ.md` opens as `AGENTS.md`).
- **Evidence.** The events go to the spool like any other. The files are copied after the tree is dead (10.6). For each: open as in 04 §13; regular file, one link; at most 100 MiB and the rest of `maxArtifactBytes`. `.wb-removed-*` at the top and `_daemon/` are refused. The bytes are hashed while read; a hash or size other than the declared one is refused. Each file counts towards `maxArtifactBytes` with the larger of bytes read and bytes written, because redaction can make a copy longer; also a refused file, whose partial copy is deleted. The copy is redacted and hashed again; that second hash is its name in `artifacts/<execution_id>/`. A file with a known secret that is not text is refused; this never applies to NDJSON, where the secret is replaced and the file kept. File and directory are fsynced. A refusal is logged and does not stop the run. No index file: which copy belongs to which path matters first for the upload, so M4 adds it.
- **NDJSON** (`*.ndjson`, `*.jsonl`): line by line, every parsed string and key. A line that is not JSON is redacted as text. `*.json`: parsed as one value. What is written is always serialised from what was parsed, never the original bytes. The value is redacted while it is read, without building it whole in memory; the order of keys and duplicate keys stay. Nested too deep for the parser: in NDJSON the line becomes `"[REDACTED:nested-too-deep]"`, and a `*.json` file is refused (for `result.json` a success then ends as `evidence.missing`, 10.6). A lone surrogate escape is replaced by `\ufffd` before parsing; a line that starts with `{` or `[` and still fails on a number out of range becomes `"[REDACTED:unreadable-json]"`, and such a `*.json` file is refused; a number that holds a secret is written as a redacted string. A line or a `*.json` file above 16 MiB: the file is refused (`TooLarge`), because as text an escape could hide a key. A `*.json` file that is not JSON, and other text: as a stream with overlap.
- **Delete.** Only after the tree is dead; if the process list is not empty, nothing is deleted. `run/` first. Iterative, with a fixed number of descriptors, whatever the depth of the folders. Deletion goes on after an entry that fails. An error is logged and tried again by the thread of 10.3; it never ends the daemon, blocks the start or keeps the slot. Missing rights of a folder are restored through a held descriptor, never through a path (Linux: a descriptor opened with `O_PATH` and `O_NOFOLLOW`; macOS cannot open such a folder, so there it is one name below the held parent, without following a link). For macOS: only if `fstatat` shows a folder on the same device. Afterwards open it with `O_DIRECTORY` and `O_NOFOLLOW` and compare device and inode; a mismatch is an error, and the folder is not entered. A detached process can still be alive here, so a dead tree is no reason to skip this. Part C checks it again.

**Redaction, shared code.** `redact.rs` moves from `wb-worker` to `wb-domain` without a change of its rules, so the security-critical code exists once. `main.rs` of the worker imports it, and `crate::redact` stays valid there. Added:

```rust
/// `secrets`: label and exact value. Also finds the URL-encoded forms.
/// `Err` holds the label of a secret that is too short to redact.
pub fn with_secrets(secrets: Vec<(String, String)>) -> Result<Redactor, String>;
```

- Base64, for both callers: a run of at least 16 characters of either alphabet is decoded from each of its first four positions. Line breaks inside a run are skipped, with the spaces and tabs right after them. If the decoded bytes hold a secret or a key of a known format, the characters that encode the match become `[REDACTED:base64]`, and the rest of the run stays. In decoded bytes `sk-` does not count as a key when both bytes before it are letters or digits. This covers all three offsets and both kinds of key in 10B-10. The decoder is a few lines, because `wb-domain` has no base64 crate; the daemon's tests check it against the existing one.
- Secrets shorter than 8 characters are refused by `with_secrets`: they would destroy normal text. The feed then ends the start with exit 2; what M4 does with such a key is decided there, never by ignoring it.
- An event is redacted as JSON: every string and key of the protobuf message.
- Net against accidents, not against a hostile agent (WB-010, risks).

### 10.8 `daemon.toml` and the adapter report

Optional file in the data directory, 0600 or 0644, own user, no link. A small strict parser in `config.rs`; no TOML crate for two keys:

```toml
max_workers = 2                      # 1 to 64, default 1
[adapters.claude-code]
binary = "/absolute/path/to/claude"
```

Comments and empty lines are allowed. Any other line or key, also one planned in 01 §9.2, ends the start with exit 2 and names the line number.

Added 2026-12-25 (part D, status in `WB-010.md`): the section `[container]` with `socket` and `accept_rootful`, and the key `image` of an adapter in place of `binary`. For such an adapter `--capabilities` runs in the image. Rules: `WB-010-tasks-d.md` 1.5 and 1.7.

The daemon does not search for a CLI by itself: its name is framework knowledge, which CI-02 keeps out of the daemon. The variable name comes from the id: upper case, `-` as `_`.

Binaries (security review of B-02, 2026-12-24): the path of each `binary` and of `wb-worker` is resolved once at the start, and that path goes to the worker, so an update that moves a link needs a restart of the daemon. The file and every parent folder belong to root or the daemon's user and are not writable by everyone, also not with the sticky bit (`/tmp`): else exit 2. Writable by the group: one warning, because Homebrew's folder is. A missing binary is left out with one log line. `binary` must be the real program: a shim of Volta or mise, which chooses by its call name, does not work. Refused although harmless: a `/` that belongs to another user (a container with a user namespace); a Homebrew that another account installed is refused on purpose. Not seen by the check: ACLs on macOS, changes after the start, and the interpreter of a script (`#!/usr/bin/env node` is searched in `PATH`). Accepted by the security-reviewer for part B.

`Adapters`: once at the start (hourly and SIGHUP of 04 §7.2 come with part C), `wb-worker --capabilities` with the environment of 10.6 without the workspace entries, limit 10 s, output at most 64 KiB. Each `AdapterHealth` becomes the capability `adapter/<frameworkId>` with that object as value. Without an `[adapters.*]` entry the daemon does not start the worker and reports no adapter, so today's installations, which have no `wb-worker`, do not change. An adapter that the worker names without such an entry is left out. All adapter entries of one report together are at most 16 KiB (from C-10 on 11 KiB and 59 entries, because `isolation/process` and `consent/projects` share the 16 KiB; `WB-010-tasks-c.md` section 4), measured as encoded protobuf with keys and framing (not as JSON text), because the server takes at most 65,544 bytes per message and `Hello` also carries up to 1,000 streams. A configured adapter that does not fit, or breaks another limit of the server, is left out, is not usable, and gets one log line with its id. No worker binary, a timeout or bad output: no entry and one log line; the daemon goes on. `Hello` does not wait: it carries what is known, and one `CapabilityReport` follows when the check ends during a session. `max_workers` replaces the constant; `running_workers` is the real number; the list `running` of the heartbeat stays empty until M4.

### 10.9 The misbehaving worker

The product worker gets no test switch. `crates/wb-acceptance/examples/fake_worker.rs` is a test program that `cargo test` builds; it may use the dev-dependencies, so no manifest edge to a product binary is needed. It answers `--capabilities` with one healthy adapter, whose id it derives from the name of the variable `WB_ADAPTER_<ID>_BINARY`: CI-02 also reads `examples/` and refuses the literal there. In `run` it sends a correct `Hello`, reads `Start`, and takes its script from the first prompt line that starts with `wb-fake-worker: `, a JSON array of steps:

| Step | Effect |
|---|---|
| `["event", "<type>", {changes}]` | A correct next event with the named envelope or payload fields replaced |
| `["raw", "<hex>"]`, `["length", n]` | Bytes, or only a length, on stdout |
| `["log", ["<part>", ..]]` | Parts on stderr, each in its own write |
| `["file", "<path>", "<text>"]`, `["link", ..]`, `["hardlink", ..]`, `["fifo", ..]` | Something in `out/` |
| `["fds"]` | The numbers of its open descriptors above 2 to `out/fds`, taken at its start |
| `["evidence", "<path>"]` | Announces it with its true hash |
| `["swap", "<path>", "<target>"]` | A process swaps the file and a link. It left the group, has another parent and an empty environment, so the tree kill misses it and it still runs while the daemon copies and deletes. It ends after 60 s; its pid is in a file outside the workspace, and the test kills it |
| `["flood", n]` | n valid progress events |
| `["success"]` | `result.json`, transcript, their evidence, `EXECUTION_COMPLETED` |
| `["ignore"]` | Ignores a closed stdin, `Cancel` and SIGTERM |
| `["sleep"]`, `["exit", code]`, `["abort"]` | Ends the script; `sleep` lasts at most 600 s |

## 11. Tasks

**B-01 Shared redaction, manifests, skeleton**
- Owner: backend-engineer. Tier: critical. securityReview: true (redaction).
- Files: `crates/wb-domain/src/redact.rs` (new), `crates/wb-domain/src/lib.rs`, `crates/wb-worker/src/redact.rs` (removed), `crates/wb-worker/src/main.rs`, `crates/wb-daemon/Cargo.toml`, `crates/wb-acceptance/Cargo.toml`, `Cargo.lock`. Once, as a skeleton that is then handed over: the new files of B-02, B-03 and B-04, and the `mod` lines in `crates/wb-daemon/src/main.rs`.
- Do the redaction part of 10.7. Manifests: `time` (workspace) for `wb-daemon`; `wb-domain` and `time` as dev-dependencies of `wb-acceptance`. Any new third-party crate in `Cargo.lock` is a reason to stop and ask. All tests of part A stay green.
- Unit tests: base64 at three offsets, both alphabets, across a block border, exact and known-format; URL form; a short secret refused.
- Covers: base of 10B-10.

**B-02 Spool, session, config, report, test switches**
- Owner: backend-engineer. Tier: critical. securityReview: true (test switches, spool).
- Files, all in `crates/wb-daemon/src/`: `spool.rs`, `session.rs`, `failpoint.rs`, `main.rs`, `config.rs` (new), `adapters.rs` (new), `state.rs`, `identity.rs`.
- Do 10.1 (reading the feed), 10.5, 10.8, and the call of `stop_all` in `serve` (10.6). The scan `no_other_file_names_a_test_variable` gets every new file; `start_checks` gets `work/`, `workers/`, `artifacts/`.
- Unit tests: a `DISPATCH_TASK` from the server ends the session and nothing starts; skip without feed, with another binary, or with a `wb-fake-agent` in another folder, is refused; feed and secrets file with mode 0644 or as a link; a half frame; no worker process without an `[adapters.*]` entry; two living workers never pass cap minus reserve together; the case of the review (own backlog, living workers at their limit, then `append_rest` of four dead ones), after which the daemon still appends until its own bytes alone reach the cap, also after a restart, and the spool is `high`; a signal during a `supervise` that blocks ends the daemon; adapter entries at 16 KiB and one byte above, with the log line; a worker stream is not declared and not sent; heartbeat, `Hello` and an answer to a batch while the spool lock is held; an empty worker stream is still there after `load`; `stop_all` is called once for each end of `attempts`; a second signal ends the wait; each refused line of `daemon.toml`.
- Covers (product side): 10B-02, 12, 13, 16, 18; the config half of 05.

**B-03 Supervisor**
- Owner: backend-engineer. Tier: critical. securityReview: true (process start, environment, frame checks, kill).
- Files, all new in `crates/wb-daemon/src/supervisor/`: `mod.rs`, `admit.rs`, `journal.rs` (10.3), `attempt.rs`, `frames.rs`, `tree.rs`.
- Do 10.2, 10.3, 10.4, 10.6. `admit`, `frames` and the result table are pure functions with their own unit tests.
- Unit tests: each row of 10.2 and of the result table; a crash between any two writes of 10.2, 10.3 and 10.6: no event twice under two ids, none missing; an open attempt of another node; a start with the daemon's own bytes at the cap returns, and the attempt is closed once room is made, with one `ended` line and each event once; a line of `commands.log` that fails halfway is cut back; an end event behind damage gives `worker.orphaned`; the start returns while old workspaces are still there, `run/` of a recovered attempt and its `.part-*` files are gone by then; an entry that cannot be deleted does not starve the next one; a stop during a pass; the exact limit and one above it, with evidence and end event outside the count; `EXECUTION_FAILED` alone; a completed output that redaction makes too large; the rest of a dead worker at a full cap is stored whole; more than 256 KiB from the pipe after the death is `protocol`; a full disk cuts it, with a lost `EXECUTION_FAILED` and with a lost `EXECUTION_COMPLETED`, and the message names both numbers; a stop with a grace of one hour; a worker that never reads stdin; a blocked living worker that goes on when `ack` of an old daemon stream frees room, with every event stored once (real spool and real pipe; shown red once without the wake-up, which is the retry every 100 ms); a cut last frame; each source rule, and a child id that is taken; a binary replaced between two starts; the tree without the daemon itself and its group, but with a marked process and a descendant in that group, with a reused pid, and with another machine boot.
- Covers (product side): 10B-01, 03, 04, 05, 08, 09, 11, 14, 15, 16.

**B-04 Workspace and evidence**
- Owner: backend-engineer. Tier: critical. securityReview: true (files controlled by the repository and the agent).
- Files, new in `crates/wb-daemon/src/`: `workspace.rs`, `evidence.rs`, `safe_fs.rs` (the common walk).
- Do the rest of 10.7.
- Unit tests: link at each level; FIFO; hard link; a component swapped between two steps; wrong hash; size limits; `.wb-removed-*`; NDJSON with an escaped key; names in another case, and on macOS `AGENTſ.md`; a source above the data directory; refused files that use up the byte limit; a copy that redaction makes longer than the limit; a value nested too deep, as a line and as a `*.json` file; NDJSON with a secret and a byte that is no text; a source file and a source folder that disappear during the copy; a deletion that goes on after an entry that fails; a deletion of 5,000 nested folders, of a folder without rights, of one that is swapped for a link or another folder while its rights are restored, and a second try after an error.
- Covers (product side): 10B-06, 07, 10 (files), 17.

**B-05 Harness and criteria**
- Owner: qa-engineer. Tier: critical. securityReview: false.
- Files, in `crates/wb-acceptance/`: `examples/fake_worker.rs` (new), `tests/d_supervisor.rs` (new, `t10b01` to `t10b18`), `tests/support/feed.rs` (new), `tests/support/mod.rs`, `tests/support/daemon.rs`, `tests/ci11_features.rs`.
- The harness writes the feed, reads spool, `commands.log` and `artifacts/` from the disk, and uses grace, kill grace and lease of 3 s. It writes a `daemon.toml` with the absolute path of the `wb-fake-agent` next to the daemon. The existing tests of the capability set (`t8b03` and others) have no `daemon.toml` and stay unchanged.
- The real worker with `wb-fake-agent` proves 10B-01, 03, 04, 05, 06, 07, 11, 14 (first case), 16 and 18, and one full success. The fake worker proves 08, 09, 10, 12, 13, 14 (second case), 15 and 17.
- Controls: 10B-01 the same command runs with the skip on; 10B-04 another fence does start a worker; 10B-10 the planted values are in the worker's own files; 10B-12 see below; 10B-13 the delay shows in the time of the spool files; 10B-14 the old processes were alive before the restart; 10B-17 the target outside is unchanged and its content is nowhere in `artifacts/`. 10B-06 and 10B-17 also have a link to a FIFO outside: a daemon that opened it would hang, so a pass shows that it did not.
- 10B-12. At the small cap: the worker is alive, the numbers stop growing without a gap, and a second command is still answered with a recorded `TASK_REJECTED`. The control changes; the criterion in `WB-010.md` does not:
  - Before: "the flood ends when room is made."
  - After: "the same flood with a large cap runs to its end; and at the small cap, when the blocked worker is killed, the events that the daemon held follow in the spool without a gap."
  - The flood is deterministic, and the large-cap run asserts its exact last sequence number.
  - The new control proves less on one point. "A blocked, living worker goes on when room is made" is NOT RUN as an acceptance test, due M4: before M4 nothing frees room in a running daemon with the feed on. A unit test of B-03 covers it until then. Decided with the advisor on 2026-12-24 ("Duyệt lần 46").
- 10B-03 also has a case with the step `fds`: the list is empty.
- 10B-08: exits 0, 10, 11, 12, 20, 30, 31, 70 and a signal, with and without an end event. Also a success without `result.json`, one without a transcript, and an agent that deletes `out/` (`replace` `.`): all three `evidence.missing`.
- 10B-02: `ci11_features.rs` asserts that `wb-worker` has no feature `failpoints` and that a release build of `wb-daemon` with it fails. The search in the binaries is in B-06.
- Covers: 10B-01 to 10B-18.

**B-06 Check script**
- Owner: devops-engineer. Tier: standard. securityReview: false.
- Files: `scripts/check.sh`, `scripts/check-extra.sh`.
- Build `wb-worker` and `wb-fake-agent` into the acceptance directory, next to the daemon, without features. Add `wb-worker` to the search for test switches, and search the daemon also for the text `isolation is off (test build)` of 10.1, with the test build as control; the same search on the release binaries in `check-extra.sh release`. Summary: 18 keys `10B=t10bNN`, pattern `t10[ab]`.
- Covers: 10B-02 (binaries).

## 12. Criteria

| Criteria | Product | Test |
|---|---|---|
| 10B-01, 03, 04, 08, 09, 11, 14, 15 | B-03 | B-05 |
| 10B-02 | B-02 | B-05, B-06 |
| 10B-05, 10B-16 | B-02, B-03 | B-05 |
| 10B-06, 07, 17 | B-04 | B-05 |
| 10B-10 | B-01, B-03, B-04 | B-05 |
| 10B-12, 13, 18 | B-02 | B-05 |

## 13. Risks and who verifies

| Risk | Verifies |
|---|---|
| A worker starts in a normal build, or without isolation | security-reviewer on 10.1, `failpoint.rs` and every caller of the feed; 10B-01, 10B-02 |
| Two workers for one execution, or an accepted execution that is lost | code-reviewer on the order of writes in 10.2 and 10.3; 10B-04, 10B-14 |
| A signal reaches a foreign process | code-reviewer and security-reviewer on `tree.rs` |
| A forged frame. Until part C the agent runs as the same user beside the worker | security-reviewer on `frames.rs`; accepted for test builds with the fake agent only; closed by 10C-17 |
| Repository or agent leads the daemon outside its folders | security-reviewer on `safe_fs.rs`, `workspace.rs`, `evidence.rs` |
| A secret reaches the disk: spool, log, `artifacts/`, temporary copy, `commands.log`. The unredacted bytes of an evidence file are never written: hash, redact and write in one pass | security-reviewer; 10B-10 |
| Deadlock or endless wait: full pipe, full spool, slow disk, a worker that reads nothing, a stop without end | code-reviewer on `attempt.rs`, `spool.rs` and `serve`; 10B-12, 13, 15, 16 |
| After a stop, the repository copy, `home/`, `tmp/` and `out/` stay on the disk until the thread of 10.3 deletes them after the next start. The last three can hold unredacted agent output. The prompts are deleted | security-reviewer; before M4 brings real keys, a stop deletes those three (section 7) |
| A disabled node learns `node_disabled` within moments of each start and ends, so the deletion thread would never finish. Decided by the EM on 2026-12-24, confirmed by the security-reviewer: when the daemon ends by itself (`node_disabled`, enroll again), it first finishes one pass of at most 30 s, and a log line near the end gives the path of `work/` if something is left; a signal still ends it at once. For the operator's documentation, due with M4: "After disabling a node for good, stop the service, check that no `wb-worker` or agent process is left, then delete `work/` in the data directory." | security-reviewer; unit test in B-03 |
| Known limit: a detached process, or on macOS a `uchg` flag or a deny ACL, can keep files of the workspace from being deleted | security-reviewer. The detached process is a duty of part C (10C-09). The macOS part is a condition before any real agent runs there: an acceptance criterion of the ticket that first reports a macOS profile (after S-09), "a workspace with a `uchg` file, with more than 10,000 of them in one folder, and with a deny ACL is deleted completely". The tests of part E with the real CLI do not pass the daemon's gate, so the whole throwaway macOS user or VM is deleted afterwards |
| Known limit of the redaction: broken JSON is redacted as text, so a secret that contains `"` or `\` can survive there in its escaped form, and so can any secret written with escapes such as `\u0041` | security-reviewer on `evidence.rs` |
| Known limits of the redaction in JSON: a secret of 20 or more digits written as a number in a file (17 or more in the free JSON of an event, which travels as a float) is rounded before the check, so about 17 leading digits can stay; in the worker's own transcript a line that the parser refuses is redacted as text only, and the daemon's copy closes that | security-reviewer |
| Moving `redact.rs` changes what part A proved | code-reviewer; the tests of part A run unchanged |
| Known limit of the redaction: a base64 JWT can be missed when other characters are glued in front, for example a plain word on the line before (852 of 4,000 tries), or when it is above about 4 KB and crosses a block border. An exact secret that the daemon knows is still found | security-reviewer on `redact.rs` |

The security-reviewer reads this split before step 2, and B-01 to B-04 before the merge.

## 14. What part B does not prove

- **Only on Linux:** `/proc` in `tree.rs`. A run on the Mac proves the `ps` half only; the criteria need both CI jobs.
- **Part C:** isolation, consent, the egress proxy, git repositories, detached processes (10C-09), resource limits and usage, the outside proof of the self-check targets. Its unit change (`Delegate=yes`) also sets `KillMode=mixed` and a stop time of 75 s in systemd and launchd (`STOP_LIMIT` 60 s, 2 s for closing the session, and a margin): by default systemd signals worker and agent together with the daemon, and launchd is believed to wait only 20 s. The service steps must then install `wb-worker` next to the daemon. From the last security review of part B (2026-12-24): test the detached child of 10C-09 also when the worker ends by itself and when the daemon is killed and started again; it must be dead before evidence is copied or the workspace is deleted. Part D proves the same for the container, next to 10D-04.
- **M4:** commands from the server, sending worker streams, acknowledgements and compaction of `commands.log`, the clock offset, keys, upload with its index of the copies (the uploader skips names that start with a dot: unfinished copies). Ingest treats a second event with a known `eventId` as a duplicate only when it comes from the same stream (10.3); an `eventId` or a child id that belongs to another stream is refused, because a worker chooses these ids (security review of B-03); and accepts `WORKER_EXITED` of a worker whose `WORKER_STARTED` was lost in a crash. The reconciliation must not conclude that an attempt is lost while the node still holds it open (10.3, no room or a surviving process). A worker stream with damage before its last segment can never be sent up to `finalWorkerSeq`; M4 decides how such a run ends. **M5:** the stall time of `spool.full`, drain.
- NOT RUN, due M4: a blocked, living worker goes on when room is made (10B-12, acceptance test).
- A power loss, a real CLI, and a hostile agent: not proved here.

## 15. Gates

As section 6. Not run by the architect: any build or test. Believed, and proved by the task that needs it: `cargo test --workspace` builds the example (B-05); on macOS `ps` shows the environment of the fake agent (B-03).

Gate for the merge of part B: a search for `skeleton of B-01` in `crates/wb-daemon/src` finds nothing.
