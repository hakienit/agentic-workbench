# WB-012 tasks, second build wave

Spec: `docs/specs/WB-012.md`, approved by "Quyết định thay PM (advisor) 11" (2026-12-26), with the criteria that decisions 12 and 13 added. Written by the solution-architect on 2026-12-27 from the code at the end of the first wave; nothing was built or run for it. The first wave is `WB-012-tasks.md`. The WB-011 half of this wave is `WB-011-tasks-2.md`; the order of both is in section 2 here.

Acceptance is by the list of criteria in section 5, never by "part E" or "part B".

## 1. Scope

- **Wave 2** needs no answer of the PM. It holds only criteria that no PM question can change and that need no dispatched execution, and one docs task (T16).
- **Wave 3** is a separate later wave: part B of WB-011 (dispatcher and receipt path) with the WB-012 criteria that live in it. It is written in `WB-011-tasks-2.md` and is **held**: no task of it starts before the PM replies "11-PM-1: (a)" and "11-PM-1, 403: (i)".

**What can start without an answer of the PM, by criterion:** 12B-23, the submit half of 12B-25, 12B-26, 12E-01 to 12E-10, 12E-12, 12E-13 (partial, section 5), 12E-18, 12E-20 to 12E-22. 12B-13 and 12B-14 (readers of `payload`) are not pulled forward, although one reader exists since the first wave: the spec has them wait for the readers and the ingest of WB-011, and most readers do not exist yet.

**Part D of WB-011 is not in Wave 2.** `FetchSecret` answers only for an execution that is `assigned` to the node, with the current fence and a valid lease (11D-04, 11D-05; `docs/p0/06` §13). Only E3 writes these, so part D waits for part B; the table of parts in `WB-011.md` says parts B and C.
- By their text, six criteria need no dispatched execution: 11D-01 to 11D-03, 11D-06, 11D-08, 11D-25. They are not pulled forward: a stored key that nothing can fetch is of no use, and they do not bring the gate nearer.
- The check of the relay criteria against `egress.rs`, which decision 11 asks for before part D, is a reading. It is task 11D-T0 (architect and security-reviewer), in step 3 of 2.1: it needs no PM answer, only T7 merged, because T7 changes that file.

**No part of B, C or E of WB-011 can be proven free of 11-PM-1.** The spec blocks the three parts as a whole and does not list which ids the answers (c) and (ii) remove. So this plan names none. The 403 part is narrower by its text: the only criterion that names that case is 11E-15a, in part E. So the EM may ask the advisor whether parts B and C can start on "11-PM-1: (a)" alone, with the 403 reply holding back part E only. Until then both replies are needed, as the spec says.

Wave 2 does not finish the gate. This table says what is left and why.

| Not in Wave 2 | Waits for | Then built in |
|---|---|---|
| 12A-13 to 12A-15, 12B-08 to 12B-12, 12B-21b, 12B-24, dispatch half of 12B-25, 12B-27 | 11-PM-1 (WB-011 part B). The [K] case of 12A-14 also waits for 12-R-1 | Wave 3 |
| 12B-13, 12B-14, 12B-16, 12B-17, 12B-19 | 11-PM-1 (WB-011 part C, after part B) | Wave 4, with the ingest |
| 12B-06, 12B-07 | `FetchSecret` and `UploadArtifact` (WB-011 parts D and E) | with parts D and E |
| 12C-01 to 12C-34 (evidence and break-glass) | 12-PM-9, then T16 accepted by the security-reviewer | the command half (migration, store functions, `redact`, `search`, on seeded rows) in its own lane after both; accepted only together with WB-011 part E, on the real upload path |
| 12D-01 to 12D-06 (lock of `filesystem.deny` in a container) | 12-PM-1. The answer (b) stands in its place at the gate | own wave, daemon only |
| 12E-11 | 12-PM-2 | after the answer; the harness of T10 is enough for it |
| 12A-11 | 11-PM-2 | after the answer |
| 12F-01, 12F-02 | 12-PM-8 (a machine) and T13 | when the machine exists |
| 12E-15 to 12E-17 | the first ticket that takes over a commit or a patch (12-PM-5 (a)) | that ticket |

12-PM-6 and 12-PM-7 block no task. They block the opening of the gate.

**Which reply of the PM opens what:**

| Reply | Opens |
|---|---|
| "11-PM-1: (a)" and "11-PM-1, 403: (i)" | WB-011 part B, then C, then D and E. The largest block |
| "12-R-1: (a)" | the runs of the new path with `failpoints` ([L], [K]) and part F of WB-011 |
| "12-PM-9: (a)", with an answer on the addition of T16 | the command half of WB-012 part C |
| "12-PM-1: (a)" | WB-012 part D. "12-PM-1: (b)" drops it and closes the point |
| "12-PM-2: (a)" | 12E-11 |
| "12-PM-6: (a)" and "12-PM-7: (a)" | the gate, once everything else is accepted |
| "12-PM-8: (a)", with the machine | 12F-01 and 12F-02 |
| "11-PM-2: (a)" | 12A-11, the `process` case of 11D-21, and the path of part G |

## 2. Order of the wave

### 2.1 Wave 2

