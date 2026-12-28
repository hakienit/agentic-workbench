# WB-011 tasks: Wave 2 (one task) and Wave 3 (part B, held)

Spec: `docs/specs/WB-011.md`, approved by "Quyết định thay PM (advisor) 11" (2026-12-26). Written by the solution-architect on 2026-12-27 from the code at the end of the first wave; nothing was built or run for it. The first wave is `WB-011-tasks.md`. The order of all waves, the lanes and the replies of the PM are in `WB-012-tasks-2.md` sections 1 and 2.

## 1. Scope

| Wave | Tasks | State |
|---|---|---|
| 2 | 11A-T5: the event cursor | starts at once |
| 3 | 11B-T0 to 11B-T5: part B of this spec, with 12A-13 to 12A-15, 12B-08 to 12B-12, 12B-21b, 12B-24, 12B-25b and 12B-27a of WB-012 | **open** since 2026-12-28: the PM replied "11-PM-1: (a)" ("Duyệt lần 52"), and decision 25 starts it |

Not in these two waves: parts C to G. Part D waits for part B, because `FetchSecret` needs an execution that E3 has assigned. They are ordered in `WB-012-tasks-2.md` 2.2.

**Condition for part B, and for the split of part C: T19 of `WB-012-tasks-2.md` is merged before 11B-T5**, the first dispatch by a server. T19 takes the hash of `result.json` out of `EXECUTION_COMPLETED` (ADR-0033 point 13). From part B on a daemon keeps the worker streams of real dispatches in its spool and does not send them. A daemon of part C on the same data folder could send such a stream, and the server would store the hash for ever. If T19 was not merged before 11B-T5, the split of part C must say why such a spool is refused.

What each open answer holds back in part B:

| Answer | Holds back |
|---|---|
| 11-PM-1 | the start of every 11B task |
| 12-R-1 | only the runs of the new path between a real server and a real daemon with `failpoints`: 11B-06, 11B-08, 11B-12, 11B-14, and the [K] case of 12A-14. The code and every other test do not wait. Until the answer these are reported NOT RUN |
| 11-PM-2 | nothing here. The daemon goes on refusing `credentialInjection = env` |
| the gate | 11B-13 |

If the reply on 11-PM-1 is (b) or (c), stop and come back to the architect: section 3 changes.

**Part B applies two events of a node and no more: `TASK_ACCEPTED` and `TASK_REJECTED`.** Everything else a daemon or a worker sends about a dispatched execution is handled as today: it becomes a placeholder `not_dispatched` on the daemon stream, or `Rejected (stream_owner)` for a worker stream. Three results of this, which every tester must know:
- A placeholder counts towards the 1,000 per hour of `node.quarantine_flood`. A test of part B lets one execution run at most, so it stays far below. No test raises the limit.
- A run that was accepted does not end in part B. Its end comes with part C.
- The events are acknowledged and their content is gone. That is harmless in a test database only. So part B alone never goes to a place where a real run could start; the switches of 12A-13 and 12A-15 hold it there.

## 2. Task 11A-T5 (Wave 2): a cursor that the server accepts again

- Owner: backend (server). Tier: standard. securityReview: no.
- Files: `crates/wb-server/src/api/runs.rs`, `api/runs_tests.rs`.
- Today `decode_cursor` refuses more than 64 streams, and `encode_cursor` writes any number. A run with more streams gives the client a cursor that ends in 400.
- Do:
  - The cursor becomes base64url, without padding, of entries of 24 bytes: 16 bytes stream id, 8 bytes sequence, big endian, ordered by stream id. A stream then costs 32 characters.
  - `MAX_CURSOR_STREAMS` becomes 1,500 (48,000 characters; the `http` crate refuses a URI above 65,534). The same constant is checked in both functions. More streams on the way out is an internal error with a log line, never a list that ends early without a word.
  - A length that is not a multiple of 24, a repeated or unordered stream, a sequence above `i64::MAX`, and a cursor of the old JSON form are 400, as every bad cursor.
  - `ponytail:` comment: a reverse proxy with an 8 KB limit of the request line stops at about 240 streams; a stored cursor is the way out if a run ever gets there.
