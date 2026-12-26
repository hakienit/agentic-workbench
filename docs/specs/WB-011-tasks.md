# WB-011 tasks: part A (definitions, policy snapshot, submit)

Spec: `WB-011.md`, approved by advisor decision 11 (`docs/p0/00-gaps.md`). Server only: no node, no worker, no key. The order of the whole wave, the shared contract change (task T0) and the documents step are in `WB-012-tasks.md` sections 2 to 4. Written 2026-12-26 from the code at commit b091b1b; nothing was built or run for it.

**How this wave is accepted** (decision 12): by the list of criteria in section 4, here 11A-01 to 11A-15, never as "part A". The switch for the fake agent (WB-012 12A-13 to 12A-15) belongs to part B of WB-011 and lands before, or together with, the first run of the new dispatch path with `failpoints`.

## 1. Order

| Step | Task | Owner | After | In parallel with |
|---|---|---|---|---|
| 1 | T0, T0-q, T0-w, hashes (`WB-012-tasks.md`) | | | |
| 2 | **11A-T2** freeze and projection (pure) | backend-engineer | hashes of T0; ADR-0035 read by the security-reviewer | WB-012 T1, T2, T3 and 11A-T1 |
| 3 | **11A-T1** agent registry | backend-engineer (server lane) | WB-012 T2 and the second C5 hash | 11A-T2, daemon lane |
| 4 | **11A-T3** workflow definitions, submit, run record | backend-engineer (server lane) | 11A-T1, 11A-T2 | daemon lane |
| 2 to 5 | **11A-T4** tests and rule tables | qa-engineer | contracts of section 2; shared files after WB-012 T4 | |

What exists today: the tables (migration 0001), the state machines (`wb-domain/src/state/`), `merge` and `PolicySnapshot` (`wb-domain/src/policy.rs`), the three installation switches (`config.rs`), the declared routes. What does not: `wb-workflow` has one empty module; `wb-store` has no module for agents, workflows or executions; nothing reads `default_policy`; the projection of `docs/p0/08` §3 exists only as a test copy in `wb-acceptance/tests/support/feed.rs`. No migration is needed for this part.

## 2. Contracts

### 2.1 C5 (declared by T0, served by 11A-T1 and 11A-T3)

Generic bodies of routes that were never served become schemas. Requests refuse unknown fields.

| Schema | Fields |
|---|---|
| `CreateAgentDefinitionRequest` | `name`, `frameworkId`, `promptTemplate`, `tools` (platform tool names), optional `outputSchema`, `defaultPolicy` (2.3), `model` |
| `AgentDefinitionDto`, `AgentDefinitionPage` | the same, and `id`, `organizationId`, `workspaceId`, `projectId`, `version`, `createdBy`, `createdAt` |
| `CreateWorkflowDefinitionRequest` | `name`, `spec` |
| `spec` | `tasks`, at least one; each: `taskKey`, `agentDefinitionId`, `dependsOn` (default empty), `idempotent` (default false), `requiredEvidence` (default empty), optional `timeoutMs`, `retry`, `cancel`, `approval` with the names and defaults of `docs/p0/05` §6.1 in camelCase |
| `WorkflowDefinitionDto`, `WorkflowDefinitionPage` | `id`, the three scope ids, `name`, `version`, `spec`, `createdBy`, `createdAt` |
| `AgentFrameworkDto`, `AgentFrameworkPage` | `id`, `displayName`, `enabled`, `health`: the words of `HealthStatus`, or `unknown` |
| `AgentExecutionDto` (gains) | optional `leftOutShellCommands`: list of argv lists (2.5) |

- Success stays 201 for the two `create` routes and 202 for submit.
- **422** is declared for `createAgentDefinition` and `createWorkflowDefinition` only. Body as every error: `error.code` = `input.unprocessable`, `error.field` = the path of the bad field, for example `spec.tasks`. A body that is not the declared shape stays 400 `input.invalid`. Why a new code: criterion 11A-05 asks for 422, and `docs/p0/02` §6.1 binds `input.invalid` to 400.
- `output_schema` of criterion 11A-04 is a field of the agent definition (`docs/p0/07` §3.3). The task names the agent.
- `listWorkflowRuns` stays planned in this part: no criterion of part A needs it. WB-013 part A builds it (13A-01 to 13A-04), before part F.