| Step | Task | Owner | After | In parallel with |
|---|---|---|---|---|
| 1 | T6 contract change | backend | the EM confirms the name `validation.submitter` | everything but T9 |
| 1 | T7 ClientHello check in the proxy | backend (daemon) | the security-reviewer has read 3.2 | T8, T9, T10, T13, T14, 11A-T5 |
| 1 | T8 `ignoredEntries` in `WORKER_STARTED` | backend (daemon) | nothing | T7, T9, T10, T13, T14, 11A-T5 |
| 1 | T10 actions of the fake agent | backend | nothing | all |
| 1 | T13 option for a machine that is not hosted | devops | the security-reviewer has read 3.4 | all but T15 |
| 1 | T14 version record and operator text | devops | nothing | all |
| 1 | 11A-T5 event cursor (`WB-011-tasks-2.md`) | backend (server) | nothing | all |
| 1 | T16 text of ADR-0033 (docs only) | architect | nothing | all |
| 2 | T9 ceiling, then submitter at Validating | backend (server) | T9a: nothing. T9b: T6, and the security-reviewer has read 3.3 | T7, T8, T10 |
| 1 | T11, harness only (`support/sandbox.rs`, `s_service.rs`) | qa | the guard edit of T13 in `support/sandbox.rs` | all |
| 2 | T11 attack tests, `process` | qa | the harness, T13; T10 for its actions; T7 to be green | T12 |
| 2 | T12 attack tests, `container`; `ignoredEntries` | qa | T13; T10 for its actions; T8 to be green | T11 |
| 3 | T15 key lists of the three scripts | devops | T13, T11, T12 | 11D-T0 |
| 3 | 11D-T0 relay criteria 11D-11 to 11D-19, 11D-23, 11D-24, 11D-28, 11D-29 read against `egress.rs`; result: a list of conflicts for the EM, no code | architect, security-reviewer | T7 merged | T15 |

Critical path: T13 (the guard, after its security reading) and T10, then T11, then T15. T6 holds back only T9b. Do not put another task behind it.

Lanes with disjoint files:

| Lane | Tasks | Files |
|---|---|---|
| Contracts | T6 | `crates/wb-domain/src/{error,event}.rs`, `proto/workbench/node/v1/event.proto`, the descriptor baseline, `docs/p0/contracts/freeze.json` (architect) |
| Daemon proxy | T7 | `crates/wb-daemon/src/egress.rs`, new `crates/wb-daemon/src/egress/hello.rs` |
| Daemon supervisor | T8 | `crates/wb-daemon/src/supervisor/{attempt,journal}.rs` |
| Server | T9, 11A-T5 | `crates/wb-server/src/policy.rs`, `policy/freeze.rs`, `api/{state,runs,runs_tests}.rs`; `crates/wb-workflow/src/{freeze.rs,native/mod.rs}`; `crates/wb-store/src/workflow.rs` |
| Fake agent | T10 | `crates/wb-fake-agent/src/{main,probe}.rs` |
| Tests | T11, T12 | `crates/wb-acceptance/tests/{d_sandbox,s_service,d_container,d_ignored,n_spool,r_submit}.rs`, `support/sandbox.rs` (see section 7) |
| Docs | T16 | `docs/adr/0033-break-glass-for-stored-evidence.md`, `docs/p0/05` §10, `docs/p0/07` §3 and §8, `docs/p0/08` §12a |
| Scripts and operator text | T13, T14, T15 | `scripts/`, `.github/workflows/ci.yml`, `deploy/README.md`, new `crates/wb-acceptance/tests/g_records.rs` and its data file, the guard lines named in T13 |

11A-T5 and T9 share `api/runs_tests.rs`. One engineer does both; if two do, 11A-T5 merges first.

### 2.2 Wave 3 and later

1. Wave 3: WB-011 part B (`WB-011-tasks-2.md`, tasks 11B-T0 to 11B-T5). Starts with the two replies on 11-PM-1. Its [L] and [K] runs of the new path wait for 12-R-1; its other tests do not.
2. Wave 4: WB-011 part C with 12B-13, 12B-14, 12B-16, 12B-17, 12B-19.
3. Wave 5, two lanes: part D of WB-011 (key and relay, on the result of 11D-T0) with 12B-06 and 12B-07; part E of WB-011 with WB-012 part C. Both touch `node_gateway/service.rs`, so the RPC skeletons come first, in one task. The command half of WB-012 part C (`break_glass.rs` of server and store, one migration) shares no file with part B and may run beside Wave 3 after 12-PM-9.
4. WB-012 part D: any time after 12-PM-1, but not while a task of WB-011 changes `supervisor/attempt.rs`.
5. Part F of WB-011, then the gate.

**Migration numbers have one owner, the solution-architect.** 0004 is the next free one. Two changes want it: the waiting reason (Wave 3) and the redaction columns of evidence (WB-012 part C). The one that merges first takes 0004; the number is given at the merge, never in a branch.

### 2.3 Cut lines

- **Cut 1, after step 1:** T7, T8, T9a, T14 and 11A-T5 are complete with their unit tests. Nothing [L] is accepted yet.
- **Cut 2, end of Wave 2:** every criterion of section 5. This is the smallest state worth a merge to `main`.
- **Cut 3, end of Wave 3:** a run of the fake agent is offered and accepted, only in a test build.