- No contract change: the cursor is opaque (`docs/p0/02` §6), and no release has given one out. `docs/p0/06` §12 fixes its content, a table of stream and highest sequence, and not its form; the content stays.
- Unit tests: 65 streams read to the end page by page, every event exactly once; 1,500 pass and 1,501 fail in both directions; each bad form, with padding and with the letters `+` and `/` among them. One test sends a cursor of 1,500 streams (48,000 characters) through the real HTTP listener, because a limit of the server library would not show in a unit test.
- An empty cursor needs no rule of its own: `?cursor=` is 400 for every list already (`PageQuery`), and text that is not empty never decodes to 0 entries. The first page is a request without `cursor`.
- **Tests to rewrite, never weaken:** the existing cursor tests in `runs_tests.rs` that build the JSON form build the new one, and one keeps the JSON form and expects 400.
- Covers: no criterion. It closes a debt that `WB-011-tasks.md` section 7 sets before the first dispatch.

## 3. Contracts of part B (Wave 3)

### 3.1 Changes

Entry 10 (b) of `docs/p0/contracts/change-procedure.md`, recorded with (a) and built only in Wave 3.

| Contract | Change |
|---|---|
| C5 | `AgentExecutionDto.waitingReason`, optional: `{ "code": string, "field"?: string }`. It is there only while the state is `Queued` |
| Migration; the solution-architect gives the number at the merge (`WB-012-tasks-2.md` 2.2, because evidence needs one too) | `agent_execution.waiting_reason jsonb NULL`, in the lease group (writer `dispatcher`) |

No proto change: `Command`, `CommandReceipt`, `Heartbeat.running` and `Hello.running` exist. No new route, permission or event type. New names for the EM: `waitingReason` and its codes (3.3), the audit action `run.dispatch_denied` (3.5), and the test switch `WB_TEST_DISPATCH` (3.7). `WB_KILL_GRACE_MS` (3.6) is documented already and is read for the first time here.

### 3.2 Who writes what

`docs/p0/07` §4 settles it; no ADR is needed. The rule table of CI-03 gets these rows, reviewed by the architect:

| Store module | Writers called from |
|---|---|
| `executions`, `workflow` (state, tasks, runs), and `workflow::lock_run_submitter` | `wb-workflow` `native/` and `executions/` |
| new `leases` (lease group of `agent_execution`: node, fence, attempt, lease, last rejection, waiting reason) | `crates/wb-server/src/dispatcher/` |
| new `commands`: `insert_command` | `dispatcher/` |
| new `commands`: `update_command_sent`, `_delivered`, `_expired` | `node_gateway/` |

The dispatcher owns the transaction of E3. In it, it calls `wb-workflow::executions` for the change of state and its events, and `leases` and `commands` for its own columns. `executions/` may name the transaction type of `wb-store` (ADR-0035, alternatives; CI-02).

### 3.3 One round of the dispatcher

A task in `wb-server`, started by `serve.rs` after the startup grace of `docs/p0/05` §8. It runs on a notification in the process and at least once per second.

1. **Without a lock:** the oldest executions that are `Queued` with a `Running` task (at most 50), and the nodes that are online, active and of the same organization, with their capabilities.
2. **Filters**, in this order; the first one that leaves no node is the reason. All are pure functions over the rows, in `dispatcher/filter.rs`.

| Code of `waitingReason` | A node passes when | Criterion |
|---|---|---|
| `no_node_online` | online, activated, not disabled (a `pending` node never counts) | 11B-04 |
| `owner_mismatch` | shared, or owned by the submitter | 11B-01 |
| `framework_unavailable` | it reports the adapter as `Healthy` or `Degraded`; for `container`, an image of it | 11B-01 |
| `isolation_unavailable` | it reports the capability of the snapshot; `process` never on a shared node | 11B-01 |
| `rootful_not_accepted` | rootless, or `rootful_accepted_at` is set | 12B-08, 12B-09 |
| `credential_mode_unavailable` | `api-key` on a personal node only with `WB_API_KEY_TO_PERSONAL_NODES` | `docs/p0/08` §4 |
| `consent_missing` | clone source on a shared node, or `consent/projects` holds the project (11-T-4: an id of another organization is ignored) | 12B-10, 12B-11 |
| `subagents_unavailable` | not needed, or reported | 11B-10 |
| `above_installation_maximum` with `field` | personal, or the frozen limits are inside `policy::installation_maximum()` | 12B-24, 12B-25b |
| `no_capacity` | fewer executions than `max_workers` | `docs/p0/05` E3 |
| `rejected_recently` | not the node of the last rejection; when it is the only one, only after `retry.infrastructure.backoff.initial_ms` | 11B-07 |

   A last rejection with `consent_missing` gives the code `consent_missing` and `field` `node_rejected`; the text of the web says what else it can mean (12B-12). The codes are a closed list in the server, a string in C5. They hold no name of a node or a user.
