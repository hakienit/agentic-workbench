# WB-012 tasks: first wave (contracts, part A, part B-1)

Spec: `WB-012.md`, approved by advisor decision 11 (`docs/p0/00-gaps.md`). The second file of this wave is `WB-011-tasks.md` (part A of WB-011). This file holds the order of **both** files and the one contract change they share. Written 2026-12-26 from the code at commit b091b1b; nothing was built or run for it.

## 1. Scope

In this wave: the contract change, WB-012 part A without the criteria moved out below, part B-1, WB-011 part A.

| Moved out | Why | Goes to |
|---|---|---|
| 12A-11 (`process` with `credentialInjection = env`) | Tag [11-PM-2]: the answer 11-PM-2 (b) changes it. The guard of T1 lets only `relay` pass, in both profiles, because that is the closed default. The criterion is not claimed, and no test carries its id. If the answer is (b), T1's guard gets an exception for `process` | after the answer 11-PM-2 |
| 12A-13, 12A-14, 12A-15 (switch for test dispatch) | The spec accepts them with WB-011 part B. The daemon has no receipt path for `DISPATCH_TASK` and the server has no dispatcher, so there is nothing to guard. An unused function fails `clippy -D warnings`. Today's behaviour of a daemon that gets `DISPATCH_TASK` (the session ends) is already pinned by a unit test in `crates/wb-daemon/src/session.rs` and stays | WB-011 part B, in the same task as the receipt path and the dispatcher |
| 12E-12, 12E-13 (the daemon fills `ignoredEntries`) | Part E. Only the field (12E-14) is in the contract change | part E |

The advisor accepted these moves (decision 12). Two rules follow:
- **This wave is accepted by the list of criteria in section 5, never as "part A".** Part A of WB-012 stays open until 12A-11 and 12A-13 to 12A-15 are accepted.
- **The switch for the fake agent (12A-13 to 12A-15) lands before, or together with, the first run of the new dispatch path with `failpoints`.** No such run may happen without it.

## 2. Order of the wave

| Step | Task | Owner | After | In parallel with |
|---|---|---|---|---|
| 0 | T-docs: texts of the owning sections, entry 9 (written 2026-12-26) | architect | decision 12 | nothing |
| 1 | **T0** contract change | backend-engineer | T-docs | nothing: it runs alone |
| 1a | T0-q conversion tests, baseline | qa-engineer | T0 | T0-w |
| 1b | T0-w `schema.d.ts` | frontend-engineer | T0 | T0-q |
| 1c | hashes C1, C2, C3, C5 in `freeze.json` | architect | T0-q | |
| 2 | **T1-q** harness: `relay`, kind, owner, submitter | qa-engineer | 1c | T2, 11A-T2 |
| 3 | **T1** daemon admission and identity | backend-engineer (daemon lane) | T1-q | server lane |
| 4 | **T3** clean stop deletes `home/`, `tmp/`, `out/` | backend-engineer (daemon lane) | T1 (both change `supervisor/mod.rs`) | server lane |
| 2 | **T2** server: `recheck`, rootful acceptance | backend-engineer (server lane) | 1c | daemon lane, 11A-T2 |
| 2a | second regeneration of `schema.d.ts`, second C5 hash | frontend-engineer, architect | T2 | |
| 3 | WB-011 11A-T1, then 11A-T3 | backend-engineer (server lane) | 2a | daemon lane |
| 2 | WB-011 11A-T2 (pure policy code) | backend-engineer | 1c, and ADR-0035 read by the security-reviewer | both lanes |
| 2 to 5 | T4 (tests of WB-012), 11A-T4 (tests of WB-011) | qa-engineer | 1c; written from the contracts, green when the product task lands | one after the other where they share a file (section 7) |
| 4 | T5 key lists of the Linux jobs | devops-engineer | names of the tests of T4 | |
| 5 | security-reviewer and code-reviewer, then the gates of section 6 | | all | |

T0, T0-q, T0-w and the hashes are one commit: between them `freeze`, the qa tests of `wb-domain` and `wb-proto`, and `check-api-types` are red. No other task starts on that state.