If the reply on 11-PM-1 comes during Wave 2, Wave 3 starts after T9 and T8 are merged, because it touches `native/mod.rs`, `policy/freeze.rs` and `supervisor/journal.rs`. It does not wait for T11 to T15.

## 3. Contracts

### 3.1 Contract change, one re-bless (T6)

Entry 10 (a) of `docs/p0/contracts/change-procedure.md`.

| Contract | File | Change |
|---|---|---|
| C2 | `crates/wb-domain/src/error.rs` | new code `validation.submitter`, retry class `validation`, not retryable. 33 codes become 34. No existing code changes |
| C1 | `event.proto` | the comment on `ignored_entries` cites WB-012 12E-14 instead of ADR-0032. No field changes |
| C3 | `crates/wb-domain/src/event.rs` | the same comment |

- Hashes: C1, C2, C3. C4, C5 and C6 must not change; if one does, stop. `openapi.json` does not change, because `failure` of a run is a generic object.
- Order: `proto_check` against the old baseline, without re-blessing. If the baseline holds no comments, it stays as it is and no re-bless is needed. Then the freeze test; the architect copies the three values that it prints.
- Planned red window of `freeze`: from T6 until the architect has copied the values. Both in one commit.
- Wave 2 adds no route, permission, event type, audit action, setting of a product program, table or column. New names: the code `validation.submitter`; for the test scripts only, the variable `WB_SANDBOX_CHECK_MACHINE` (3.4); in the fake agent, the actions of T10.

### 3.2 ClientHello check (T7)

It happens in `serve`, for `CONNECT` only, after a server connection exists. A server connection that carries no byte is allowed: its host, port and address have passed the rules.

1. The proxy answers `200 Connection Established`. The client speaks only after it.
2. The proxy reads from the client until it has a verdict. It starts with the bytes that came behind the head of the `CONNECT`. Limits: 16 KiB in all, and 10 s from the `200`. Both are own limits; the 10 s of the head, the name and the connection stay as they are.
3. Until the verdict no byte goes to the server, and no byte of the server goes to the client.
4. Allowed: the bytes read so far go to the server unchanged, then the tunnel runs as today.
5. Refused: `conn.refused()` drops the line of the allowed connection; the refusal is counted and reported exactly as today (`Report::Refused`, `Report::Denied`), **without** the answer 403, because the `200` was sent; both sockets close. `Shared::refuse` is split for this: one function counts and reports, `refuse` calls it and then answers.

The verdict comes from one pure function in `egress/hello.rs`, with no IO:

```rust
pub(super) enum First {
    /// Not decided; read more.
    More,
    /// A complete ClientHello. `None`: no server name.
    Tls(Option<String>),
    /// A complete request line of HTTP/1.0 or HTTP/1.1.
    Http,
    /// Neither, or a ClientHello that breaks a rule below.
    Other,
}
pub(super) fn first(bytes: &[u8], plain_http: bool) -> First;
```

| Verdict | Without `allowPlainHttp` | With `allowPlainHttp` |
|---|---|---|
| `Tls(Some(name))`, name equals the host | passes (12E-02) | passes |
| `Tls(Some(name))`, another name | refused (12E-01) | refused |
| `Tls(None)` | refused (12E-05) | refused |
| `Http` | cannot occur: the first byte that is not `0x16` gives `Other` | passes (12E-04) |
| `Other` | refused (12E-03) | refused (12E-22) |
| `More` at 16 KiB | refused (12E-06) | refused |
| `More` at 10 s, or the client closes | closes, counts nothing | closes, counts nothing |

The last row follows the rule of today's head: a client that sends nothing or stops in the middle broke no rule, and nothing of it reached the server. Existing tests rely on it: the fake agent of `t10c04` and of `s_service.rs` closes after the `200` and expects no denial.

Rules of the parser:
- A record has type `0x16`, major version 3 and a length from 1 to 16,384. The message starts with type 1 and a 3-byte length. A ClientHello that is split over several records or several reads is put together first. A record of another type before its end gives `Other`.
- Every length is checked against what is there. A length that does not fit its container gives `Other`. No index can panic: the crate forbids it by lint, and a test with random bytes and with every prefix of a real ClientHello checks it.
- Extension `server_name`: exactly one extension, and in it exactly one entry of type 0. A second extension, a second entry, an empty name, a byte that is not printable ASCII: `Other`.
- Comparison with the host of the `CONNECT`: without upper and lower case, after one dot at the end is removed on both sides. It is compared with **the host of this `CONNECT`**, never with an entry of the allowlist, so `*.example.com` in the list does not let `a.example.com` carry `b.example.com`.
- HTTP: a token, one space, a target without a space or control character, one space, `HTTP/1.0` or `HTTP/1.1`, then CR LF. The HTTP/2 preface is `Other`.
- No new dependency. `rustls` can parse a ClientHello, but it hides the bytes that must be passed on and refuses hellos that a server would accept.