3. **In one transaction per execution, also when no node fits:** lock run, task, execution (`docs/p0/05` §10); check `transition(Dispatch)`; check the submitter (3.5) and the other narrowing conditions of E3. If one fails, the execution ends here, whatever step 2 found. Only then, with a candidate: check the chosen node again under its row; then fence + 1, attempt + 1, lease = `now()` + lease, `waiting_reason` empty, the command `pending`, the state and `TASK_DISPATCHED`. The order of filters 2 and the locks: the candidate is chosen first and checked again under the lock; if it no longer fits, the round goes on with the next one.
4. **No candidate:** in the same transaction, after the checks of step 3, `waiting_reason` is written only when it differs from the stored one. No event. So an execution that waits for a node ends when its submitter loses the right, and does not start again when the right comes back.

`process` in `freeze`: `FreezeInput` gets `personal_process_node: bool`, read in the transaction of Validating: the submitter owns an active personal node with the capability `isolation/process` and the project in `consent/projects`. `freeze` chooses `process` only if this is true **and** the organization's policy permits it. When the organization has set no policy the answer is open (section 6, question 1); until it is given, `process` is not chosen. Credential modes stay as built. A test of 11B-01 therefore sets the policy, and `WB_API_KEY_TO_PERSONAL_NODES`, because `api-key` otherwise never goes to a personal node.

### 3.4 Outbox, receipts, leases

In `node_gateway/outbox.rs`, one per session:
- It reads `pending`, and `sent` without receipt at the start of a session. `pending` becomes `sent` by the conditional `UPDATE` of `docs/p0/07` §3.6, with a new deadline and a new lease (through `dispatcher`), committed **before** the message goes out. No row changed: nothing is sent.
- A command that is `sent` keeps its deadline when it is sent again.
- `CommandReceipt` sets `delivered_at` for a command of this node; for another id it is a violation, as today for every receipt. The result event sets it too.
- The payload is built from the stored rows and passes `validate()` and `hash_matches()` once more. The failpoint `cp.tamper_snapshot_hash` sits behind that check.
- Lease renewal: the pairs of `Heartbeat.running` renew by the conditional `UPDATE` of `docs/p0/05` §10 (id, node, fence, live state). It is a function of `dispatcher`, called in its own transaction. A pair that renews nothing is ignored in M4; `STOP_WORKER` is M5.
- Sweeper: `pending` with an expired lease gives E5(b) under the lock of the command row, and the command becomes `expired`. A `sent` command is not touched (11B-09). A lease that ends in any other state is M5.
- Re-enrollment sets each `sent` command without receipt of that node to `expired`, in the transaction of `enroll.rs` (11B-05). The state of the execution does not change there.

`ingest.rs`, for the closed list of section 1: the pair (execution, fence) must be a dispatch that was sent to this node. `TASK_ACCEPTED` is stored as an event and renews the lease. `TASK_REJECTED` with the current fence is stored, writes the last rejection and applies E5(a); with an old fence it is stored as `fenced`. Both set `delivered_at`. Anything that does not match stays a placeholder. ADR-0031 (a known id under a new number) must be followed for these two types from the start.

**The seam between T2 and T3.** `dispatcher/` owns these functions; T2 commits them first, with their bodies, before the round of the dispatcher, and T3 starts then. Each takes the open transaction of the caller.

| Function | Called by | Effect |
|---|---|---|
| `renew_lease(tx, node, execution, fence) -> bool` | heartbeat, `TASK_ACCEPTED` | the conditional `UPDATE`; `false` changes nothing |
| `refresh_on_send(tx, node, execution, fence) -> bool` | outbox, `pending` to `sent` | new lease; `false`: do not send |
| `requeue_rejected(tx, node, execution, fence, reason)` | ingest of `TASK_REJECTED` | last rejection, E5(a) |
| `requeue_unsent(tx, execution, fence)` | sweeper | E5(b) |

Ending an execution with `policy.revoked` stays inside the dispatcher; T3 never calls it.

### 3.5 The submitter at E3 (12B-27a)

- The same two functions as in `WB-012-tasks-2.md` 3.3: `lock_run_submitter` and `MaySubmitFn`. There is no second rule.
- Not allowed: E9 (`PolicyRevoked`), T12, and R8 when no other task is open, all in the transaction of E3. Code `policy.revoked`, text `submitter_not_allowed`. One audit record `run.dispatch_denied`, outcome `denied`, target the run, details `{ "code", "cause", "executionId" }`, actor `system`; last in the lock order. No node, no fence, no command.
- An execution of the same run that is `Queued` meets the same check in the same or the next round, so it is never left waiting.
- 12B-27b, "run again" for a suspended task, needs the route `resolve` of M5: NOT RUN (`WB-012-tasks-2.md` section 8, question 4).