### 2.2 Definitions

- The version is `max(version) + 1` for the same name: per organization for an agent, per project for a workflow (the keys of migration 0001). Two creations at once: one gets 409 `conflict.concurrent_change` and can be repeated.
- The version of an agent name can therefore start above 1 when another project of the organization uses the name. This shows that the name exists, nothing else. The security-reviewer confirms that this is acceptable.
- 422 for an agent: unknown or disabled framework, invalid tool name, invalid `defaultPolicy`. 422 for a workflow: empty list, duplicate `taskKey`, unknown name in `dependsOn`, a cycle, an agent that is not in this project, a retry field against `docs/p0/05` §6.3, `approval.timeoutMs` not below `timeoutMs`. An agent of another project gets the same answer as one that does not exist.
- Limits (advisor decision 13): at most 50 tasks in a definition, `maxRetries` at most 10 per class, `subagents.maxDepth` of an agent at most 1: else 422. A prompt template has at most 32 KiB: else 400. Every body is a JSON object: else 400. An array where `defaultPolicy` or `spec` needs an object: 422.
- Audit in the same transaction: `agent_definition.created`, `workflow_definition.created`.

### 2.3 JSON of `default_policy` (organization, workspace, project, agent)

The nested names of `docs/p0/08` §3, every key optional, unknown keys refused: `filesystem` (`readOnly`, `deny`, `repoAgentConfig`), `network` (`allow`, `allowIpLiterals`, `allowPrivateRanges`, `allowPlainHttp`), `shell` (`mode`, `allow`, `approvalTimeoutSeconds`), `tools` (`allow`, `deny`, `mcpServers`), `subagents` (`allowed`, `maxDepth`), `limits` (the ten names).

- `PolicyLayer` has no `Deserialize`. The one parser is the strict type `DefaultPolicy` of `crates/wb-server/src/api/dto.rs` (built by T0), for the request and for the stored JSON of every tier. `policy/layer.rs` only converts `DefaultPolicy` to `PolicyLayer`; there is no second parser. C4 and its hash do not change.
- In an agent definition `tools.allow` inside `defaultPolicy` is refused with 422: the list is the field `tools`, one source only.
- A stored policy of a tier that does not parse ends the run with `validation.policy_ceiling`. It is never skipped.
- No route writes the policy of a tier in M4 (11-PM-9 (a)). Tests set it with SQL.

### 2.4 `freeze` (11A-T2; ADR-0035)

`freeze(&FreezeInput) -> Result<PolicySnapshot, ValidationFailure>`. Pure. `FreezeInput` holds the ids, the time, the submitter, the stored `default_policy` of each tier as raw JSON with the name of its tier (`freeze` parses it, so `wb-workflow` never reads a policy), the agent (tools, layer, adapter implementation), the task (timeouts), the id of the provider key if there is one, and the installation switches. `ValidationFailure` holds one `ErrorCode` and a text that names the field, never a value.

| Rule | Failure |
|---|---|
| Every value that the request (agent and task) sets is inside every ceiling, with the organization tier filled as below | `validation.policy_ceiling` |
| No tool of the agent is in `tools.deny` of any tier, and `agent.delegate` is not asked for while a tier sets `subagents.allowed = false`. The projection would drop such a tool without a word | `validation.policy_ceiling` |
| `shell.exec` is not asked for while the final `shell.mode` (after step 4 below) is `deny`, also when that is only the baseline because nobody set the mode. The projection would drop it too | `validation.policy_ceiling` |
| The **finished** snapshot is inside every ceiling | `validation.policy_ceiling` |
| `isolation` is `container` in this wave | |
| `repoAgentConfig = allow` needs `process`, so it fails | `validation.policy_ceiling` |
| `credential.mode` is `api-key`. `cli-login` is off (10-PM-6) and is never chosen | |
| `WB_API_KEY_RELAY_VERIFIED = false` switches `api-key` off for every submitter | `validation.credential_mode` |
| No enabled installation key for the provider in `secret_ref` | `validation.credential_mode` |
| The framework is disabled or has no adapter | `validation.definition` |