Known limits, for `docs/p0/08` §8 (written there):
- After the first ClientHello the tunnel is opaque. A client that works together with an allowed server can send anything.
- A name inside an encrypted ClientHello is not visible; the outer name is compared.
- With `allowPlainHttp`, the header `Host` inside the tunnel is not compared.
- A TLS client sends no server name for an address. So `allowIpLiterals` lets no TLS through any more. 12E-05 says so without an exception, and the build follows it. Whether that is wanted is question 2 of section 8.

### 3.3 Ceiling and submitter (T9)

**Ceiling (12B-23, submit half of 12B-25).** In `policy/freeze.rs`:
- `pub(crate) fn installation_maximum() -> LimitsLayer`: `memory_mb` 4096 and `wall_clock_seconds` 3600, taken from `baseline`; every other field unset. Wave 3 reads the same function for 12B-24.
- Step 2 compares the request (agent and task) with it, as one more tier, after the project. Step 5 compares the finished snapshot with it. Failure: `validation.policy_ceiling`; the text names the field `limits.memoryMb` or `limits.wallClockSeconds` and the tier "installation".
- A tier that sets a ceiling above the maximum is no fault. Only a request above the maximum is.
- `timeoutMs` becomes whole seconds rounded **up**, so 3,600,001 ms is 3,601 s and is refused, never cut. Two cases of the unit test pin 3,600,000 and 3,600,001.
- The existing unit fixture with 7,200,000 ms must change. It changes to a value inside the maximum; no assertion is dropped.

**Submitter at Validating (12B-26).** A fourth function of the port of ADR-0035 (point 6, added on 2026-12-27; no ADR of its own, because it is the same pattern):

```rust
// crates/wb-workflow/src/freeze.rs
/// Roles of the submitter on the chain of the run's project, read under a lock.
pub struct SubmitterRoles {
    pub organization: Option<MemberRole>,
    pub workspace: Option<MemberRole>,
    pub project: Option<MemberRole>,
}
pub type MaySubmitFn = fn(&SubmitterRoles) -> bool;
```

- `wb-server::policy` implements it as `decide(Permission::RunSubmit, false, Some(roles)) == Decision::Allow`. The flag of an installation admin gives nothing here, as in every scoped permission.
- `wb_store::workflow::lock_run_submitter(tx, user, organization, workspace, project) -> Result<Option<..>, StoreError>` reads `app_user` with `status = 'active' FOR SHARE`, then the memberships `FOR SHARE OF m`. It is the statement pair of `read_grant` in `nodes.rs`, with the project level added. `None`: the user is not active. The prefix `lock_` keeps it a writer for CI-03, and `workflow` may already be called from `native/`, so the rule table does not change.
- `check_run` calls it first, before it reads the definition. `None` or `false` ends the run by R4 with `validation.submitter` and the text `submitter_not_allowed`. The text has no name, email or role.
- Race: a disable takes `FOR UPDATE` on the user, and a change of a role updates the membership row. Both conflict with `FOR SHARE`. So a change that commits first is seen, and one that commits later is caught at E3 (12B-27, Wave 3). Lock order: run, then user, then membership. The paths of `projects.rs` never lock a run, and they lock the organization `FOR NO KEY UPDATE`, which does not conflict with the foreign keys of the new rows.

### 3.4 Running the scripts on a machine that is not hosted (T13)

- One variable, `WB_SANDBOX_CHECK_MACHINE`, with one exact value: `this-machine-may-be-changed`. Any other value counts as not set.
- Two scripts get it: `sandbox-check.sh` and `container-check.sh`. They run when the three conditions of today hold, **or** when the variable has that value. In the second case they still need Linux, a user that is not root, and `sudo -n`; they print first what they change (programs in `/usr/local/bin`, an AppArmor file, services, a drop-in of the Docker service, images) and that nothing is put back.
- **`service-check.sh` and `s_service.rs` do not get it here.** 12F-01 needs them on another machine (12E-08 to 12E-10 and the keys of WB-010 with the daemon as a system unit), so the task of 12F designs it, after 12-PM-8. Three facts it starts from: `Installed` empties the data folder of the installed service at the start and at the end, so a real node on that machine would lose its identity; its helpers name the user `runner`; and the tests on macOS use the same guard function. For the last one T13 gives the new condition its own function, and `guard()` as `s_service.rs` calls it stays exactly as it is.
- The first statement of each script stays the guard. It stays inline: a sourced file would run before the refusal.
- The hosted jobs never set the variable. `pipeline-check.sh` fails if `ci.yml` names it, except in the one step of the proof below.
- Proof of 12E-20, in one step of `sandbox-linux`, because no job of CI runs `pipeline-check.sh`. With `RUNNER_ENVIRONMENT` removed: both scripts without the option, and with a wrong value of it, exit 1 with the refusal and install nothing; then `sandbox-check.sh proc_visibility` with the option passes. `container-check.sh` with the option gets no hosted run: it would double the job. Its guard is the same text, and `pipeline-check.sh` compares the two.

## 4. Tasks

### T6. Contract change
- Owner: backend; the architect edits `freeze.json`. Tier: mechanical. securityReview: no.
- Files: lane "Contracts".
- Do: 3.1. The table of codes in the unit test of `error.rs` gets its row. `docs/p0/09` §1 names the code already.
- Unit tests: the existing table test of the codes; `proto_check`; round trip unchanged.
- Covers: the code of 12B-26.