### 3.6 Configuration

`WB_KILL_GRACE_MS`, already named in `docs/p0/01` §9.1: default 15,000, minimum 3,000, checked in `config.rs` before any listener (11B-11). It is the `killGraceMs` of the command.

### 3.7 The daemon

- `session.rs` hands a `Command` to a bounded channel (capacity 1 more than `max_workers`) and sends the receipt when the supervisor has written the line in `commands.log`. A full channel ends the session: a server that sends more than the capacity breaks the protocol. The thread of the session never waits.
- Only the word of `DISPATCH_TASK` goes in. Every other command type ends the session, as today, until M5.
- **The switch (12A-13, 12A-14).** In `failpoint.rs`, compiled only with `failpoints`: `WB_TEST_DISPATCH`. Its value is `fake-agent`, or `fake-agent,sha256:<digest>` for one container image. Without it, or in a normal build, the session ends as today. With it, `admit` refuses, beside the check of the adapter, each program that `is_fake_agent` does not accept and each image whose digest is not the named one: `adapter_unavailable`, nothing started, cause in the log.
- **The switch of the server (12A-15).** The same name, value `1`, in the failpoint module of the server. Without it the dispatcher does not start. A normal build has no dispatcher start at all until the gate.
- `Welcome.server_time` gives an offset, kept in memory for the session; `now` of `admit` uses it (11B-12). An offset does not touch any other clock.
- `Heartbeat.running` and `Hello.running` hold the open attempts of the journal.
- Compaction at the start (11B-15), by the rule of `docs/p0/04` §8.1: written to a new file, `fsync`, rename, `fsync` of the folder. A line without a known acknowledgement stays.

## 4. Tasks of part B

| Step | Task | Owner | After |
|---|---|---|---|
| 1 | 11B-T0 field and migration | backend | nothing: 11-PM-1 is answered (2026-12-28), and Wave 2 tasks T8 and T9 are merged |
| 2 | 11B-T1 store modules and CI-03 rows | backend | T0 |
| 3 | 11B-T2 dispatcher and `freeze` | backend (server) | T1 |
| 3 | 11B-T3 outbox, receipts, leases, two events | backend (server, second engineer) | T1, and the four functions of 3.4 from T2 |
| 2 | 11B-T4 daemon | backend (daemon) | nothing of the server; the fake plane of `n_common` is enough |
| 2 | 11B-T5 tests | qa | harness at once; no run with a dispatch before T19 of `WB-012-tasks-2.md` is merged; green after T2 to T4 |

### 11B-T0. Field and migration
- Tier: standard. securityReview: no. Files: `crates/wb-server/src/api/dto.rs`, `openapi.json`, `apps/web/src/api/schema.d.ts`, the new migration, `freeze.json` (architect).
- Owning sections, changed by the architect in the same commit, because the text is only true when the wave starts: `docs/p0/07` §3.5 (the new column); the list of audit actions in `docs/p0/08` (`run.dispatch_denied`); the E3 row of `docs/p0/05` and its copy in `docs/p0/08` §2, which ask today for an active user with a membership and must ask for `run.submit` (12B-27).
- Covers: storage of 11B-03.

### 11B-T1. Store
- Tier: critical. securityReview: yes (writers, grants). Files: new `crates/wb-store/src/{leases,commands}.rs`, `lib.rs`, `nodes.rs` (readers only), `events.rs`, `crates/wb-acceptance/tests/ci03_writers.rs`.
- Unit tests: each conditional `UPDATE` with the wrong node, the wrong fence and the wrong state changes no row.

### 11B-T2. Dispatcher
- Tier: critical. securityReview: yes, before the build (3.3, 3.5) and the diff. Files: new `crates/wb-server/src/dispatcher/{mod,filter}.rs`, `api/{serve,state}.rs`, `config.rs`, `policy/freeze.rs`; `crates/wb-workflow/src/{freeze.rs,native/mod.rs,executions/mod.rs}`; the failpoint module of the store.
- Unit tests: every filter with one row that passes and one that fails; the order of the reasons; two rounds at once give one dispatch; the submitter cases with a held lock.
- Covers: 11B-01 to 11B-04, 11B-07, 11B-10, 11B-11, 12A-15, 12B-08 to 12B-11, 12B-21b, 12B-24, 12B-25b, 12B-27a.