**Order inside `freeze`** (security review, 2026-12-26). `merge` alone is not safe: for `merge` a tier that sets nothing sets no limit, so with no organization policy a project that sets `allowPrivateRanges = true` or one more host would open it for an agent that asked for nothing.

1. **Fill the organization tier** where it is unset, before anything is compared or merged (`docs/p0/08` §3): `network.allow` = the host of the model provider, port 443; `allowIpLiterals`, `allowPrivateRanges`, `allowPlainHttp` = false; `repoAgentConfig` = `ignore`; `shell.mode` = `deny`; `readOnly` = empty. Not filled, because `docs/p0/08` §3 sets no limit there: `tools.allow`, `shell.allow`, `mcpServers`, and the numeric limits.
2. **Compare** each value that the request sets with the filled organization tier, the workspace and the project. A wider request fails; it is never narrowed silently.
3. **Fill the request** where it is unset with the baseline of `docs/p0/08` §3, for every field, the numeric limits too. **A ceiling permits, it does not grant:** when the organization opens a field and the agent and the task do not ask for it, the snapshot gets the baseline, so the field stays closed. An agent that wants it must set it. A baseline value that is wider than a ceiling is narrowed by `merge` and is no failure, because nobody asked for it.
4. **Merge** the filled organization tier, the workspace, the project and the filled request. Then lower `shell.approvalTimeoutSeconds` to at most `max(limits.wallClockSeconds - 1, 1)`. It is only cut down, never raised: a value of 0 that was set stays 0. This is the one approval timeout that counts at run time (`docs/p0/05` §6.1). `approval.timeoutMs` in `workflow_task.retry_policy` is only a copy from the definition, and no timer may read it.
5. **Check the finished snapshot** against each tier on its own, with the filled organization tier: allow lists are subsets (ports normalised), deny lists contain those of the tier, numbers are not higher, no loosening value is open where the tier closes it. This check is a function of its own and does not call `merge`. It can only fail through a fault in steps 1 to 4, and then nothing is stored.

- `process` (`docs/p0/08` §4: a personal node of the submitter with the capability and the consent) comes with part B and 11B-01. No criterion of part A needs it, and `container` is the closed default.
- With the relay switch off, `docs/p0/08` §4 would still allow `api-key` for a submitter with `secret.write`. The daemon refuses `env` (WB-012), so that run could never start. The closed rule is built now; criteria 11D-08 and 11D-21 stay in part D, and the `process` case of 11D-21 depends on 11-PM-2.
- The provider comes from `agent_framework.adapter_impl`, not from the framework id: CI-02 forbids the known ids as literals in product code.

### 2.5 `project` (11A-T2)

`project(&PolicySnapshot) -> Projection`: `tools`, `permissions` and `left_out`, by the table of `docs/p0/08` §3. `left_out` holds each argv of `shell.allow` with a space in a word, when `shell.mode` is not `deny`.

11A-12 stores nothing extra: the snapshot is immutable, so `GET /workflow-runs/{runId}` computes `leftOutShellCommands` from it. An empty list leaves the field out.

### 2.6 Submit and its steps (11A-T3)

The trait `WorkflowBackend` (`docs/p0/05` §9) gets only the operations used now, `submit_run` and `query_run`. The three functions of ADR-0035 are given at construction.

| Transaction | Steps | Events on the run stream, in this order |
|---|---|---|
| 1 | R1; creates the stream; audit `run.submitted` | run `created` |
| 2 | R2 | run `validating` |
| 3, valid | R3, R5, then per task T1, then T2, E1, E2 for each task without a dependency, then R6 | run `ready`; run `running`; `TASK_CREATED` per task; task to `pending` per task; task to `running` per started task; run `running` with sub-state `waiting_for_execution` |
| 3, not valid | R4 | run `failed` |