### T7. The proxy reads the ClientHello
- Owner: backend (daemon). Tier: critical. securityReview: yes, before the build (3.2) and the diff (network boundary, hostile input).
- Files: `crates/wb-daemon/src/egress.rs`, new `egress/hello.rs`.
- Do: 3.2. Change the unit tests of `egress.rs` that send free text through a tunnel: they send a ClientHello first. Do not weaken them.
- Unit tests: one per row of the verdict table, with the listener asserting that a refused connection delivered 0 bytes; each prefix of a ClientHello gives `More`; a hello split over two records and over single bytes; two `server_name` extensions; two names; other case and a dot at the end; a wildcard entry with another name of the same domain; exactly 16 KiB and one byte more; the time limit with a short `Net.limit`; bytes that came with the head of the `CONNECT`; one refusal counts one.
- Covers: 12E-01 to 12E-06, 12E-22 (code).

### T8. `ignoredEntries`
- Owner: backend (daemon). Tier: standard. securityReview: no.
- Files: `supervisor/attempt.rs`, `supervisor/journal.rs`.
- Do: keep the number that `copy_repo` returns (today it is dropped) and hand it to `journal::worker_started`, which sets `ignored_entries: Some(n)`. 0 is sent as 0, not left out.
- Unit tests: the number of the copy arrives in the event; 0 arrives.
- Covers: 12E-12, 12E-13 (code).

### T9. Ceiling and submitter at Validating
- Owner: backend (server). Tier: critical. securityReview: yes, before T9b (3.3: locks, no user data in the failure) and the diff.
- Files: lane "Server" without `api/runs.rs`.
- Do: T9a the ceiling, T9b the submitter. T9a does not wait for T6.
- Unit tests: 12B-23 per field and per source (agent, task, both above); at the maximum; organization ceiling above the maximum with no request; 12B-26 per case (disabled, no membership, viewer) and the control for three roles, with a run left in Created and then advanced; a role on the workspace alone and on the project alone passes; the change and the check at the same moment, with a second connection that holds the lock.
- Covers: 12B-23, submit half of 12B-25, 12B-26.

### T10. Actions of the fake agent
- Owner: backend. Tier: standard. securityReview: no. The crate is a test program and is in no release image (CI-11 keeps its texts out).
- Files: `crates/wb-fake-agent/src/{main,probe}.rs`.
- Do: four additions.
  - `["proxy", target, bytes]`: after a `200` it sends `bytes` (a string or a list of numbers, as `worker-fd` takes them), reads up to 1 KiB until the peer closes, at most 30 s, and reports `status`, `received` (number of bytes) and `closed`. Without the third item it behaves as today.
  - `["udp", address, bytes]`: sends one datagram and waits 5 s for an answer; reports `errno` or `answered`.
  - `["fork-bomb", seconds]`: starts children that start children, for at most 60 s, then ends the ones it can reach. It reports the highest number it saw.
  - `["eat-memory", megabytes_per_step]`: takes and touches memory until it is stopped.
- The last two need the word `"in-a-limit"` as last item, so that a slip in a test cannot start them on a developer's machine. Without it: "not tried".
- Unit tests: the first two; the refusal without the word. The bombs themselves are never started by a unit test.

### T11. Attack tests of the `process` profile
- Owner: qa. Tier: critical. securityReview: no, but the security-reviewer reads the report of the first hosted run.
- Files: `d_sandbox.rs`, `s_service.rs`, `support/sandbox.rs` (helpers only).
- **Harness first.** Before the attack tests: the builder of the ClientHello and the listener that counts bytes (`support/sandbox.rs`), and in `s_service.rs` the reader of `pids.current`, `pids.peak` and `memory.peak` of an attempt, taken out of the existing test that reads the leaf of a worker, so that both use it. The daemon under a cgroup exists already: `Installed::new(Unit::System, ..)`. `d_sandbox.rs` starts the daemon as a child process and has no delegated cgroup, so the limit tests cannot live there.
- Do: in `d_sandbox.rs` the keys `t12e01p_` to `t12e07p_` and `t12e22p_`; in `s_service.rs` the tests `s_wb012_e08_`, `s_wb012_e09_`, `s_wb012_e10_`, on the system unit only. The test builds the bytes of the ClientHello itself; a small builder in `support/sandbox.rs` takes the name, or none.
  - Every refused case asserts three things: the tunnel closed, `policy.denied` for that host and port, and the listener received 0 bytes. Every control asserts that the listener received exactly the bytes sent.
  - 12E-06: two connections, one with 16 KiB + 1 and one that stops; a third connection made meanwhile passes.
  - 12E-07: a UDP listener on port 53 of the node's private address, started through `sudo -n`, removed by the test. The control without the profile arrives. The public resolver: see question 7 of section 8.
  - 12E-08 to 12E-10: a run without the cgroup of the worker fails; it is never a pass through the watchdog. For 12E-10, a machine that does not account swap reports memory as not enforced (P9): there the test asserts `memory.max`, and that `memory.peak` stays under it, and the report names the case. The count of 12E-08 is `pids.peak`, or samples of `pids.current` where the kernel has no `pids.peak`, at most `maxProcesses` + 160.
  - 12E-09: the fake plane of `Installed` records the heartbeats, as `t10b13` does; the second execution emits steps before, during and after the bomb.