Two product lanes with disjoint files:
- **Daemon lane:** T1, T3. Only `crates/wb-daemon/src/`, and for T3 `crates/wb-fake-agent/src/main.rs`.
- **Server lane, one task at a time:** T2, 11A-T1, 11A-T3. They share the route table, its document and hash, `api/dto.rs` or `api/mounts.rs`, and `wb-store`. Only 11A-T2 runs beside them.

## 3. Contracts

### 3.1 The contract change (T0; entry 9 of `docs/p0/contracts/change-procedure.md`)

| Contract | Change | For |
|---|---|---|
| C1 `gateway.proto` | `EnrollResponse`: `string node_kind = 6` (`personal` or `shared`), `optional string owner_user_id = 7` (set only for `personal`) | 12A-07 |
| C1 `event.proto` | `WorkerStartedPayload`: `optional uint64 ignored_entries = 4`. The comment of `EventsDiscardedPayload.reason` names `damaged` | 12E-14, ADR-0032 |
| C2 `error.rs` | `RetryClass::Validation` (`validation`); `ErrorCode`: `validation.definition`, `validation.policy_ceiling`, `validation.credential_mode`; class `validation`, not retryable. The two unit tests that count 30 codes and refuse every `validation.` word change with it | WB-011 11A-11 |
| C3 `event.rs` | `DiscardReason::Damaged` (`damaged`); `WorkerStartedPayload.ignored_entries: Option<u64>` | 12E-14, ADR-0032 |
| C5 | Schemas and status of `WB-011-tasks.md` 2.1. The texts of `openapi.rs` about a reused `Idempotency-Key` (the parameter text and the 409 text, both "another body is a 409") are right: **T0 does not delete or change them** | WB-011 11A |

- An old peer that sends no `node_kind` sends an empty string. The daemon treats that as "kind unknown" (3.2).
- `ignored_entries` absent means "not reported", never 0. The daemon sends nothing new in this wave.
- No receiver acts on `damaged` in this wave. The daemon does not send it (WB-011 11C-18, 11C-27).
- `validation.*` codes stand in `workflow_run.failure`, never in an execution (`docs/p0/09` §1). Decision 12 approved the names.

**C5 moves twice in this wave.** The route of 3.4 cannot be declared before it is served: a row of `routes.rs` must be mounted or stand in `planned-routes.txt`, and that list may only shrink (`MAX_PLANNED = 32` in `api/mounts.rs` and in `tests/b_routes.rs`). So the row comes with T2, as a second item of entry 9.

### 3.2 `identity/node.toml` and the answer to `Enroll`

`identity::node_toml` writes these lines, mode 0600 as today:

```
node_id = "<uuid>"
control_plane_url = "<url>"
node_kind = "personal"
owner_user_id = "<uuid>"
```

- `owner_user_id` only for `personal`. `parse_node_toml` accepts exactly: the two old lines (kind unknown), three lines with `shared`, four lines with `personal`. Everything else is refused, as today.
- `enroll`: an empty `node_kind` writes the two old lines. An unknown word, `personal` without a valid owner, or `shared` with an owner is a bad answer: `enroll` fails and stores nothing. The nil UUID is no valid owner, here and in `parse_node_toml`.
- `wb-daemon enroll` prints the kind and, for a personal node, the owner id after success, so that the person sees whose work the node will take. With an unknown kind it prints that the node will refuse all work.
- `renew.rs` copies `node.toml` unchanged. No change there.
- A daemon of an older version cannot read the new file. A downgrade needs a new enrollment; T1 says so in the operator text of its change.

### 3.3 Admission (`supervisor/admit.rs`)

New order: seen, deadline, full, `command_from_proto`, **owner**, **credentialInjection**, isolation, adapter, and the rest as today. The two new checks stand before isolation, so they give the same answer on every system.

| Case | Answer | Log |
|---|---|---|
| Kind unknown (old `node.toml`), any execution | `TASK_REJECTED (consent_missing)` | names `node.toml` and says "enroll the node again" |
| `personal`, `submitterUserId` is not the owner | `consent_missing` | field `submitterUserId` |
| `personal`, `submitterUserId` missing, `null`, empty text, or the nil UUID | `consent_missing` | field `submitterUserId` |
| `shared` | the owner check does not apply | |
| `credentialInjection` is anything but `relay` (`env`, empty, unknown word), both profiles | `adapter_unavailable` | field `credentialInjection`, never the value |