- `docs/p0/05` §12.1 step 2 holds this order as a table, one row per event kind (written 2026-12-26). `t11a09` pins that table; "per task" means the order of the tasks in the definition. E1 and E2 have no event type of their own: the execution shows in the `executionId` of the task event.
- Transaction 3 holds R3 and R5 together. Reason: a ceiling or a key can change between them, and there is no transition from `Ready` to `Failed` for a snapshot that no longer passes. Accepted by decision 12; `docs/p0/05` §12.1 step 2 says so now. The crash point C-12 stays (`validating`, before transaction 3).
- `correlationId` is the run id on each event; `seq` starts at 1 without a gap.
- `freeze` runs for **every** task in transaction 3, before the first write. So R3 and E2 judge the same rows, and a run with a bad second task creates no execution. Only started tasks store a snapshot.
- The state changes go through `transition` of `wb-domain/src/state/`. The decision function in `orchestrator.rs` is pure; ids and time are parameters (CI-07).
- Time is the database clock. Lock order as in `docs/p0/05` §10; the audit lock is last.
- `Idempotency-Key`: 1 to 255 printable ASCII characters without a space, the rule that `Command::new` has for its key (`MAX_IDEMPOTENCY_KEY_BYTES`); else 400. The insert is `ON CONFLICT (project_id, idempotency_key) DO NOTHING`; without a new row the first run is read and its body compared. The permission is checked before the key is looked up.
- **Same key, same body:** 202 with the first run (11A-06). **Same key, another body:** 409 `conflict.duplicate` with `field` = `Idempotency-Key`; nothing is written and the first run is unchanged (11A-07, `docs/p0/02` §6.1). `ApiError::duplicate` gives this answer already.
- **How the body is compared:** the body has two fields, and the run stores both: `workflow_definition_id` and `inputs` (both required in `SubmitRunRequest`). So the comparison is done in SQL on the stored columns: the same definition id, and `jsonb` equality of `inputs`. The rule: key order and white space do not count; numbers compare by value, so `1`, `1.0` and `1e0` are the same body; the order of a list counts; strings compare exactly; `1` and `"1"` differ, and a missing key differs from `null`. No hash of the body is stored: it would need a new column and a migration and would say nothing more. A ticket that later adds a field to the request, or changes `inputs` before storing them, must extend this comparison.
- A crash between the transactions leaves a run in `created` or `validating`. The same request sent again takes it on under the run lock. Another user with `run.submit` may send it. **The submitter is always `workflow_run.submitted_by`, never the caller:** the checks of Validating about the submitter, `submitterUserId` of the snapshot and the actor of later steps come from the stored run. The pass at start-up is part of M5 (C-12) and is not built here.
- `agent_execution.input` holds `AgentExecutionInput` with `attempt` 0, `fence` 0, an empty `workspacePath`, the projection, the prompt template unchanged as `prompt`, and the inputs of the run as `context` (data, never instructions). Nothing is inserted into the prompt text.

### 2.7 Reading

- Run, events and evidence list: the scope comes from the stored run. Not visible or not existing: the same 404.
- Events: `quarantined` rows are never returned. The evidence list is served and is empty in this part.
- `GET /agent-frameworks`: one row per `agent_framework`. `health` is the best value of the capability `adapter/<id>` over the **online nodes that the caller can see**; none is `unknown`. A capability that does not parse counts as `unknown`.

### 2.8 Writers (CI-03)

| Module of `wb-store` (new, or new functions) | Tables | Only caller |
|---|---|---|
| `agents` | `agent_definition` | `crates/wb-server/src/agent_registry.rs` |
| `workflow` | `workflow_definition`, `workflow_run`, `workflow_task` | `crates/wb-workflow/src/native/` |
| `executions` | `agent_execution` (state group), `execution_policy_snapshot` | `crates/wb-workflow/src/executions/` |
| `events` (run stream) | `event_stream`, `platform_event` | also `crates/wb-workflow/src/native/` |

## 3. Tasks

**11A-T1 Agent registry**
- Owner: backend-engineer. Tier: critical. securityReview: true (authorisation, data of other organizations).
- Files: `crates/wb-store/src/agents.rs` (new), `crates/wb-store/src/lib.rs`, `crates/wb-server/src/agent_registry.rs` (new), `crates/wb-server/src/api/agents.rs` (new), `api/mod.rs`, `api/mounts.rs`, `api/planned-routes.txt`, `api/error.rs` (the 422), `api/validate.rs`, `crates/wb-server/src/main.rs`.
- Do 2.2 for agents and the last point of 2.7. Mount four routes; `MAX_PLANNED` goes from 32 to 28.
- `defaultPolicy` is parsed by `DefaultPolicy` of `api/dto.rs`, which exists. The conversion to `PolicyLayer` comes from 11A-T2; if this task needs it earlier, wait for it.
- Covers (product side): 11A-01, 11A-15, the agent cases of 11A-02 and 11A-03.