- Covers: 12E-01 to 12E-10, 12E-22 for `process`.

### T12. Attack tests of the `container` profile, and `ignoredEntries`
- Owner: qa. Tier: standard. securityReview: no.
- Files: `d_container.rs`, `d_ignored.rs`, `n_spool.rs`, `r_submit.rs`.
- Do: `t12e07k_` and `t12e10k_` in `d_container.rs`, on both runtimes. `t12e12_` and `t12e13_` in `d_ignored.rs` (N entries, an ignored folder as one, a file name that looks like a key; event bytes and node log). In `n_spool.rs`: the audit record that the real server writes for such an event holds no name. In `r_submit.rs`: `t12b23_`, `t12b25a_`, `t12b26_` over HTTP. For 12B-26 the run is left in Created by the same means as the crash tests of 11A; if none can stop there, tell the EM and keep the server test of T9 as the proof.
- Covers: 12E-07 and 12E-10 for `container`, 12E-12, 12E-13, 12B-23, 12B-25a, 12B-26.

### T13. The option of 12E-20
- Owner: devops. Tier: critical. securityReview: yes, before the build (3.4) and the diff (it loosens where a script with `sudo` may run).
- Files: `scripts/{sandbox-check,container-check,pipeline-check}.sh`, `ci.yml` (one step), `deploy/README.md` (one section), and the guard in `support/sandbox.rs` and in `crates/wb-daemon/tests/{container_probe_passes,launcher_starts_worker,probe_passes,proc_visibility}.rs`.
- Do: 3.4. The tests of the two scripts get the same second condition, by the same name and value, in a function of their own; the calls in `d_sandbox.rs` and `d_container.rs` change to it before T11 and T12 start on these files. The shared helpers `sysctl` and `Restore` call `guard()` too and must accept what their caller accepted. `pipeline-check.sh` looks for the three old conditions as text; it must also look for the exact new one, and its mutation test gets a case that accepts any value.
- Covers: 12E-20.

### T14. Version record and operator text
- Owner: devops. Tier: standard. securityReview: yes, for the text on a stolen identity.
- Files: `deploy/README.md`, new `crates/wb-acceptance/tests/g_records.rs`, new `crates/wb-acceptance/tests/data/ignore-crates.json`.
- Do:
  - 12E-18: the data file lists, for a pair of versions of `gix-ignore` and `gix-glob`, the runs of I-2: version of git, `older` or `newer`, date, where. The first entry is 0.24.1 with 0.29.1 and the runs that `WB-010.md` and ADR-0030 already record; copy only what those texts prove. `t12e18_` reads `Cargo.lock` and fails unless the locked pair has an entry with one `older` and one `newer` run of different versions. A second case feeds a changed lock text and expects the failure.
  - 12E-21: the three texts of the criterion in `deploy/README.md`. `t12e21_` looks for each required element: stop the service, no `wb-worker` left, delete `work/`; disable, enroll again, rotate the provider key; the four traces. A second case removes one element and expects the failure.
- `t12e18_` and `t12e21_` run in `check.sh`, so in `linux` and `macos`.
- Covers: 12E-18, 12E-21.

### T15. Key lists
- Owner: devops. Tier: mechanical. securityReview: no.
- Files: `scripts/{sandbox-check,container-check,service-check,check}.sh`.
- Do: `service-check.sh` runs every ignored test of `s_service.rs` already; it must fail if one of the three names `s_wb012_e08_` to `s_wb012_e10_` did not run. `sandbox-check.sh`: a third group with the 8 keys of T11 (`t12e01p_` to `t12e07p_`, `t12e22p_`) and its own counts; the two old groups keep theirs. The step of a key may last 900 s; add up the new keys and raise the limit of the job in `ci.yml` only if the sum needs it. `container-check.sh`: 13 tests become 15, in the count, in the pattern and in the comments. `check.sh`: the summary knows the group 12E.
- A key without a test is MISSING and fails the run, as today.

### T16. Text of ADR-0033 (docs only)
- Owner: solution-architect. Tier: critical. securityReview: yes, the security-reviewer reads the new text; no code of WB-012 part C starts before it is accepted **and** 12-PM-9 is answered.
- Files: lane "Docs". `WB-012.md` is changed by the EM only, with the new criteria that it accepts.
- Do: put the six required points of the security review into the ADR, with these rules.
  1. **The right store at a restart.** Before the commit of step 1 the command writes a small file with a new redaction id into the folder of the organization, outside `sha256/`, and syncs it. `data.break_glass_started` holds the id. A restart goes on only if the file with that id is there; else it changes nothing and exits 1. Without this a restart with a wrong `WB_ARTIFACT_DIR` takes every file as "missing already" and finishes. The file is removed after step 3, and when step 1 fails. It holds the id and nothing else. The orphan removal uses the same file.
  2. **The path.** The migration has a CHECK on both hash columns: NULL or 64 characters of `0-9a-f`. The command checks the form again before it builds a path. Step 2 opens folders without following links and deletes only a regular file; anything else stops it. The ingest refuses a hash of another form before the insert, so that a hostile value becomes a placeholder and never a database error that stops the stream.
  3. **A search that is not complete says so.** A missing folder of an organization that has `stored` rows, a missing file of a `stored` row, and a file that cannot be read: `search` goes on, prints the evidence ids, says that the search is not complete, and exits non-zero.
  4. **Other places of a hash.** Step 3 sets `failure` to NULL in every matched row. For WB-011 part E: no hash of content in `failure`, in audit details of an upload or in a log.
  5. **Orphans after a restore.** 12C-17 stays as it is. Point 11 of the ADR names only a restore of the database; it must also name the folder, as 12C-17 does. The gap is stated: after a restore of the folder, a file that a redaction had removed can be back, and no command may remove it.
  6. **Restart and locks.** A restart looks for the `data.break_glass_started` record that names its rows and has no finished record, and uses the reason of that record. The finished record names the redaction id and every event that got a tombstone. An upload answers `FAILED_PRECONDITION` for a marked or redacted row before any lock; else it **tries** the shared lock and answers `UNAVAILABLE` when it does not get it. It never waits. The command waits for its lock at most 30 s, then changes nothing and exits 1. This lock comes before every row lock in the order of `docs/p0/05` §10.