Two traps in the present code:
- An empty `submitterUserId` does not parse as a snapshot, so `command_from_proto` fails first and the answer today is `snapshot_invalid`. The error branch reads the raw JSON of the snapshot for this one field, on a personal node only. C4 does not change.
- An empty or unknown `credentialInjection` is `ConvertError::Unknown("credentialInjection")` today and ends in `Verdict::Ignore`, which records nothing. It becomes a rejection. All other fields of that branch stay `Ignore`. Where the envelope itself does not parse, no event is possible.

### 3.4 Rootful acceptance (T2)

| Item | Value |
|---|---|
| Route | `PUT /api/v1/nodes/{nodeId}/rootful-runtime`, operation `setNodeRootfulRuntime`, body `{ "accepted": true or false }`, answer 204 |
| Permission | `node.enroll_shared` (installation admin, 12-PM-3 (a)). No new permission, no condition |
| Order of checks | not visible: 404. Not permitted: 403 and one `denied` record. Then the body |
| `accepted: true` | needs the stored capability `isolation/container` with `rootless = false`; else 409, nothing stored: `ApiError::node_conflict()`, the answer that `activateNode` gives for a node in the wrong state. Applies to `shared` and `personal` |
| `accepted: false` | always allowed, also when the capability is gone |
| Repeated request | 204, nothing written, no second audit record |
| Audit | `node.rootful_runtime_accepted`, `node.rootful_runtime_revoked`. A 403 is decided before the body is read, so the server does not know yet which of the two was asked: every refusal of this route carries `node.rootful_runtime_accepted` with outcome `denied` |
| Storage | migration `0003_node_rootful_acceptance.sql`: `execution_node.rootful_accepted_at timestamptz`, `rootful_accepted_by uuid REFERENCES app_user (id)`, and a `CHECK` that both are set or both are empty. No grant changes |
| Re-enrollment | `update_node_reenrolled` clears both columns in its one `UPDATE`, with the activation |

- The capability is read and the permission decided again under the lock of the node row (`lock_and_decide`), as `admin::activate` does.
- `NodeDto` gets no new field in this wave: no criterion needs it. The dispatcher (12B-08) reads the column.

## 4. Tasks

**T-docs Texts before the code**
- Owner: architect. Tier: standard. securityReview: true (the rule of the new route and the audit names in `docs/p0/08`). Written on 2026-12-26; the review is open.
- `docs/p0/contracts/change-procedure.md` (entry 9, items (a) and (b)); `docs/p0/02` §6.1 (422) and §6.2 (route, 68 operations); `docs/p0/04` §5, §6 (`node.toml`), §8.2 (owner, `credentialInjection`) and §14.2 (deletion at a stop); `docs/p0/05` R1 (points to the 409 of 02 §6.1) and §12.1 step 2 (R3 and R5 in one transaction); `docs/p0/06` §4 and §13; `docs/p0/07` §3.2 (two columns) and §4 (note on ADR-0035); `docs/p0/08` §2, §6.4 and §12; `docs/p0/09` §1 (three codes).
- The architect corrects the words "chưa dựng" ("not built") in these texts when the wave is accepted.

**T0 Contract change**
- Owner: backend-engineer. Tier: critical. securityReview: true (proto; the owner of a node is an authorisation fact).
- Files: `proto/workbench/node/v1/gateway.proto`, `proto/workbench/node/v1/event.proto`, `crates/wb-domain/src/error.rs`, `crates/wb-domain/src/event.rs`, `crates/wb-proto/src/convert.rs`, `crates/wb-server/src/node_gateway/enroll.rs` (the literal at line 220 only), `crates/wb-daemon/src/supervisor/journal.rs` (the literal at line 537 only, value `None`), `crates/wb-server/src/api/dto.rs`, `api/routes.rs`, `api/openapi.rs`, `crates/wb-server/openapi.json`.
- Do 3.1 with the unit tests inside these files. In `enroll.rs` fill kind and owner from the token row (`token.node_kind`, `token.owner_user_id` only when `personal`), never from the request.
- Run `proto_check` against the **old** baseline first: it must report no breaking change. Keep that output for the review.
- Covers: 12A-07 (product side), 12E-14, the base of 11A.