### 11B-T3. Outbox and receipts
- Tier: critical. securityReview: yes, the diff (what a node may confirm). Files: `crates/wb-server/src/node_gateway/{session,ingest,enroll,sweeper,mod}.rs`, new `node_gateway/outbox.rs`.
- Unit tests: a receipt for the command of another node; an old fence; the race of 11B-09 with the failpoint `cp.outbox_vs_sweeper_race`; a stop between commit and send.
- Covers: 11B-05, 11B-08, 11B-09, 12B-12, server half of 11B-06.

### 11B-T4. Daemon
- Tier: critical. securityReview: yes, before the build (3.7: first place where the word of the server starts work) and the diff. Files: `crates/wb-daemon/src/{session,failpoint}.rs`, `supervisor/{mod,admit,journal}.rs`, `scripts/switch-texts.sh`.
- Unit tests: without the switch the session ends; each other command type ends it; a full channel; the offset in both directions; a crash at each step of the compaction.
- Covers: 11B-12, 11B-14, 11B-15, 11B-16 (texts of this part), 12A-13, 12A-14, daemon half of 11B-06.

### 11B-T5. Tests
- Owner qa. Tier: critical. securityReview: no. Files: new `crates/wb-acceptance/tests/{r_dispatch,n_dispatch}.rs`, `d_supervisor.rs`, `d_container.rs`, `n_common/mod.rs`, `ci11` test.
- Do: with the fake node client: 11B-01 to 11B-05, 11B-07, 11B-09, 11B-10, 12A-15, 12B-08 to 12B-12, 12B-21b, 12B-24, 12B-25b, 12B-27a. With the fake plane: 12A-13, 12A-14, 11B-15. With both real programs, after 12-R-1: 11B-06, 11B-08, 11B-12, 11B-14.
- 12B-24: submit refuses every request above the maximum (12B-23), so the test seeds the execution and its snapshot as rows. The exemption of a personal node in 3.3 follows the word "shared" of 12B-24 and cannot be reached through the API; `WB-012-tasks-2.md` section 8, S-2, asks whether it is wanted.
- 12B-27a: roles are a union over the chain, as at Validating (`WB-012-tasks-2.md` 3.3). An installation admin without a membership is refused.
- Each test for "no node is chosen" has its control in the same test, and waits for at least two rounds of the dispatcher before it says "nothing was sent".

## 5. Risks and gates

| Risk | Verifies |
|---|---|
| Two workers for one pair (execution, fence): resend, restart, compaction | security-reviewer and code-reviewer, T3 and T4; 11B-14, 11B-15 |
| A command leaves before its commit | code-reviewer, T3; 11B-09 |
| A node confirms or rejects the execution of another node | security-reviewer, T3 |
| Dispatch to a node of a stranger, or without consent | security-reviewer, T2; the daemon checks again (12A-01 to 12A-04) |
| Part B alone reaches a place with real work | the switches; CI-11; security-reviewer, T4 |
| Deadlock with the ingest | code-reviewer: lock order of `docs/p0/05` §10 |

The security-reviewer reads before the build: 3.3 and 3.5 (T2), 3.7 (T4), ADR-0031 (T3).

Gates: as in `WB-012-tasks-2.md` section 6. T0 also: `scripts/check-web.sh` for the generated types, and `scripts/stack-check.sh` with an upgrade from the state of Wave 2.

Not proven by design in part B: a normal build (11B-13, at the gate), the end of a run (part C), a lease that ends while a worker lives (M5).

## 6. Questions for the EM or the advisor

1. **May an organization without a policy use `process`?** `docs/p0/08` §4 names the ceiling and no default. Recommended: no, fail closed; an organization sets it. In M4 no route sets a policy (11-PM-9 (a)), so tests set the column, and a user of M4 gets `container` only. If that is not wanted, it is a change of behaviour that the PM should see.
2. **Names:** `waitingReason` and its codes, `run.dispatch_denied`, `WB_TEST_DISPATCH`.
3. **`maxRetries`, the sum over the classes:** not in this wave. No code of M4 retries. The ticket of M5 that builds retries decides.
4. **The credential mode of a `process` run in 11B-01.** `freeze` never chooses `cli-login` (10-PM-6: off), so every run is `api-key`, and that goes to a personal node only with `WB_API_KEY_TO_PERSONAL_NODES`. Recommended: the test of 11B-01 sets this switch. Then without the switch no run reaches a personal node in M4, which is what the PM's answers on 10-PM-6 and 11-PM-2 lead to; the EM should tell the PM.
5. **11-PM-1 (c).** The spec does not list which criteria (c) removes. If the PM answers (c), the EM needs that list from the product-analyst before any task here starts.
6. The table of parts in `WB-011.md` says "nothing" under "Needs from the PM" for B, C and E; see `WB-012-tasks-2.md` section 8, question 5.