- Low points, in the same text:
  - Until step 3 the route for the events of a run still returns the hash in `EVIDENCE_CREATED`; say so in point 6.
  - A stored file is raw text, so it can hold `\/` and `\u00xx`, which `forms()` does not produce. The search of files must also find these two forms; mixed forms stay a stated limit.
  - `wb-migrate` in `compose.yaml` has no artifact volume. The documented command names the volume and `WB_ARTIFACT_DIR` itself.
  - `NOT_CHANGED` and `NOT_SEARCHED` in `break_glass.rs` say that evidence is not touched and not searched. Both texts change with the command.
- **New criteria, proposed to the EM (none exists until the EM accepts it; no old one changes):**
  - 12C-35: given a started redaction and another store folder (per case: no file of the id, another id), when the command is restarted, then nothing is changed, no `data.break_glass` is written and it exits 1; with the right folder it finishes (control).
  - 12C-36: given a hash that is not 64 characters of lower-case hex (per case: upper case, `../`, 63 characters), when a row is written, then the database refuses; and given a link or a folder in the place of the file, when step 2 runs, then it stops and the target of the link is unchanged.
  - 12C-37: given a missing store folder, a missing file of a `stored` row, or a file that cannot be read (per case), when `search` runs, then it prints the evidence ids, says that it is not complete and exits non-zero; hits elsewhere are still printed.
  - 12C-38: given a matched row with a text in `failure`, when the redaction ends, then `failure` is empty.
  - 12C-39: given the command holds the lock, when an upload for another row opens, then it gets `UNAVAILABLE` at once; and given an upload that holds the lock longer than 30 s, when the command starts, then it changes nothing and exits 1.
  - 12C-40: given a restart with another `--reason`, when it finishes, then the tombstone holds the reason of the start record, and the finished record names the redaction id and each event that got a tombstone.
  - 12C-41: given a file that holds the secret with `\/` or `\u00xx` (per case), when `search` runs, then it is found.
  - For WB-011 part E, 11E-21: given an upload that fails for each reason, when `failure`, the audit record and the logs are read, then none holds a hash of the content.
- **Addition to 12-PM-9 for the PM (nothing changes until the PM answers):** "After a restore of the evidence folder from a backup, a file that was removed earlier can come back without a row. Today's text (12C-17) forbids the removal of such files after any restore, because a wrong removal cannot be undone. May the operator run it after a restore of **the folder**, when the database is the current one, and only for files that hold the secret that he types in? (a) Recommended: no, keep the prohibition for now; the operator rotates the secret and restores a backup made after the redaction. (b) Yes, with that guard; one more design and new criteria." The proposal for the replies: "12-PM-9, restore: (a)" or "(b)".
- Covers: no criterion. It is the condition for part C.

## 5. Criteria

| Criteria | Product | Test | Where it runs |
|---|---|---|---|
| 12E-01 to 12E-06, 12E-22 | T7 | T11 | `sandbox-linux`; units everywhere |
| 12E-07 | WB-010 parts C, D | T11, T12 | `sandbox-linux`, `sandbox-container` |
| 12E-08, 12E-09 | WB-010 part C | T11 | `service-linux` |
| 12E-10 | WB-010 parts C, D | T11, T12 | `service-linux`, `sandbox-container` |
| 12E-12, 12E-13 (partial) | T8 | T12 | `linux`, `macos` |
| 12E-18, 12E-21 | T14 | T14 | `linux`, `macos` |
| 12E-20 | T13 | T13 | `sandbox-linux` |
| 12B-23, 12B-25a (submit half), 12B-26 | T9 | T9, T12 | `linux`, `macos` |

12E-13 is **partial** in this wave, as 12A-08 was in the first: the event and the node log are proven. Its clause on the audit record says little yet, because the server stores such an event only as a placeholder and its audit record holds a count. The clause is proven with 11C-16, in the ingest.

12B-25 is not accepted by this wave: its dispatch half is 12B-25b in Wave 3. 12E-08 and 12E-10 test code that exists. If a limit does not hold, it is a finding of high severity and a new task, not a changed criterion.

