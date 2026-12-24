# WB-010 tasks, part A: the worker and the `claude-code` adapter

Spec: `docs/specs/WB-010.md` (approved 2026-12-24). Architect: 2026-12-24. Scope: criteria 10A-01 to 10A-20 only; parts B to E get their split later. Security review of this split: 2026-12-24, its findings are in the text. Status: not started. No new ADR, crate, route, migration or process. Contracts: C1 and C2 change once (entry 6 of `docs/p0/contracts/change-procedure.md`); C3 to C6 stay.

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
- `AdapterHealth` also holds `repoConfigPaths` (03 §11.6).

Not frozen: it belongs to C7, open until G2.

### 2.3 `wb-worker` from outside (A-03)

Commands: `run`, `--capabilities`, `--version`. Anything else, or `run` with a terminal on stdin: usage error, exit 2, nothing on stdout.

`run`, in this order:
1. Write `Hello`.
2. Read `Start`. Another first frame, a frame above 4 MiB, a wrong `ipc_version`, a missing or malformed id, or `grace_ms` or `kill_grace_ms` of 0: exit 31, no event. stderr names the field, never its value.
3. Self-check: try to open each of `sandbox_check_paths` for writing (create, never truncate) and to connect to `sandbox_check_address` (`std::net::SocketAddr`, limit 1 s). One success, an empty list, a relative path or an unreadable address: exit 30, no event. The checks of ADR-0029 come in part C.
4. Checks before the adapter: hash of the snapshot, input equal to the snapshot (`policySnapshotId`, `credentialMode`), `tools` and `permissions` a subset of it. Then the adapter's `validate`. A failure: `EXECUTION_FAILED`, exit 12. `shell.mode = approval` and `cli-login` are `policy.unsupported` (approval is M5, 10-PM-6 (a)).
5. `EXECUTION_STARTED`, the adapter, evidence, final event, exit.

Exit codes: 04 §11. A panic is 70 and prints the place, never the message. EOF on stdin at any time: SIGKILL to the agent's group, exit 20.

| End | Event | Exit |
|---|---|---|
| Output completed | `EXECUTION_COMPLETED` | 0 |
| Output failed | `EXECUTION_FAILED` with its code | 10 |
| `Cancel` `user` | `EXECUTION_CANCELLED`, `confirmed` true | 11 |
| `Cancel` `timeout`, or the own deadline (`timeoutMs` from `Start`) | `EXECUTION_FAILED`, `limit.wall_clock` | 10 |
| `Cancel` `node_shutdown` | `EXECUTION_FAILED`, `node.shutdown` | 10 |

The first reason wins; a later `Cancel` changes nothing. `resolve_approval` is ignored in part A.

Envelope: three ids, node, worker and stream from `IpcStart`; run = `correlation_id`; task, execution and fence from the input. Build every event with `PlatformEvent::new`, so a wrong event cannot leave. One writer gives `sequence` from 1. Nothing but frames goes to stdout; logs go to stderr, redacted.

The worker reads two kinds of variables of its own: `WB_ADAPTER_CLAUDE_CODE_BINARY` (absolute path of the CLI; unset: `claude` from `PATH`), read under `adapter/` only, and those it passes on (2.5). The daemon fills the first from `[adapters.claude-code] binary` in part B. The CLI is resolved once, to an absolute path, and that path is used for every start. Empty and relative entries of `PATH` are ignored, and the agent gets `PATH` without them. A relative value of the variable means `Unavailable`.

`--capabilities` prints `{"adapters": [<AdapterHealth>]}` and exits 0, also when an adapter is `Unavailable`. It runs `<binary> --version`, limit 5 s, with the environment of 2.5 but without `ANTHROPIC_API_KEY`. Below 2.1.346 or no answer: `Unavailable`. Equal: `Healthy`. Above: `Degraded`. `credentialModes` is `["api-key"]`; `InBandApproval` is absent.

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
- One thread (`tokio` `current_thread`).

### 2.5 The agent process (A-03)