**11A-T2 Freeze and projection**
- Owner: backend-engineer. Tier: critical. securityReview: true (every permission of an execution is decided here).
- Files: `crates/wb-server/src/policy.rs` (module lines only), `crates/wb-server/src/policy/layer.rs`, `policy/freeze.rs`, `policy/projection.rs` (new); `crates/wb-workflow/src/freeze.rs` (new) and its line in `crates/wb-workflow/src/lib.rs`.
- Do 2.3, 2.4 and 2.5. No SQL, no clock. The types `FreezeInput` and `ValidationFailure` belong to `wb-workflow` (ADR-0035). The two files of `wb-workflow` pass to 11A-T3 when this task ends.
- Until 11A-T3 calls them, unused functions need `#[expect(dead_code)]` with the name of that task; 11A-T3 removes it.
- Unit tests: every row of 2.4; each field that is wider than each tier; a policy that does not parse;
  - **no organization policy, a project that opens a field, an agent that sets nothing** (per case: `allowPrivateRanges`, `allowIpLiterals`, `allowPlainHttp`, an extra `network.allow` host, `repoAgentConfig`, `shell.mode`, `readOnly`): the snapshot holds the baseline. The same with the workspace as the tier that opens;
  - the same projects with an agent that asks for the field: `validation.policy_ceiling`;
  - the organization opens a field and the agent sets nothing: the baseline; the agent asks for it: open (control);
  - a tool of the agent in `tools.deny` of each tier; `agent.delegate` with `subagents.allowed = false` in a tier; `shell.exec` with a final `shell.mode` of `deny` (per case: nobody set the mode, a tier set `deny`), and with `allowlist` opened by the organization and asked for by the agent (control);
  - the check of the finished snapshot on its own: a snapshot made wider by hand in each field is refused; every row of the projection table; the hash of the result matches.
- Covers (product side): rules of 11A-10, 11A-11, 11A-12.

**11A-T3 Workflow definitions, submit, run record**
- Owner: backend-engineer. Tier: critical. securityReview: true (authorisation, snapshot, audit).
- Files: `crates/wb-store/src/workflow.rs`, `executions.rs` (new), `crates/wb-store/src/events.rs`, `lib.rs`; `crates/wb-workflow/Cargo.toml`, `src/lib.rs`, `src/freeze.rs`, `src/definition.rs`, `src/backend.rs`, `src/orchestrator.rs`, `src/native/mod.rs`, `src/executions/mod.rs`; `crates/wb-server/src/api/workflows.rs`, `api/runs.rs` (new), `api/mod.rs`, `api/mounts.rs`, `api/planned-routes.txt`, `api/dto.rs` (remove the `expect` on `SubmitRunRequest`), `api/state.rs`, `api/serve.rs`, `node_gateway/mod.rs` (the wrapper of `payload_to_json`), `Cargo.lock`.
- Do 2.2 for workflows, 2.6 and 2.7. Mount six routes; `MAX_PLANNED` goes from 28 to 22. Dependencies from the workspace only; a new crate in `Cargo.lock` is a reason to stop and ask.
- Unit tests: a cycle of one, two and three tasks; the decision function for a chain and for two free tasks; a second task whose policy fails leaves no execution; a run left in `created` is taken on by the same request; when a second user sends that request, `submitted_by` and `submitterUserId` of the snapshot stay the first user.
- Covers (product side): 11A-04 to 11A-14, the workflow cases of 11A-02 and 11A-03.