**T0-q Conversion tests and baseline**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-domain/tests/errors.rs`, `crates/wb-proto/tests/convert.rs`, and the descriptor baseline that `proto_check.rs` reads.
- `errors.rs` holds two copies of the 09 table (class, retry flag) and a count per class: 30 becomes 33 in each, class `validation` counts 3, none retryable. The test that says `validation.*` is not in the catalogue yet turns into: the three names parse, any other `validation.` word does not. In `convert.rs` the literals of `WorkerStartedPayload` need the new field.
- Round trip with and without `ignoredEntries`; `damaged`; an unknown reason is still refused. Then re-bless once and run `proto_check` again without the variable.
- Covers: 12A-07.

**T0-w Generated types of the web client**
- Owner: frontend-engineer. Tier: mechanical. securityReview: false.
- Files: `apps/web/src/api/schema.d.ts`. Regenerate from `openapi.json`, after T0 and again after T2. No screen changes (11-PM-4 (a)).

**T1-q Harness**
- Owner: qa-engineer. Tier: critical. securityReview: false.
- Files: `crates/wb-acceptance/tests/support/feed.rs`, `tests/support/node.rs`, `tests/n_common/mod.rs`, and the existing suites that send a dispatch, where they need it: `d_supervisor.rs`, `d_consent.rs`, `d_sandbox.rs`, `d_container.rs`, `d_ignored.rs`, `s_service.rs`.
- `Dispatch` gets a field for `credentialInjection` with the default `relay` (today `feed.rs` sends `env`). No product code of the daemon or worker reads the field today, so this step is green before T1.
- `Fake::enroll` (behind `FakePlane` in `n_common/mod.rs`) answers with a kind and an owner that a test can choose; default `personal` and one fixed owner id. `Dispatch::new` uses the same id as `submitterUserId`. The tests that enroll at the real server use the id of the user who minted the token.
- A `Dispatch` can also carry a raw snapshot text, for the empty submitter of 12A-03.
- Covers: test side of T1. Without this step T1 turns every feed-based test red.

**T1 Admission and identity**
- Owner: backend-engineer. Tier: critical. securityReview: true (authorisation on the node, credentials).
- Files: `crates/wb-daemon/src/identity.rs`, `src/enroll.rs`, `src/state.rs`, `src/session.rs`, `src/supervisor/admit.rs`, `src/supervisor/mod.rs` (`Setup`, `Shared`, the `Context` in `handle`), `src/supervisor/testing.rs`.
- Do 3.2 and 3.3. Kind and owner travel as one value from the identity to `admit::Context`; the state "unknown" is a value of its own, never `shared`.
- Unit tests in `admit.rs`: each row of 3.3, `relay` in both profiles as control, and the order (owner before isolation). In `identity.rs`: old and new files, and each refused shape, the nil owner too. In `enroll.rs`: a nil owner in the answer stores nothing; the printed kind and owner.
- Covers (product side): 12A-01 to 12A-06, 12A-08, 12A-09, 12A-12.

**T2 Server: `recheck` and the rootful acceptance**
- Owner: backend-engineer. Tier: critical. securityReview: true (authorisation, isolation, credentials of nodes).
- Files: `crates/wb-server/src/node_gateway/enroll.rs`, `node_gateway/admin.rs`, `crates/wb-server/src/api/nodes.rs`, `api/routes.rs`, `api/dto.rs` (the request type), `api/openapi.rs`, `crates/wb-server/openapi.json`, one unit test each in `node_gateway/session.rs` and `src/break_glass.rs` (below), `crates/wb-store/src/nodes.rs`, `crates/wb-store/src/migrate.rs` (its list names each file), `crates/wb-store/migrations/0003_node_rootful_acceptance.sql` (new). `api/mounts.rs` does not change: the node routes are mounted by `nodes::mounts()`.
- `Enroll`: after a re-enrollment call `gw.recheck(node_id)`, also when the time limit passed, because the commit may have been sent (the pattern of `admin::disable`). The task keeps the node id outside `use_token` for that. A first enrollment needs no call.
- Check that `recheck` on the old certificate ends the session and never disables the node or counts as two holders of one certificate (`refuse_verdict` in `node_gateway/session.rs`; read the product code, do not change it).
- **One edit in `node_gateway/session.rs` belongs to T2**, in its unit tests only: `a_session_of_a_node_enrolled_again_is_refused_and_does_not_disable`. `recheck` now ends the old stream before the test sends its heartbeat. Drop only that send (`old.send(heartbeat(None))`). Keep the rest: `certificate_superseded`, the node not disabled, and the new session that stores its heartbeat.
- The unit tests of `migrate.rs` that expect `[1, 2]` expect `[1, 2, 3]`. Look also at the unit test in `crates/wb-server/src/break_glass.rs` that deletes the row of version 2 to get an older schema: with 0003 it must delete version 3 too. That test line is T2's.
- Before writing the migration, list `crates/wb-store/migrations/` again. On 2026-12-26 it held 0001 and 0002, so 0003 is the next free number. If it is taken by then, take the next one and tell the architect, because `docs/p0/07` §3.2 and entry 9 name the file.
- Do 3.4. The refusal order is that of `activate_node`.
- `routes.rs` goes from 67 to 68 rows; `MAX_PLANNED` stays 32.
- Covers (product side): 12B-01 to 12B-05, 12B-20 to 12B-22.

**T3 A clean stop deletes the folders of the agent**
- Owner: backend-engineer. Tier: critical. securityReview: true (data left on disk).
- Files: `crates/wb-daemon/src/supervisor/mod.rs`, `supervisor/attempt.rs`, `supervisor/testing.rs`, `crates/wb-daemon/src/workspace.rs`, `crates/wb-fake-agent/src/main.rs` (the optional item of `hang`, see 12A-10 in T4).
- Today `drop_workspace` calls `Space::delete_run` at a stop, which deletes only `run/`. After a signal nothing else is deleted until the next start; `sweep_last` runs only when the daemon ends by itself. `Workspace::delete_run` must also delete `home/`, `tmp/` and `out/`, after `run/`. The copy of the repository stays, as today, because it can be large.
- **The deletion ends at the earlier of two moments: 30 s after it began (`DELETE_LIMIT`), and 60 s after the stop (`STOP_LIMIT`).** Today `Workspace::delete_run` takes a fresh 30 s from its own start, which after a long evidence copy goes past the stop. So `Space::delete_run` gets the end as a parameter, and `drop_workspace` computes it from the moment in `Shared::stop`. One end covers the four folders of an attempt. The attempts delete side by side.
- **All four folders are tried, `run/` first, also when an earlier one fails.** The first error is returned after the last try, so the log line and the list `dead` work as today.
- **Order: the evidence is copied to `artifacts/` before `out/` goes**, as the comment of `Shared::conclude` says for its case. Check it for every caller of `drop_workspace` (`attempt.rs`, `network.rs`, `conclude`). The copy has its own deadline (`copy_deadline`), which can reach the end of `STOP_LIMIT`; then the deletion has no time left and falls under the next point.
- Reuse `safe_fs::remove`, which follows no link. The files belong to the agent.
- What cannot be deleted in time stays for the next start, with a log line: the name is in the list `dead` already. After a crash, `delete_run_of` clears only `run/` first and the sweep takes the rest; that does not change.
- The unit test `a_stopped_attempt_keeps_its_workspace_until_the_last_pass` states the old rule and is extended.
- Unit tests: all three folders gone at a stop; the evidence copy exists; after an evidence copy that took most of `STOP_LIMIT`, the end given to the deletion is stop + 60 s and not 30 s later; when `run/` cannot be deleted, the other three are gone and the error is reported.
- Covers (product side): 12A-10.

**T4 Acceptance tests**
- Owner: qa-engineer. Tier: critical. securityReview: false.
- Files: `crates/wb-acceptance/tests/d_owner.rs` (new: 12A-01 to 12A-06, 12A-08, 12A-09, 12A-12), `tests/n_rootful.rs` (new: 12B-03 to 12B-05, 12B-20 to 12B-22), `tests/n_enroll.rs` (12B-01, 12B-02), `tests/d_supervisor.rs`, `tests/d_sandbox.rs` and `tests/d_container.rs` (12A-10), `tests/b_routes.rs`, `tests/w_static.rs`, `tests/a_startup.rs`, `tests/ci06_migrations.rs`, `crates/wb-store/tests/migration.rs`.
- Names `t12aNN_`, `t12bNN_`. One parameterised test per criterion.
- 12A-04 writes an old `node.toml` by hand. 12A-06 enrolls at the real server, one personal and one shared node.
- 12B-01: **2 s is a hard assert**, on every runner, because the approved criterion says it. `recheck` is a signal inside the server, so 2 s is wide. The clock starts when the answer of `Enroll` arrives, just after the commit. The test also prints the measured time. The heartbeat interval of the session is far above 2 s, so that no message of the daemon helps. If it fails on a slow runner, that is a finding for the EM; the bound is not loosened. It has a second case: a session that is already open on certificate 2 when `recheck` runs stays open and answers a heartbeat, and the node is not disabled. If the test cannot order the two from outside, this case is a unit test of T2 in `node_gateway/`, and `t12b01` names it.
- 12B-02 waits those 2 s and then sends a heartbeat for X. 12B-21 is split: `t12b21a_` proves here that one commit clears both columns with the activation; the clause "stays out of dispatch" is `t12b21b_`, written with 12B-08 in WB-011 part B. The summary shows 12B-21b as NOT RUN, and 12B-21 is accepted only when both pass. 12B-20 also sends each request twice and counts the records.
- 12A-02 and 12A-08 in a container: `d_owner.rs` proves the refusal and its reason on every system. "No container starts" needs a runtime, so `d_container.rs` gets one ignored test, `t12a02k_`, for both ids: the runtime lists no container of the node after each refusal, and the same dispatch with the right owner and `relay` starts one (control).
- 12A-09 `container` outside the container job: `isolation_unavailable` is enough. It is the first check after the two new ones, so it proves that both passed; the same dispatch with `env` gives `adapter_unavailable` (counter-check), and the unit test of T1 pins the order. The accepted case is proved in `sandbox-container`.
- 12A-10 has a positive control: the markers exist before the stop. The fake agent can reach all three folders: its paths start at `out/`, and `../home/marker` and `../tmp/marker` work (header of `crates/wb-fake-agent/src/main.rs`). But its mode `write` ends at once, and the agent must still run at the stop. So T3 gives the mode `hang` an optional last item: `["hang", file, n, text]` writes `text` to `marker` in the three folders before the first line. The test waits for the three files, then stops the daemon.
- **These edits are T4's and land in the same commit as T2**, or T2 is red:
  - `b_routes.rs` and `w_static.rs`: 67 rows become 68, 35 mounted rows become 36, in both files. The planned number (32) changes only with WB-011.
  - `migration.rs`: every expectation of `[1, 2]`, `[2]` and `[1, 2, 9999]` gains version 3. Read each `[2]` case first: it is about 0002, and 0003 now runs after it.
  - `a_startup.rs`: "knows up to 2" and "needs 2" become 3, the case "one version behind" removes the row of version 3, and `t3a04` lists the file of 0003.
- The 30 to 33 codes of `wb-domain/tests/errors.rs` are T0-q's, in the commit of T0.
- `t12a11` must not exist (section 1).
- Covers: every criterion of this wave.

**T5 Key lists of the Linux jobs, and the upgrade note**
- Owner: devops-engineer. Tier: standard. securityReview: false.
- Files: `scripts/container-check.sh`, `scripts/sandbox-check.sh`, `scripts/check.sh` (acceptance summary: groups 12A, 12B and 11A), `deploy/README.md` (section "Upgrade").
- The upgrade note says, in words for an operator:
  - After this upgrade every node that was enrolled before refuses all work until it is enrolled again, personal and shared. That is meant. The log of the node says so.
  - What to do for each node: create a re-enrollment token for that same node, then run `wb-daemon enroll --force`. This keeps the node id, the spool and the grants; an ordinary token makes a new node. An installation admin then activates a shared node again.
  - Order: upgrade the server first, then the daemon, then enroll. A server of the old version does not send the kind of the node, so an enrollment there changes nothing.
  - An older daemon cannot read the new `node.toml`. To go back to it, enroll again.
  - Migration 0003 is applied, so the old server image does not start again (the text above it already explains this).
  - An acceptance of a rootful runtime is cleared by every new enrollment.
- `container-check.sh` expects exactly 11 ignored tests in `d_container.rs`, and its second count matches only the names `t10d` and `t10i`. This wave adds two, the `container` case of 12A-10 (`t12a10_`) and `t12a02k_`, so there are 13 ignored tests (26 with both runtimes). Both counts and the key list learn the two names. `sandbox-check.sh` lists its keys by prefix; it gets the `process` case.
- The summary prints 12A-11 and 12A-13 to 12A-15 and 12B-21b as NOT RUN, with the reason.

## 5. Criteria

| Criteria | Product | Test | Where it runs |
|---|---|---|---|
| 12A-01 to 12A-06 | T1 | T4 (`d_owner.rs`) | `linux`, `macos` |
| 12A-07 | T0 | T0-q (`proto_check`) | `linux`, `macos` |
| 12A-08, 12A-12 | T1 | T4 | `linux`, `macos`: refused before a profile is needed |
| 12A-09 | T1 | T4; `container` in the unit tests of `admit.rs` and by every test of `d_container.rs` | `linux`, `macos`, `sandbox-container` |
| 12A-10 `process` | T3 | T4 | `sandbox-linux` [L]; also with the isolation switch in `linux` and `macos` |
| 12A-10 `container` | T3 | T4 | `sandbox-container` [K], both runtimes |
| 12B-01 to 12B-05, 12B-20 to 12B-22 | T2 | T4 | `linux`, `macos` |

12B-21 is not accepted in this wave: only its half 12B-21a (the cleared columns) is proved. 12B-21b ("the node stays out of dispatch") needs the dispatcher and comes with 12B-08.

12A-02 and 12A-08 also run in `sandbox-container` [K], for "no container starts" (`t12a02k_`).

12A-08 is **partial** in this wave: its clause "no key is requested" has no test, because the protocol has no key request yet. The test comes with `FetchSecret` in WB-011 part D.

The [L] and [K] cases above use the test feed of WB-010, not the new dispatch path. They do not wait for 12-R-1.

## 6. Risks, reviews, gates

| Risk | Verifies |
|---|---|
| "Kind unknown" is read as `shared` somewhere, and the owner check is skipped | security-reviewer on `identity.rs` and `admit.rs`; 12A-04 |
| Kind or owner comes from the request and not from the token row | security-reviewer on `enroll.rs` |
| `recheck` ends the new session, or disables the node | security-reviewer; 12B-01, 12B-02 |
| The admin right is lost while the request waits for the row lock | code-reviewer: decide again under the lock, as in `admin.rs` |
| `out/` is deleted before the evidence is copied | code-reviewer; the unit test of T3 |
| A deletion follows a link that the agent made | security-reviewer on `workspace.rs` |
| Existing nodes refuse everything after the update until they are enrolled again | T5 (upgrade note) and section 8 (told to the PM). Nothing is dispatched today, so no work is lost |

Gates:
- Each task: `cargo fmt`, `clippy -D warnings`, and the tests of its crates.
- At the end of the wave: `scripts/check.sh` (jobs `linux`, `macos`; it holds CI-01 to CI-08, CI-11, `freeze`, the OpenAPI comparison and the web checks), `scripts/check-extra.sh` (jobs `msrv`, `deny`, `release`, `workflow-lint`), `scripts/stack-check.sh` (job `compose`: migration 0003 in the image), `scripts/sandbox-check.sh` (job `sandbox-linux`), `scripts/container-check.sh` (job `sandbox-container`), and the jobs `service-linux` and `service-macos`, because `node.toml` changes.
- Planned red window: `freeze` from T0 until the hashes are copied, and again after T2. The architect copies only what the test prints.

**Not proven by design:** the real dispatch path; the refusal of `env` for `process` as a criterion (12A-11); that a dispatcher respects the flag (12B-08, 12B-09); arm64; an ordinary Linux machine (12F-01); any worker on macOS; a stop by a power cut.

## 7. Files that the two test tasks share

`b_routes.rs`, `w_static.rs` and `ci03_writers.rs` have one editor at a time: T4, then 11A-T4. The suites that T1-q and T4 both change (`d_supervisor.rs`, `d_sandbox.rs`, `d_container.rs`) go T1-q first. New test files are separate per ticket. The rule table of `ci03_writers.rs` changes only in 11A-T4, with the architect's review.

## 8. Decided, and told to the PM afterwards

Decided by the advisor (decision 12, 2026-12-26). The EM tells the PM:

1. **Every enrolled node must be enrolled again after the upgrade** (12A-04), personal and shared. Until then it refuses all work. The note for operators is in T5.
2. **Three new names for the end of a run:** `validation.definition`, `validation.policy_ceiling`, `validation.credential_mode`.
3. **One new HTTP code, `input.unprocessable` (422).** Reason: criteria 11A-05, 11D-03 and 11D-25 ask for 422, and the catalogue of `docs/p0/02` §6.1 has no code for that status. `input.invalid` is bound to 400 there, and a client of the frozen contract may rely on that.
4. **12A-13 to 12A-15 and 12A-11 are not in this wave** (section 1).
5. **A reused `Idempotency-Key` with another body answers 409** `conflict.duplicate`, field `Idempotency-Key`, and makes no second run, as `docs/p0/02` §6.1 says. Criterion 11A-07 was corrected; `docs/p0/02` stays as it is.
6. **R3 and R5 run in one transaction** (`WB-011-tasks.md` 2.6).

Security review of 2026-12-26: T0, T0-q, T0-w, T1-q, T1, T2 and T3 may start. Its findings are written into T1, T2 (test in T4), T3, `WB-011-tasks.md` 2.4 and 2.6, and ADR-0035. The security-reviewer then accepted the new text of 2.4, so 11A-T2 may start, and accepted that numeric limits have no organization ceiling when none is set, with the condition in section 9. The ADR stays "proposed".

## 9. Later

**Condition before the first dispatch to a shared node** (security review, 2026-12-26, medium). A maximum for `memoryMb` and `wallClockSeconds` must exist, for the installation or for the node. A request above it is refused, not cut. Reason: `docs/p0/08` §3 sets no ceiling for numbers when the organization sets none, and the daemon caps the CPU cores and the number of processes but not memory and time, so one agent could starve the others on the node.

Decided (advisor decision 13): the maximum is for the installation. It is the fixed baseline of `docs/p0/08` §3 (4096 MB, 3600 s), and no route changes it in M4. The user learns of the refusal at submit. The runs of this wave are frozen before the maximum exists, so the dispatcher checks it as well. Criteria: 12B-23 to 12B-25 in `WB-012.md`.

**Also before the first dispatch:** the submitter is checked again at Validating (12B-26) and at E3 (12B-27); the event cursor with more than 64 streams and the open point on `maxRetries` (both in `WB-011-tasks.md` section 7).

| Part | Waits for |
|---|---|
| 12A-13 to 12A-15; 12B-08 to 12B-12; 12B-21b | WB-011 part B; runs need 12-R-1 |
| 12B-23 to 12B-25 (maximum of memory and time), 12B-26, 12B-27 (the submitter checked again) | built with the dispatcher of WB-011 part B, before the first dispatch |
| 12A-11 | 11-PM-2 |
| 12B-06, 12B-07 | WB-011 part D |
| 12B-13, 12B-14, 12B-16, 12B-17, 12B-19 | WB-011 part C |
| Part C (blob redaction, migration 0004) | WB-011 part E, 12-PM-9 |
| Part D (lock of `deny` in containers) | 12-PM-1 |
| Part E | its own wave: `egress.rs` first, 12E-12 and 12E-13 after T3; 12E-15 to 12E-17 per 12-PM-2 |
| Part F | 12-PM-8 |
| The gate | 12-PM-6, 12-PM-7 |