## 11D-T0, result

Written by the solution-architect on 2026-12-27, from main at `4197472`. By reading only: nothing was built or run, and the tests of `egress.rs` were read by name. The security-reviewer read this section on 2026-12-27 and accepts it with the notes at its end; where a note differs from the text above it, the note governs. "Relay" means the credential relay of ADR-0016. It does not exist. `crates/wb-worker/src/relay.rs` is another thing: it passes bytes from the loopback to the proxy socket and decides nothing.

**Answer in short.** No criterion has to be weakened. The relay fits beside the proxy, not inside its request path: the proxy forwards what an agent asks for, and the relay sends one of a few fixed requests to one fixed host. It can share the counting, reporting, places and stop of `egress.rs`. It cannot share `parse`, `plain`, `permitted` or the ClientHello check.

### Shared rules

| Rule of the proxy | Does it fit the relay? |
|---|---|
| Allowlist (`permitted`) | No. The origin is fixed (ADR-0016 rule 1), and the relay must work although rule 8 takes that host from `CONNECT` |
| ClientHello check (12E-01 to 12E-06, 12E-22) | Does not apply. The agent speaks plain HTTP to the relay, and the daemon makes the TLS itself. A ClientHello sent to the relay is an unreadable head: 400. The check stays unchanged for `CONNECT` |
| 64 places, head of 16 KiB, 10 s for head, name and connection | Fits. `docs/p0/08` §8 says 64 for each execution, so both listeners share the places (C4) |
| Address rules (`may_connect`) | Fits a normal build. It refuses loopback always, and the fake upstream of the tests is on loopback (C9) |
| Denial records | Fits in form (host and port). Whether a refusal of the relay counts is not written anywhere (C3) |

### By criterion

"Architect" under "Decides" means: settled in the split of part D, and the EM or the advisor approves it with that split. No criterion changes by it.

| Criterion | Fits the proxy as built? | What it forces | Decides |
|---|---|---|---|
| 11D-11 | No. `parse` takes only the absolute form, and refuses a `Host` that differs | A request reader of its own, for both forms, that ignores `Host` and the host of the target. `lines` and `token` can be reused | architect |
| 11D-12 | No. `parse` forwards every header but seven | An allowlist of headers. Any authentication header without the exact placeholder is refused; other unknown headers are dropped. A request with no authentication header: C6 | EM |
| 11D-13 | Nothing exists for paths | An exact list of method and path; every `%`, `..` and `//` is refused. The query and `HEAD /api/hello`: C6 | EM |
| 11D-14 | No. `plain` copies the answer without reading it | The head of the answer is read; every 3xx becomes an error for the agent, without `Location` | architect |
| 11D-15 | In part. `parse` refuses each `Transfer-Encoding`, and a repeated `Host` or `Content-Length`; other repeated headers pass | Every repeated header is refused. The criterion is stricter than ADR-0016 ("unusual" repeats) and governs. No second try after the first byte is sent | architect; the PM if only "unusual" repeats were refused |
| 11D-16 | Nothing exists | 256 random bits for each execution, compared in constant time. No code of the daemon does either today. What it has may be enough: the random source of the `rustls` provider, and a comparison of two `sha2` hashes; checked in the split of part D | architect |
| 11D-17, log | In part. `Report::Allowed` and `Refused` hold host and port only | A report with method, listed path, status and bytes. A refused request logs the number of the rule and never its path, because the agent chooses that text | architect |
| 11D-17, `CONNECT` | **Conflict.** `permitted` lets the provider pass when it is in `network.allow`, which it is by default | C1 | architect |
| 11D-18 | Yes; nothing in `egress.rs` | Two places in the memory of the daemon hold the key: the relay, until `stop()`, and the redactor of the execution (C7), until the evidence is copied and the last event is written. Both are overwritten then. The worker needs the address of the relay and the placeholder: C5 | architect |
| 11D-19 | Nothing in `egress.rs`, but **a gap in the supervisor** | C7 | EM, and the PM for one reading |
| 11D-23, 11D-24 | No TLS client exists here | `relay_tls.rs` of ADR-0034. `plain` cannot carry TLS: it uses one TCP stream from two threads. See C8 and C9 | architect |
| 11D-28 | Nothing in `egress.rs` | The roots are read in admission, before `FetchSecret`. The test uses the file of the seam without a certificate in it, then with one; no switch is added | architect |
| 11D-29 | Yes. `egress.rs` reads no variable, and `TcpStream` follows no proxy | Only the rule of ADR-0034 point 3: no key log and no reading of variables | nobody |