**11A-T4 Acceptance tests and rule tables**
- Owner: qa-engineer. Tier: critical. securityReview: false. The architect reviews the change of each rule table.
- Files: `crates/wb-acceptance/tests/r_common/mod.rs`, `tests/r_definitions.rs`, `tests/r_submit.rs` (new), `tests/ci03_writers.rs`, `tests/b_routes.rs`, `tests/w_static.rs`.
- Names `t11aNN_`, one parameterised test per criterion. Written from section 2; 11A-09 is written before 11A-T3 starts, because it fixes the order of the events.
- **Setup of every submit test:** the server starts with `WB_API_KEY_RELAY_VERIFIED=true`, and a `secret_ref` row (`model_api_key`, no organization, the provider of the adapter) is inserted with SQL, with placeholder bytes. `PUT /provider-keys` does not exist before part D, and without a key Validating refuses. The switch must be on, or these tests break when 11D-21 lands.
- 11A-11 has two cases: an organization policy whose `tools.allow` lacks a tool of the agent (`validation.policy_ceiling`), and the relay switch off with an **operator** as submitter (`validation.credential_mode`). The operator lacks `secret.write`, so no answer to 11-PM-2 changes this case. Each case has the valid submit as control.
- 11A-10 recomputes the hash from the stored content, then creates version 2 of the agent and compares the bytes. 11A-08 sends both requests at the same moment and repeats that 20 times.
- 11A-07 has two cases, other `inputs` and another definition. Each expects 409 `conflict.duplicate` with the field, one run, and the stored first run unchanged. 11A-06 also sends the same JSON with its keys in another order and with `1.0` for `1`, which is the same body.
- The agent of the valid submits asks for no `shell.exec`, except where the test opens the shell mode (11A-12): with the baseline `deny` the run would fail (2.4).
- 11A-12 needs `shell.mode = allowlist` in the organization policy **and** in the agent, and the argv in `shell.allow` of the agent: the baseline is `deny`, and a ceiling grants nothing (2.4).
- 11A-15 inserts the capability of a node with SQL. An extra case: a node of an organization that the caller cannot see changes nothing.
- 11A-13: the refusal window of `guard.rs` can suppress a repeated record, so each case uses a new user.
- Rule tables: the four rows of 2.8 in `ci03_writers.rs`, with a mutation test for each; in `b_routes.rs` the planned count 22 and the mounted count 46 (36 after WB-012 T2, 40 after 11A-T1). The status table for the 422 is a unit test in `openapi.rs` and belongs to T0.
- Covers: 11A-01 to 11A-15.

## 4. Criteria

| Criteria | Product | Test |
|---|---|---|
| 11A-01, 11A-15 | 11A-T1 | 11A-T4 |
| 11A-02, 11A-03 | 11A-T1 (agent), 11A-T3 (workflow) | 11A-T4 |
| 11A-04 to 11A-09, 11A-13, 11A-14 | 11A-T3 | 11A-T4 |
| 11A-10, 11A-11, 11A-12 | 11A-T2 (rule), 11A-T3 (stored and shown) | 11A-T4 |

All run in the jobs `linux` and `macos`, in local and hosted configuration as in WB-003 (3B-28). None needs [L] or [K], a node or a PM answer.

## 5. Risks, reviews, gates

| Risk | Verifies |
|---|---|
| A request that is wider than a ceiling is narrowed without a word, or a policy that does not parse is ignored | security-reviewer on `policy/`; 11A-11 |
| A project or workspace opens what the organization left unset | security-reviewer on steps 1 to 5 of 2.4 and their unit tests |
| A run is taken on with the rights or the id of another user | security-reviewer on 2.6; the unit test of 11A-T3 |
| A snapshot is stored that `policy` did not compute | security-reviewer; ADR-0035 point 3 |
| `GET /agent-frameworks` has no scope parameter and could show facts of other organizations | security-reviewer; the extra case of 11A-15 |
| The first run, or the 409, tells a caller without the right that a key is used | code-reviewer: permission before the key |
| Two runs for one key, or a gap in the run stream | code-reviewer on lock order and on the insert; 11A-08, 11A-09 |
| A prompt template that names a secret reference is stored until 11D-25 exists | accepted for this wave: no key value can be stored by a route, and nothing is dispatched |
| The version number shows that an agent name exists elsewhere in the organization | security-reviewer (2.2) |