The [L] and [K] tests use the feed of WB-010 and the fake agent, as in the first wave. They do not touch the new dispatch path, so 12-R-1 does not hold them back.

## 6. Risks and gates

| Risk | Verifies |
|---|---|
| A byte reaches the server before the verdict | security-reviewer, T7; 0-byte assertions of T11 |
| A hello that the proxy reads in one way and the server in another (split records, two names, lengths) | security-reviewer, T7; parser cases |
| A slow client holds a place of the 64 for 10 s more | code-reviewer; the 65th still gets 503, 12E-06 |
| A CLI opens spare connections and is counted as denied | rule "closes without bytes counts nothing"; the real CLI is seen first in part G |
| The submitter check races with a disable, or deadlocks | security-reviewer (locks), code-reviewer (order); test with a held lock |
| A fork bomb leaves the runner or a developer's machine unusable | code-reviewer, T10 (the word) and T11 (no run without the cgroup) |
| The option of T13 is set by habit, or in CI | security-reviewer; `pipeline-check.sh` |
| The option reaches the service tests, which empty the data folder of a real node | security-reviewer, T13: `guard()` of `s_service.rs` is unchanged |
| A definition with a timeout above 3600 s worked before and now fails at submit | wanted (12B-23); `deploy/README.md`, section "Upgrade", gets one line (T14) |

**The security-reviewer reads before the build:** 3.2 (T7), 3.3 (T9b), 3.4 (T13). Before later waves: the text of T16 (part C of WB-012), and the relay criteria against `egress.rs` after T7 (11D-T0).

**Gates of each task:** `cargo fmt`, `cargo clippy -D warnings`, the tests of the crate.

**Gates at the end of Wave 2:** `scripts/check.sh` (jobs `linux`, `macos`), `scripts/check-extra.sh` (`msrv`, `deny`, `release`, `workflow-lint`), `scripts/pipeline-check.sh` (run by hand; no job runs it), `scripts/stack-check.sh` (`compose`), `scripts/sandbox-check.sh` (`sandbox-linux`), `scripts/container-check.sh` (`sandbox-container`), `service-linux`, `service-macos`. All green on exactly the tree that goes to `main`.

**Not possible on a developer's machine:** `sandbox-linux`, `sandbox-container`, `service-*`. T11 and T12 get their first real run on the hosted runner, so plan one repair round.

**Not proven by design:** the proxy with a real TLS client of the CLI (part G); DNS to a public resolver beyond "the query fails"; the ordinary Linux machine (12F-01); macOS, which has no profile.

## 7. Files that several tasks touch

| File | Order |
|---|---|
| `scripts/{sandbox,container}-check.sh` | T13, then T15; one owner |
| `d_sandbox.rs`, `d_container.rs` | T13 (calls of the guard), then T11, T12 |
| `support/sandbox.rs` | T13 (guard, first), then T11 (builder of the hello) |
| `deploy/README.md` | T14, then T13's section; one owner |
| `.github/workflows/ci.yml` | T13, then T15 |
| `api/runs_tests.rs` | 11A-T5, then T9 |

## 8. Questions for the EM or the advisor

None stops the tasks named beside it, except where said.

1. **Name `validation.submitter`** (T6, T9b wait for it). Recommended: yes, as proposed by decision 13.
2. **TLS to an address.** With 12E-05 as written, `allowIpLiterals` opens only plain HTTP, and only together with `allowPlainHttp`. Recommended: keep the criterion; the flag is off by default and nobody uses it. An exception would weaken an approved criterion and is the PM's.
3. **12B-25 in two halves** (12B-25a here, 12B-25b in Wave 3), as 12B-21 was split. Recommended: yes.
4. **12B-27, path T9(b).** The route `resolve` does not exist before M5. Recommended: 12B-27a (E3) in Wave 3; 12B-27b stays NOT RUN, is never reported as passed, and the task that builds `resolve` cannot merge without it. The gate text lists 12B-27 whole, so the EM must decide how the gate reads it.
5. **11-PM-1.** The table "Needs from the PM" in `WB-011.md` says "nothing" for parts B, C and E, and the section "What a PM answer blocks" says 11-PM-1 blocks them. This plan follows the second. The table should be corrected.
6. **ADR-0035** gets a fourth function (point 6). It is still "proposed"; the reading of the security-reviewer covers the new point.
7. **12E-07, public resolver.** The criterion asks that a listener sees no query. A listener on a public resolver is not possible. The test proves that the send fails, and that the same send works without the profile. Is that enough for this case? Recommended: yes, and the report says it. Until the EM answers, this case is NOT RUN as proven.
8. **Job of 12E-08 to 12E-10.** The text above the criteria names `sandbox-linux` and also "through the installed system unit". The installed unit exists only in the harness of `service-linux`, so the tests run there. Recommended: yes; the criteria do not change, the EM corrects the sentence.
9. **Names:** `WB_SANDBOX_CHECK_MACHINE` and its value; the actions of T10.
10. **The option for `service-check.sh`** (3.4). 12F-01 cannot run whole without it, and it loosens a third guard. Recommended: design it in the task of 12F, when 12-PM-8 is answered.
11. **The new criteria of T16** (12C-35 to 12C-41, 11E-21) and the addition to 12-PM-9.