### Conflicts and gaps

- **C1. Rule 8 needs a refusal, not a shorter list.** An entry such as `*.anthropic.com` also lets the provider host pass, so removing the exact entry is not enough. `permitted` gets one refused host, checked after the name is in lower case and before the allowlist, for `CONNECT` and for plain HTTP, on every port. `Egress::start` in `supervisor/network.rs` and its caller `proxy()` in `attempt.rs` hand it over, only when the run uses the relay. The host comes from the fixed table of C6, never from the test seam: if it followed the replaced origin, a test could dial the real provider. Decides: architect.
- **C2. No `NO_PROXY`.** `crates/wb-worker/src/process.rs` sets `HTTP_PROXY` and `HTTPS_PROXY`. A client that follows them sends its request for the relay to the egress proxy, which refuses and counts it. With the relay the worker also sets `NO_PROXY=127.0.0.1`. This opens nothing: the loopback of the sandbox is its own. Decides: architect.
- **C3. Do refusals of the relay count towards `maxPolicyDenials`?** No criterion says so. Recommended: yes, with provider host and port 443 in the existing event, so no contract changes. One counter for both, because the attempt reads only `Proxy::count()`. Decides: EM.
  Risk: with rule 8, the CLI's own calls to `api.anthropic.com` (list of connectors, seen in SP-02 without `--bare`) are refused and counted too, and the default limit is 20. Whether they occur with `--bare` is **not verified**; part G measures it. An exception from counting would change `docs/p0/08` §8 and is not proposed.
- **C4. One object, two listeners.** Recommended: the second listener uses the same `Shared`, so count, window of 10 s, places and `stop()` stay one. Then `Place::take` must change: it reads and then adds, which is safe only because one thread accepts. With two threads it must be one atomic step, or more than 64 pass. The other way, a second object, makes 128 places and two counters, and changes `docs/p0/08` §8. Decides: architect.
- **C5. The worker does not learn the relay.** `IpcStart` has no field for its address or the placeholder, and the adapter reads `ANTHROPIC_BASE_URL` and `ANTHROPIC_API_KEY` from the environment of the worker. Recommended: two additive fields of C1 (last used number 16), with an entry in `change-procedure.md`. Decides: architect; the EM tells the PM.
- **C6. "The adapter declares" has no place.** ADR-0016 lets the adapter declare origin, headers and paths. `wb-domain/src/adapter.rs` has no such field, and the adapter code runs in the sandbox, so it must not tell the daemon where the key goes. Recommended: a fixed table in the daemon for each framework. Its host must equal the one in `wb-server/src/policy/freeze.rs` (`provider_of`), and a test compares them. SP-02 saw two requests of the real CLI, and the table must answer for both. Decides: EM.
  - `POST /v1/messages?beta=true`: allow no query or exactly `beta=true`; refuse every other.
  - `HEAD /api/hello`: on the list, but it never gets the real key. SP-02 does not say whether it carries the placeholder, so only this request may come without one. Every other request without an authentication header is refused.
  - Paths after a first success (for example `count_tokens`) were not seen. They stay refused until part G.
- **C7. The redactor is made once, when the daemon starts.** `Supervisor::start` fills it from the test feed. A key from `FetchSecret` comes later, so today nothing would redact it by value. Each execution needs its own redactor, made after the fetch and before the proxy starts, for the four uses of `shared.redactor` in `attempt.rs`: stderr, proxy, events, evidence. Decides: architect.
  Also: `Check::redacted` in `frames.rs` redacts each event by itself, so it does not find a key split across two events. SEC-46 (`docs/p0/08` §15) asks that a secret split over two text deltas is redacted at the daemon. The accepted test `t10b10_` splits a value over two writes of the log, not over two events, so it does not cover this. A test that only looks for the key in one piece would pass without any redaction. Recommended: the test joins the text of the deltas, and the code must find the key there; part D first checks which stored event or file carries text of deltas at all. The weaker reading narrows an approved criterion and is the PM's.