- Own process group (`process_group(0)`; signals go to the group). No `setsid` and no `unsafe`: a child that leaves the group is the sandbox's job (10C-09). Working directory `repo/`.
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
- After the agent's group is dead, the worker writes `result.json` and `transcript.ndjson` into `out/`. It first removes whatever stands at these two names, directories too, without following links; then it creates them new (`O_EXCL`, `O_NOFOLLOW`).
- If the agent deleted `out/` itself, writing there fails. The worker logs that, sends no `EVIDENCE_CREATED` for what it could not write, and still sends its final event with the normal exit code.
- `result.json` is `{"status", "error"?, "result"?}`. So a run that ended as `policy.violation` is marked in its evidence; the event payload has no field for that, and C1 and C3 stay as they are. Such a run never counts as a good result.
- One scan of `out/`, `O_NOFOLLOW | O_NONBLOCK`: only regular files with one link; at most `limits.maxArtifactBytes` in total. `result.json`, then the transcript count first; a transcript that does not fit is cut after a whole line, and the cut is logged; names that break the rules of 06 §2.1 or start with `_daemon/` are skipped and logged. A redacted file is replaced by a new one, never written through.
- `EVIDENCE_CREATED` for each file, sorted by path, also after a failure or a cancel. Then the final event.
- Output above 64 KiB: the reference of 03 §3.2.

### 2.8 The adapter (A-04)

Arguments, `api-key`: `-p --output-format stream-json --verbose --bare --no-session-persistence --setting-sources user --strict-mcp-config --mcp-config {"mcpServers":{}} --settings {"sandbox":{"enabled":false}} --permission-prompts none --tools <list> --allowedTools <list>`; if set `--model`, `--max-turns`, `--json-schema`; `--agents <file>` and `--append-system-prompt-file <file>`, both files in `run/`, mode 0600, so no prompt is in an argument. The last flag was seen in `--help`, not tried: part E proves it. The task prompt goes to stdin: prompt, `context` JSON-encoded in a block marked as data, the platform line about `out/` (03 §8a).

Tool names, closed table; a tool outside it is forbidden:

| Platform | Claude Code |
|---|---|
| `fs.read` | `Read`, `Glob`, `Grep` |
| `fs.write` | `Write`, `Edit`, `NotebookEdit` |
| `shell.exec` | `Bash` |
| `net.fetch` | `WebFetch` |
| `agent.delegate` | `Agent` (`Task` in `init.tools`) |

One exception: `StructuredOutput`, which the CLI calls itself for `--json-schema` (seen in recording `json-schema`). It is allowed only when `outputSchema` is set, and gives no `AGENT_TOOL_CALL`.

A shell permission becomes `Bash(<exact command>)`. A word with a character outside `A-Za-z0-9_@%+=:,./-` is not translated, so that command stays forbidden.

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

`validate`: `input.invalid` for an unknown tool, a subagent tool outside the parent's or equal to `agent.delegate`, an unknown key in `frameworkOptions`, a `model` that starts with `-`, `context` above 256 KiB.

### 2.9 `wb-fake-agent` (A-05)

It ignores its arguments. It takes its mode from the first line of stdin that starts with `wb-fake-agent: ` followed by a JSON array, because the environment is a closed list. The tests put that line into the prompt.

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
- Files: `Cargo.lock`, `crates/wb-worker/Cargo.toml`, `crates/wb-fake-agent/Cargo.toml`, `crates/wb-worker/src/main.rs`, `src/ipc.rs`, `src/run.rs`, `src/events.rs`, `src/self_check.rs`, `src/redact.rs`, `src/artifacts.rs`, `src/process.rs`, `src/adapter/mod.rs` (all in `crates/wb-worker/`, new except `main.rs`).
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

- Result schema: part A trusts the CLI's own check and only requires `structured_output`. A second check in the worker (03 §11.1) needs a JSON Schema crate; decide it before AT-11 (h) (M5). Until then this is a gap, not a pass, and no code may assume that the output matches its schema.
- Part B, daemon: a `DISPATCH_TASK` with a missing id starts nothing and logs an error (06 §7.2). A `graceMs` or `killGraceMs` of 0 would make the worker exit 31, so the daemon must refuse it before the start; the closed list of `TASK_REJECTED` reasons has no fitting word. Settle this in the split of part B.
- Part C: from then on the harness must start the worker inside the sandbox on Linux (WB-010, "What SP-08 changes").