Gates: each task runs `cargo fmt`, `clippy -D warnings` and the tests of its crates, with Postgres from `scripts/pg-test-cluster.sh`. The end of the wave uses the list of `WB-012-tasks.md` section 6. For this part the checks that matter are CI-01 (crate edges), CI-02 (modules, framework literals), CI-03 (writers), CI-04 (OpenAPI), CI-07 (no clock in the orchestrator) and CI-08 (one rule per route).

**Not proven by design:** that a snapshot is ever used (no dispatch); `process`, `cli-login` and the choice of a node; the reason why a run waits: the run shows only the sub-state `WaitingForExecution`, and the named condition is 11B-03; the pass over open runs at start-up (M5); redaction of run inputs beyond what exists; the web.

## 6. Open points for the EM

1. **Why a run waits.** The line "PM observes" of part A says that the run "says why". The criterion for the named condition is 11B-03, in part B. After this wave the PM sees that the run waits for execution, not which condition is missing.
2. **The error codes** are decided (`WB-012-tasks.md` section 8).
3. **ADR-0035** stays "proposed". The security-reviewer reads it before 11A-T2. Its change of `docs/p0/07` §4 takes effect when it is accepted.
4. For part B, not now: may an organization that set no policy use `process`? `docs/p0/08` names the ceiling but no default.
5. **Not built: the second permission check of the submitter.** `docs/p0/05` §2.1 asks Validating to check that the submitter may run each agent on the project. Today the permission is checked only for the caller of the submit request. If the submitter loses the right between R1 and Validating, and another user with `run.submit` sends the request again, the run still goes on with the first submitter. The check needs the roles of the submitter, which `wb-workflow` cannot read: `wb-server` must hand it one more function. Nothing is dispatched in this wave. It is built before the first dispatch, at two points: Validating (12B-26) and E3 (12B-27).
6. **Comes later: a maximum of the installation for memory and time** (12B-23 to 12B-25), before the first dispatch. Its value is the fixed baseline of `docs/p0/08` §3; no route changes it in M4. Until then these numbers have no ceiling when no tier sets one.
7. **Told to the PM afterwards: the approval timeout.** When a task sets none, the default of 15 minutes is cut to just below the timeout of the task, so a short task does not fail on a value that nobody set. When the task sets a value that is not below its own timeout, the definition is refused with 422 on `approval.timeoutMs`. A value that is accepted is still lowered in the snapshot when a policy tier or the agent shortens the wall clock below it (2.4 step 4, `docs/p0/05` §6.1).

## 7. Later

**Before the first dispatch**, work that this wave leaves to part B. The gate itself is in `WB-012.md`, "Gate before the first dispatch".

- The submitter is checked again at Validating (12B-26) and at E3 (12B-27).
- The maximum of the installation for memory and time (12B-23 to 12B-25).
- The event cursor: `GET /workflow-runs/{runId}/events` refuses a cursor with more than 64 streams (`MAX_CURSOR_STREAMS` in `api/runs.rs`), but the server can itself give out such a cursor when a run has more streams. The client then gets 400 and cannot read the rest. This wave has one stream per run; part B adds more.
- `maxRetries`: the limit of 10 holds for each retry class, not for the sum of the classes, and no code reads it yet. The task that builds retries decides whether a task needs a total.

| Part | Waits for |
|---|---|
| B: dispatcher, receipt path, `process` in `freeze`, stored waiting reason | this part; 11-PM-1; [L] runs need 12-R-1. With WB-012 12A-13 to 12A-15 and 12B-08 to 12B-12 |
| C: ingest | parts A and B; 11-PM-1 |
| D: provider keys, relay, 11D-06, 11D-08, 11D-21, 11D-25 | parts B and C; WB-012 12E-01 to 12E-06, 12E-22; 11-PM-2 for one case of 11D-21 |
| E: evidence | parts B and C; WB-012 part C; 11-PM-1 |
| F: whole path, no route of parts A to F left in the planned list (11F-21). `listWorkflowRuns` is built earlier, by WB-013 part A; 11F-21 still checks it | parts A to E |
| G: one real run | the gate, 11-PM-2, 11-PM-3, 11-PM-6, 11-PM-7 |