- **C8. The source test of ADR-0034 point 5 would fail on main.** It forbids `ClientConfig::builder` outside `enroll.rs` and `relay_tls.rs`. T7 added a test helper in `egress/hello.rs` that uses `ClientConfig::builder_with_provider`. Recommended: move that helper to a file below `crates/wb-daemon/tests/`, which the unit tests include with `#[path]`; do not make the source test skip `#[cfg(test)]` code. ADR-0034 is still "proposed". Decides: architect, with the security-reviewer.
- **C9. The tests need TLS on loopback.** The address of the seam skips the name resolution and `may_connect`, in `failpoints` builds only, and never the certificate check. A normal build keeps `may_connect`, always without `allowPrivateRanges`. The fake upstream speaks TLS with a CA of its own (`docs/p0/10` §7.2). The tests also take the expired certificate, which ADR-0034 names and 11D-23 does not. Decides: architect.
- **C10. Not verified, for part G:** whether the CLI sends `Content-Length` (a chunked request is refused), and whether the provider takes TLS 1.3 with HTTP/1.1.

### For the EM

1. To decide with the advisor: C3 (refusals count), C6 (table, query, `HEAD /api/hello`), C7 (the test joins the deltas).
2. For the PM: nothing, unless a weaker reading of 11D-15 or 11D-19 is wanted.
3. Part D changes at least these files outside the relay: `egress.rs`, `egress/hello.rs` (test helper), `failpoint.rs`, `supervisor/{network,attempt,admit,frames,mod}.rs`, `wb-worker/src/{ipc,process,run}.rs`, `worker_ipc.proto`. The split of part D gives each one owner.

### The security-reviewer reads

- Now: this section with ADR-0016 points 2 to 4 and ADR-0034; above all C1, C3, C6, C7 and C8.
- In the diff of part D:
  - `permitted`: the refused host wins over exact and wildcard entries, in any case of letters, for `CONNECT` and plain HTTP;
  - the request reader: no raw byte is passed on, and each header is on the list;
  - the comparison of the placeholder and where the random bits come from;
  - the real header is added after all checks, once, and only on the TLS stream that passed the check;
  - no log line or event holds a text of the agent's request;
  - `Place::take` with two listeners, and `stop()`: both listeners closed, the upstream connection closed, the key of the relay overwritten; and the redactor of the execution dropped and overwritten at its end;
  - the order: roots, `FetchSecret`, redactor, relay, worker;
  - 12E-01 to 12E-06 and 12E-22 stay green without a change of their tests.

### Notes of the security read (for the split of part D)

Read on 2026-12-27. None of these is done yet; the split of part D gives each one a task.

- **C8, source test.** Moving the helper opens a way around the test. So the test also refuses `#[path` and `include!` in `src/`, except the one line that includes the helper, under `#[cfg(test)]`. It forbids the word `ClientConfig`, not only `ClientConfig::builder`, outside `enroll.rs` and `relay_tls.rs`. ADR-0034 point 5 changes with it.
- **C1, what stays open.** With `*.anthropic.com` in `network.allow`, other hosts of the provider still pass `CONNECT`. Either the whole domain of the provider is refused, or `docs/p0/08` §16 states this. The comparison removes one dot at the end first, as `same_host` does.
- **Missed: a way out through the provider's own tools.** A request body can ask the provider to fetch a URL or to call a remote MCP server, and the relay does not read bodies. `docs/p0/08` §16 must state it. To decide: does `anthropic-beta` get a fixed list of values?
- **C2, the address.** The base URL of the relay is the literal `127.0.0.1`, never `localhost`; else `NO_PROXY=127.0.0.1` does not match it.
- **C3, what counts.** Only a refusal of the agent's request counts. A 3xx of the provider, a failed TLS check and a full place do not. The log lines of the relay have the same limit of 100 in each window.
- **C5, place of the socket.** The socket of the relay stands in `run/` of the workspace, beside `proxy.sock`. Another place would be one more mount and would change 10D-03, which is the PM's.
- **C6, ADR-0016.** The ADR gets an update note for the stricter table (query, every repeated header, the table in the daemon) and for `HEAD /api/hello` without the key.
- **11D-18, copies of the key.** Two places are too few. The answer of `FetchSecret`, the serialised request and the buffers of TLS hold it too. The split names each copy and says which are overwritten and which cannot be.
- **11D-28.** The seam replaces the list, so the test of 11D-28 does not prove it. A unit test covers the fixed list of root files.
- **Also to read in the diff of part D:**
  - one request for each connection, and no byte after `Content-Length` is passed on;
  - the stop is checked again right before the key is written;
  - the key is overwritten on every exit after `FetchSecret`, also after an error.
