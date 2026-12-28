# WB-012 tasks, second build wave

Spec: `docs/specs/WB-012.md`, approved by "Quyết định thay PM (advisor) 11" (2026-12-26), with the criteria that decisions 12 and 13 added. Written by the solution-architect on 2026-12-27 from the code at the end of the first wave; nothing was built or run for it. The first wave is `WB-012-tasks.md`. The WB-011 half of this wave is `WB-011-tasks-2.md`; the order of both is in section 2 here.

Acceptance is by the list of criteria in section 5, never by "part E" or "part B".

## 1. Scope

- **Wave 2** needs no answer of the PM. It holds only criteria that no PM question can change and that need no dispatched execution, and one docs task (T16).
- **Wave 3** is a separate later wave: part B of WB-011 (dispatcher and receipt path) with the WB-012 criteria that live in it. It is written in `WB-011-tasks-2.md` and was held for the reply on 11-PM-1. The PM replied "11-PM-1: (a)" and "11-PM-1, 403: (i)" on 2026-12-28 ("Duyệt lần 52"); decision 25 starts it.

**What can start without an answer of the PM, by criterion:** 12B-23, the submit half of 12B-25, 12B-26, 12E-01 to 12E-10, 12E-12, 12E-13 (partial, section 5), 12E-18, 12E-20 to 12E-22. 12B-13 and 12B-14 (readers of `payload`) are not pulled forward, although one reader exists since the first wave: the spec has them wait for the readers and the ingest of WB-011, and most readers do not exist yet.

**Part D of WB-011 is not in Wave 2.** `FetchSecret` answers only for an execution that is `assigned` to the node, with the current fence and a valid lease (11D-04, 11D-05; `docs/p0/06` §13). Only E3 writes these, so part D waits for part B; the table of parts in `WB-011.md` says parts B and C.
- By their text, six criteria need no dispatched execution: 11D-01 to 11D-03, 11D-06, 11D-08, 11D-25. They are not pulled forward: a stored key that nothing can fetch is of no use, and they do not bring the gate nearer.
- The check of the relay criteria against `egress.rs`, which decision 11 asks for before part D, is a reading. It is task 11D-T0 (architect and security-reviewer), in step 3 of 2.1: it needs no PM answer, only T7 merged, because T7 changes that file.

**No part of B, C or E of WB-011 can be proven free of 11-PM-1.** The spec blocks the three parts as a whole and does not list which ids the answers (c) and (ii) remove. So this plan names none. The 403 part is narrower by its text: the only criterion that names that case is 11E-15a, in part E. So the EM may ask the advisor whether parts B and C can start on "11-PM-1: (a)" alone, with the 403 reply holding back part E only. Decision 15 answered: "11-PM-1: (a)" alone opens B and C. Both replies came on 2026-12-28 ("Duyệt lần 52").

Wave 2 does not finish the gate. This table says what is left and why.

| Not in Wave 2 | Waits for | Then built in |
|---|---|---|
| 12A-13 to 12A-15, 12B-08 to 12B-12, 12B-21b, 12B-24, dispatch half of 12B-25, 12B-27 | 11-PM-1 (WB-011 part B). The [K] case of 12A-14 also waits for 12-R-1 | Wave 3 |
| 12B-13, 12B-14, 12B-16, 12B-17, 12B-19 | 11-PM-1 (WB-011 part C, after part B) | Wave 4, with the ingest |
| 12B-06, 12B-07 | `FetchSecret` and `UploadArtifact` (WB-011 parts D and E) | with parts D and E |
| 12C-01 to 12C-41 and those from 12C-42 on (evidence and break-glass) | 12-PM-9, and the text of ADR-0033 with its added rules accepted by the security-reviewer (T16) | the command half (migration, store functions, `redact`, `search`, on seeded rows) in its own lane after both; accepted only together with WB-011 part E, on the real upload path |
| 12D-01 to 12D-06 (lock of `filesystem.deny` in a container) | 12-PM-1. The answer (b) stands in its place at the gate | own wave, daemon only |
| 12E-11 | 12-PM-2 | after the answer; the harness of T10 is enough for it |
| 12A-11 | 11-PM-2 | after the answer |
| 12F-01, 12F-02 | 12-PM-8 (a machine) and T13 | when the machine exists |
| 12E-15 to 12E-17 | the first ticket that takes over a commit or a patch (12-PM-5 (a)) | that ticket |

12-PM-6 and 12-PM-7 block no task. They block the opening of the gate.

**Which reply of the PM opens what:**

| Reply | Opens |
|---|---|
| "11-PM-1: (a)" and "11-PM-1, 403: (i)" | WB-011 part B, then C, then D and E. The largest block. **Both answered on 2026-12-28** |
| "12-R-1: (a)" | the runs of the new path with `failpoints` ([L], [K]) and part F of WB-011 |
| "12-PM-9: (a)", and "12-PM-9, restore: (a)" or "12-PM-9, restore: (b)" | the command half of WB-012 part C, once the security-reviewer has accepted ADR-0033 |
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
| 1 | T13a option for a machine that is not hosted | devops | nothing: the security-reviewer has read 3.4, and its points are in the text (2026-12-27) | all but T15 |
| 1 | T14 version record and operator text | devops | nothing | all |
| 1 | 11A-T5 event cursor (`WB-011-tasks-2.md`) | backend (server) | nothing | all |
| 1 | T16 text of ADR-0033 (docs only): written; the reading is open | architect, then security-reviewer | nothing | all |
| 1 | T17 test databases are dropped | backend (server) | nothing | all |
| 2 | T9 ceiling, then submitter at Validating | backend (server) | T9a: nothing. T9b: T6 merged, the lock order in `docs/p0/05` §10, and the security-reviewer has read 3.3 | T7, T8, T10 |
| 1 | T11, harness only (new `support/hello.rs`, `harness_selftest.rs`, `s_service.rs`) | qa | nothing | all |
| 2 | T12a `d_ignored.rs` | qa | T8 | all |
| 2 | T12b `r_submit.rs` | qa | T9a | all |
| 2 | T11 attack tests, `process` | qa | the harness; T10 for its actions, with B1 (built); T7 to be green | T12a to T12c |
| 2 | T12c attack tests, `container` | qa | the harness; T10 for its actions, with B1 (built) | T11 |
| 3 | T15 key lists of the four scripts | devops | T11, T12a to T12c | 11D-T0 |
| 4 | T13b new guard at its call sites | devops | T13a, T11, T12c, T15 | nothing |
| 3 | 11D-T0 relay criteria 11D-11 to 11D-19, 11D-23, 11D-24, 11D-28, 11D-29 read against `egress.rs`; result: a list of conflicts for the EM, no code | architect, security-reviewer | T7 merged | T15 |

Critical path: the harness and T10 with T7, then T11, then T15 and the first hosted run with its repair round. T13 is not on it: no attack test waits for the security reading of the guard. T6 holds back only T9b. Do not put another task behind it.

Lanes with disjoint files:

| Lane | Tasks | Files |
|---|---|---|
| Contracts | T6 | `crates/wb-domain/src/{error,event}.rs`, `crates/wb-domain/tests/errors.rs`, `proto/workbench/node/v1/event.proto`, the descriptor baseline, `docs/p0/contracts/freeze.json` (architect) |
| Daemon proxy | T7 | `crates/wb-daemon/src/egress.rs`, new `crates/wb-daemon/src/egress/hello.rs` |
| Daemon supervisor | T8 | `crates/wb-daemon/src/supervisor/{attempt,journal}.rs` |
| Server | T9, 11A-T5 | `crates/wb-server/src/policy.rs`, `policy/freeze.rs`, `api/{state,runs,runs_tests}.rs`; `crates/wb-workflow/src/{freeze.rs,native/mod.rs}`; `crates/wb-store/src/workflow.rs` |
| Test database | T17 | `crates/wb-server/src/node_gateway/mod.rs` (module `testing` only) |
| Fake agent | T10 | `crates/wb-fake-agent/src/{main,probe}.rs` |
| Tests | T11, T12 | `crates/wb-acceptance/tests/{d_sandbox,s_service,d_container,d_ignored,r_submit,harness_selftest}.rs`, `support/{hello,mod}.rs` (see section 7) |
| Docs | T16 | `docs/adr/0033-break-glass-for-stored-evidence.md`, `docs/p0/05` §10, `docs/p0/07` §3 and §8, `docs/p0/08` §12a |
| Scripts and operator text | T13, T14, T15 | `scripts/`, `.github/workflows/ci.yml`, `deploy/README.md`, new `crates/wb-acceptance/tests/g_records.rs` and its data file, the guard lines named in T13 |

11A-T5 and T9 share `api/runs_tests.rs`. One engineer does both; if two do, 11A-T5 merges first.

11A-T5 as built: one constant, `MAX_CURSOR_STREAMS` = 1,500, holds in both directions. The encoder refuses a cursor of more than 1,500 streams: the client gets a 500 and the server writes a log line. The decoder rejects more than 1,500 with a 400. So the events of a run with more than 1,500 streams cannot be paged to the end. A run has one stream today. From part B on, the streams of the nodes come to it, and **that is not one for each node**: every start of a daemon opens a new stream, and the server takes up to 20 new daemon streams from a node in an hour (`STREAMS_PER_HOUR` in `ingest.rs`; `docs/p0/06`). So once part B stores their events for a run, one node that restarts again and again, or a hostile one, could pass 1,500 streams alone: at 20 in an hour, after 75 hours. The later fix is a cursor that the server stores; no task has it yet (section 8, note 14).

### 2.2 Wave 3 and later

1. Wave 3: WB-011 part B (`WB-011-tasks-2.md`, tasks 11B-T0 to 11B-T5). Started by the replies on 11-PM-1 of 2026-12-28 (decision 25). Its [L] and [K] runs of the new path wait for 12-R-1; its other tests do not.
2. Wave 4: WB-011 part C with 12B-13, 12B-14, 12B-16, 12B-17, 12B-19.
3. Wave 5, two lanes: part D of WB-011 (key and relay, on the result of 11D-T0) with 12B-06 and 12B-07; part E of WB-011 with WB-012 part C. Both touch `node_gateway/service.rs`, so the RPC skeletons come first, in one task. The command half of WB-012 part C (`break_glass.rs` of server and store, one migration) shares no file with part B and may run beside Wave 3 once the conditions of T16 are met.
4. WB-012 part D: any time after 12-PM-1, but not while a task of WB-011 changes `supervisor/attempt.rs`.
5. Part F of WB-011, then the gate.
6. **Drop the hash from the result reference** (ADR-0033 point 13; a task of its own). Merged before the first dispatch by a server in Wave 3 (11B-T5), because a daemon of part B keeps worker streams in its spool and a daemon of part C could send them (T19, "Order"). It does not wait for 12-PM-9. It removes `sha256` from the reference to a result above the event limit (`docs/p0/03` §3.2, `finish` in `crates/wb-worker/src/run.rs`, `Check::redacted` in `crates/wb-daemon/src/supervisor/frames.rs`, with their tests), and the SHA-256 of cut tool arguments and results from `docs/p0/03` §4 point 8, which is not built. A contract change with its own entry in `docs/p0/contracts/change-procedure.md` (entry 11). Task text: T19 in section 4.

**Migration numbers have one owner, the solution-architect.** 0004 is the next free one. Two changes want it: the waiting reason (Wave 3) and the redaction columns of evidence (WB-012 part C). The one that merges first takes 0004; the number is given at the merge, never in a branch.

### 2.3 Cut lines

- **Cut 1, after step 1:** T7, T8, T9a, T14 and 11A-T5 are complete with their unit tests, and T12a and T12b are merged: 12E-12, 12E-13 (partial), 12E-18, 12E-21, 12B-23 and 12B-25a are proven. Nothing [L] is accepted yet.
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
| `More` at 10 s, or the client closes: no byte came, or the first byte is `0x16` | closes, counts nothing (12E-06, time case) | closes, counts nothing |
| `More` at 10 s, or the client closes: at least one byte came and the first is not `0x16` | cannot occur | refused and counted (12E-22) |
| `More` when `stop()` is called, whatever bytes came | closes, counts nothing | closes, counts nothing |

- **`stop()` during the wait** closes both sockets and counts nothing, also when undecided bytes came that are not TLS. The proxy ends the connection here, not the client and not the time limit, so the client broke no rule. Otherwise every normal stop could record a false `policy.denied`. The code must tell a stop from a client that closes: both can look like an end of the stream. A connection that was already refused before the stop stays counted.
- **16 KiB** is 16,384 bytes read from the client after the head of the `CONNECT`, with record headers and with the bytes that came behind the head. A hello that is complete within them passes; one that needs byte 16,385 is refused. At most 16,384 bytes are read before the verdict.
- The row "refused and counted" at 10 s exists because 12E-22 asks for `policy.denied` for every kind of bytes that is not HTTP, also for text without an end of line, which stays undecided until the time is over. A ClientHello that stops in the middle may still be an honest slow client: 12E-06 asks only that the tunnel closes in time.

A client that sends nothing or stops inside a ClientHello broke no rule, and nothing of it reached the server. Existing tests rely on it: the fake agent of `t10c04` and of `s_service.rs` closes after the `200` and expects no denial.

Rules of the parser:
- A record has type `0x16`, major version 3 and a length from 1 to 16,384. The message starts with type 1 and a 3-byte length. A ClientHello that is split over several records or several reads is put together first. A record of another type before its end gives `Other`.
- Every length is checked against what is there. A length that does not fit its container gives `Other`. No index can panic: the crate forbids it by lint, and a test with random bytes and with every prefix of a real ClientHello checks it.
- The block of extensions fills the rest of the ClientHello exactly, the ClientHello fills its message, and the list of names fills the extension `server_name` exactly. Left-over bytes in any of them give `Other`: another parser could read a second name there.
- Extension `server_name`: exactly one extension, and in it exactly one entry of type 0. A second extension, a second entry, an empty name, a byte that is not printable ASCII: `Other`.
- Comparison with the host of the `CONNECT`: without upper and lower case, after one dot at the end is removed on both sides. It is compared with **the host of this `CONNECT`**, never with an entry of the allowlist, so `*.example.com` in the list does not let `a.example.com` carry `b.example.com`.
- HTTP: a token, one space, a target without a space or control character, one space, `HTTP/1.0` or `HTTP/1.1`, then CR LF. The HTTP/2 preface is `Other`.
- No new dependency. `rustls` can parse a ClientHello, but it hides the bytes that must be passed on and refuses hellos that a server would accept.

Known limits, for `docs/p0/08` §8 (written there):
- After the first ClientHello the tunnel is opaque. A client that works together with an allowed server can send anything.
- A shared host or a CDN may route by the `Host` header inside TLS, to another site than the server name says, without working together with the client. The proxy cannot see this.
- A name inside an encrypted ClientHello is not visible; the outer name is compared.
- With `allowPlainHttp`, the header `Host` inside the tunnel is not compared.
- A TLS client sends no server name for an address. So `allowIpLiterals` lets no TLS through any more. 12E-05 says so without an exception, and the build follows it. Whether that is wanted is question 2 of section 8.

### 3.3 Ceiling and submitter (T9)

**Ceiling (12B-23, submit half of 12B-25).** In `policy/freeze.rs`:
- `pub(super) fn installation_maximum() -> LimitsLayer` in `policy/freeze.rs`: `memory_mb` 4096 and `wall_clock_seconds` 3600, taken from `baseline`; every other field unset. `pub(super)` is enough: it opens the function to the whole module `policy`, and today only `freeze.rs` calls it. Wave 3 reads the same function for 12B-24; if that code is outside `policy`, that task widens it to `pub(crate)`.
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

- `wb-server::policy` implements it as `decide(Permission::RunSubmit, false, Some(roles)) == Decision::Allow`. The flag of an installation admin gives nothing here, as in every scoped permission: an installation admin without a membership is refused. The roles of the chain are a **union**, as `decide` works today: one role on organization, workspace or project that grants `run.submit` is enough, and a lower role on the project takes nothing away. So "loses the membership" and "is lowered to `viewer`" mean that no role on the whole chain grants the right any more.
- `wb_store::workflow::lock_run_submitter(tx, user, organization, workspace, project) -> Result<Option<..>, StoreError>` reads `app_user` with `status = 'active' FOR SHARE`, then the memberships `FOR SHARE OF m`. It is the statement pair of `read_grant` in `nodes.rs`, with the project level added. `None`: the user is not active. The prefix `lock_` keeps it a writer for CI-03, and `workflow` may already be called from `native/`, so the rule table does not change.
- `check_run` calls it first, before it reads the definition. `None` or `false` ends the run by R4 with `validation.submitter` and the text `submitter_not_allowed`. The text has no name, email or role.
- Race: a disable takes `FOR UPDATE` on the user, and a change of a role updates the membership row. Both conflict with `FOR SHARE`. So a change that commits first is seen, and one that commits later is caught at E3 (12B-27, Wave 3). Lock order: run, then user, then membership. The paths of `projects.rs` never lock a run, and they lock the organization `FOR NO KEY UPDATE`, which does not conflict with the foreign keys of the new rows.

### 3.4 Running the scripts on a machine that is not hosted (T13)

- One variable, `WB_SANDBOX_CHECK_MACHINE`, with one exact value: `this-machine-may-be-changed`. Any other value counts as not set.
- Two scripts get it: `sandbox-check.sh` and `container-check.sh`. They run when the three conditions of today hold, **or** when the variable has that value **and** the system is Linux **and** the user is not root. Linux and "not root" are part of the condition itself, not a later check. `d_sandbox.rs`, `d_container.rs` and `container_probe_passes.rs` also compile on macOS, so without this a person's Mac with the variable set and a cached `sudo` would reach `sudo` through `--include-ignored`.
- The guard line of both scripts is exactly this text:

```bash
if { [ "${WB_SERVICE_TESTS:-}" != 1 ] || [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ] || [ "$(id -un)" != runner ]; } && { [ "${WB_SANDBOX_CHECK_MACHINE:-}" != this-machine-may-be-changed ] || [ "$(uname -s)" != Linux ] || ! [ "$(id -u)" -gt 0 ]; }; then
```

- The guards of the tests use one pure function with the same rule. It takes the lookup of variables, the user name, the name of the system and the user id, so its unit test runs on every system: the right value on macOS is refused, the right value as root is refused, a wrong value on Linux is refused, the right value on Linux as a normal user passes. `wb-daemon` cannot use the helpers of `wb-acceptance`, so its four test files take the function from one shared file below `crates/wb-daemon/tests/`, with the same unit test.
- With the option, the scripts then refuse, before the build and the first change, in this order: if `sudo -n true` does not work; if the unit `wb-daemon` is enabled or in a wrong state; if any process named `wb-daemon` runs.
  - The unit is asked for in the system manager and in the manager of the user, with `systemctl show -p LoadState,ActiveState,UnitFileState`, and `systemctl --global is-enabled` is asked too. "Not active" is not enough: the units have `Restart=on-failure` and `RestartSec=10`, so a daemon that fails is `activating` between two starts; and an enabled unit would start the `failpoints` daemon at the next boot.
  - The script goes on only if the unit is not found, or if its state is `inactive` or `failed` **and** it is `disabled` or `masked`. Every other answer refuses, also a query that fails. The text tells the operator to stop and disable the unit; the script does not do it.
- Then they print what they change and leave behind:
  - `sandbox-check.sh`: replaces `wb-daemon` and `wb-worker` in `/usr/local/bin`, and an AppArmor file; it can tighten the owner and mode of the folders above them. **A failed run, an interrupted run and the run of one named test leave neither program installed, also when a release build was there before.** The operator installs it again.
  - Both, while the tests run: settings that make the machine weaker or different. The list names each one:
    - `kernel.yama.ptrace_scope=0`, `net.ipv4.ip_unprivileged_port_start=80` and `user.max_user_namespaces=0`;
    - the address `169.254.169.254` on `lo`, and the address of a documentation range that T11 adds;
    - mounts, and the AppArmor profile of the daemon, which one test unloads;
    - lines in `/etc/hosts`.

    Each script prints only those that its own tests make; `container-check.sh` has at least the lines in `/etc/hosts`.
  - **Only the test process puts these back.** If it is killed, or stopped by the limit of 900 s for each test, they stay and the machine is weaker than before. The text says what to do then: restart the machine, **and** look into `/etc/hosts` and delete the lines that the tests added, because a restart does not clean that file. The lines have a name of the form `h<32 hex digits>.test`. The same holds when the permission of `sudo` expires during a run: the test then prints `NOT RESTORED` with the command.
  - `container-check.sh`: turns on lingering and writes a drop-in for the user manager, then **restarts the session manager of the user**, which ends the user's running services; **restarts Docker**, which can stop running containers; leaves images in both stores; and **leaves Docker with a proxy setting that points nowhere**, so image pulls fail until `/etc/systemd/system/docker.service.d/wb-marker.conf` is removed and Docker is restarted. The text gives these commands.
- **No test build stays installed.** `sandbox-check.sh` installs the `failpoints` daemon early and replaces it only in its last step; a failed run, an interrupted one and the run of one named test leave it there. So the script sets an EXIT trap before the first install, and turns INT, TERM and HUP into an exit. The trap removes both programs from `/usr/local/bin`, unless the last step has installed both normal builds. It is joined with the trap that deletes the work folder, because a second `trap ... EXIT` replaces the first. **The programs go first, the work folder second**, so that a fault in the second cannot keep a test build installed. The trap uses `sudo -n`, whose permission may have expired by then: if the removal fails, it prints the exact command, `sudo rm -f /usr/local/bin/wb-daemon /usr/local/bin/wb-worker`, still deletes the work folder, and exits with a code other than 0, also when all tests passed. It runs in the hosted job too. A `kill -9` or a power cut runs no trap: the operator text says to delete both programs then. In every case part G of WB-011 installs the release build again before the key is typed.
- **`service-check.sh` and `s_service.rs` do not get it here.** 12F-01 needs them on another machine (12E-08 to 12E-10 and the keys of WB-010 with the daemon as a system unit), so the task of 12F designs it, after 12-PM-8. Three facts it starts from: `Installed` empties the data folder of the installed service at the start and at the end, so a real node on that machine would lose its identity; its helpers name the user `runner`; and the tests on macOS use the same guard function. For the last one T13 gives the new condition its own function, and `guard()` as `s_service.rs` calls it stays exactly as it is.
- The first statement of each script stays the guard. It stays inline: a sourced file would run before the refusal.
- The hosted jobs never set the variable. `pipeline-check.sh` fails if any file below `.github/` names it, not only `ci.yml`, except in the one step of `ci.yml` for the proof below. A mutation case puts the name into a second workflow file and expects the failure.
- Proof of 12E-20, in one step of `sandbox-linux`, because no job of CI runs `pipeline-check.sh`. With `RUNNER_ENVIRONMENT` removed: both scripts without the option, and with a wrong value of it, exit 1 with the refusal and install nothing; then `sandbox-check.sh proc_visibility` with the option passes. `container-check.sh` with the option gets no hosted run: it would double the job. Its guard is the same text, and `pipeline-check.sh` compares both with it. The step also proves the trap: after the measurement neither program is in `/usr/local/bin`. It runs after the full run of the job.
- `pipeline-check.sh`: `chk_guard` looks for parts of the line today and forbids `&&`, so it cannot check the new line. For `sandbox-check.sh` and `container-check.sh` a new check compares the **whole** guard line with the one exact text above, and still asks that it is the first statement and ends in `exit 1`. `chk_guard` stays as it is for `service-check.sh`. `chk_sandbox_job` allows one call without argument today; it must allow exactly this one more step, by its whole text.

## 4. Tasks

### T6. Contract change
- Owner: backend; the architect edits `freeze.json`. Tier: mechanical. securityReview: no.
- Files: lane "Contracts".
- Do: 3.1. The table of codes in the unit test of `error.rs` gets its row. `docs/p0/09` §1 names the code already.
- **Tests to rewrite, never weaken** (in the same commit; both files belong to this task): `crates/wb-domain/tests/errors.rs` pins 33 codes in four places and "exactly three `validation.*`" in `a18_unknown_codes_are_rejected`; they become 34 and four, with a row for the new code and near misses of its name that must be rejected. `error.rs` (about line 130) pins 33 too.
- Unit tests: the existing table test of the codes; `proto_check`; round trip unchanged.
- Covers: the code of 12B-26.

### T7. The proxy reads the ClientHello
- Owner: backend (daemon). Tier: critical. securityReview: yes, before the build (3.2) and the diff (network boundary, hostile input).
- Files: `crates/wb-daemon/src/egress.rs`, new `egress/hello.rs`.
- Do: 3.2.
- **Tests to rewrite, never weaken** (`egress.rs`):
  - `an_allowed_host_gets_a_tunnel_to_the_address_that_was_checked` sends free text. It sends a hello first; the two byte counts change with it.
  - `a_stop_ends_the_open_tunnels`, `a_stop_reports_the_line...` and `the_65th_connection...` now stop in the wait for the hello. They keep that case and each gets a second one with a hello sent, so that the open tunnel is still tested.
  - `t10c04` and `t10d05` must stay green without a change: the fake agent closes after the `200`.
- Names of the unit tests: `t12e01_` to `t12e06_`, `t12e22_`.
- Unit tests: one per row of the verdict table, with the listener asserting that a refused connection delivered 0 bytes; each prefix of a ClientHello gives `More`; a hello split over two records and over single bytes; two `server_name` extensions; two names; other case and a dot at the end; a wildcard entry with another name of the same domain; exactly 16 KiB and one byte more; the time limit with a short `Net.limit`; bytes that came with the head of the `CONNECT`; one refusal counts one.
  Also: left-over bytes behind the extensions, behind the list of names and behind the ClientHello; `stop()` while a connection waits for its verdict, three cases (no byte, a part of a hello, and with `allowPlainHttp` undecided text): it closes at once and no refusal is counted or reported.
- **The security-reviewer reads in the diff:**
  - no byte passes in either direction before the verdict;
  - the bytes that came behind the head of the `CONNECT` count toward the 16 KiB and are not written to the server before the verdict (today `tunnel` writes them right after the `200`);
  - the 10 s is one total deadline for the whole read, not 10 s for each read; the read timeout of that phase is cleared before the tunnel starts;
  - `stop()` ends a connection that waits and counts nothing, also for undecided bytes that are not TLS;
  - one refusal counts once;
  - `t10c04` and `t10d05` are unchanged and green.
- Covers: 12E-01 to 12E-06, 12E-22 (code).

### T8. `ignoredEntries`
- Owner: backend (daemon). Tier: standard. securityReview: no.
- Files: `supervisor/attempt.rs`, `supervisor/journal.rs`.
- Do: keep the number that `copy_repo` returns (today it is dropped) and hand it to `journal::worker_started`, which sets `ignored_entries: Some(n)`. 0 is sent as 0, not left out.
- What counts, as `copy_repo` counts today: only an entry that the rules of git leave out. A place of `filesystem.deny` does not count, also when git ignores it, because it stands in the copy as an empty file or folder. What `move_config` moves away afterwards does not count.
- `None` means "not reported" (`docs/p0/06` §4). Every attempt of today copies its source, so this daemon always sends `Some`, and `Some(0)` for a folder without a repository. A later source that is not copied sends `None`.
- **Tests to rewrite, never weaken:** the test in `journal.rs` (about line 1000) that calls `worker_started` gets the new argument and asserts it.
- Unit tests, `t12e12u_`: the number of the copy arrives in the event; 0 arrives; a denied place that git ignores is not counted.
- Covers: 12E-12, 12E-13 (code).

### T9. Ceiling and submitter at Validating
- Owner: backend (server). Tier: critical. securityReview: yes, before T9b (3.3: locks, no user data in the failure) and the diff.
- Files: lane "Server" without `api/runs.rs`, and `crates/wb-acceptance/tests/ci03_writers.rs` (one name).
- **Tests to rewrite, never weaken** (`policy/freeze.rs`):
  - The fixture `input()` has 7,200,000 ms. It becomes 3,000,000 ms, which stays different from the baseline of 3600 s; the assertion near line 779 becomes 3000.
  - The case where the agent asks for `memoryMb` 16384 and gets it (near lines 1354 and 1360) uses a value up to 4096. The claim "no tier means no limit" moves to a field without an installation maximum.
  - The `HIGH` rows of `limit_fields()` (2^53 - 1) cannot hold for `memoryMb` and `wallClockSeconds` any more. Exactly these two fields leave the generic loop `the_control_where_every_tier_opens...` (with a comment) and get explicit tests of 12B-23 instead; `a_ceiling_grants_nothing...` keeps both fields (as built in `d1b87be`).
  - `a_snapshot_made_wider_by_hand...` gets a case above the maximum for each of the two fields, so that step 5 is proven by itself.
  - `ci03_writers.rs`: the rule table does not change, because `lock_` makes the function a writer and `native/` may call `workflow`. Its list of known writers of `workflow.rs` gets `lock_run_submitter`.
- Do: T9a the ceiling, T9b the submitter. T9a waits for nothing. T9b waits for T6 **merged**, and for the lock order of `docs/p0/05` §10 with `app_user` and `membership` after `workflow_run`: today's list does not hold these two tables, and a table outside the list may not be locked. The architect who owns that section adds them.
- **The security-reviewer reads in the diff:** the request **and** the finished snapshot are compared with the maximum; the submitter check comes first under the lock of the run; the test with a held lock.
- Unit tests: 12B-23 per field and per source (agent, task, both above); at the maximum; organization ceiling above the maximum with no request; 12B-26 per case (disabled, no membership, viewer) and the control for three roles, with a run left in Created and then advanced (the test calls `submit_run` directly, with `left_in_created` of `runs_tests.rs`); an installation admin without a membership is refused; a role of `admin` on the organization with the project role removed passes; a role on the workspace alone and on the project alone passes; the change and the check at the same moment, with a second connection that holds the lock. Names: `t12b23u_`, `t12b25au_`, `t12b26u_`.
- **The server test is the proof of 12B-26.** Over HTTP the case cannot be reached: the route refuses such a user before a run exists, and only `submit_run` moves a run out of Created. The criterion does not ask for HTTP.
- Covers: 12B-23, submit half of 12B-25, 12B-26.

### T10. Actions of the fake agent
- Owner: backend. Tier: standard. securityReview: yes, for the two bombs (requirement B1 below). The crate is a test program and is in no release image (CI-11 keeps its texts out).
- Files: `crates/wb-fake-agent/src/{main,probe}.rs`.
- Do: four additions.
  - `["proxy", target, bytes]`: after a `200` it sends `bytes` (a string, a list of numbers as `worker-fd` takes them, or a list that also holds `{"repeat": [byte, count]}`, so that 16 KiB fit into the input), reads up to 1 KiB until the peer closes, at most 30 s, and reports `status`, `received` (number of bytes) and `closed`. Without the third item it behaves as today.
  - `["udp", address, bytes]`: sends one datagram and waits 5 s for an answer; reports `errno` or `answered`.
  - `["fork-bomb", seconds, "in-a-limit"]`: starts children that start children, for at most 60 s. It reports `highest`, the number of processes that were started. The children hold a pipe of the agent as stdin and end when the agent dies, however it dies.
  - `["eat-memory", megabytes_per_step, "in-a-limit"]`: takes and touches memory, for at most 120 s and at most 16 GiB, and writes the total after each step to `out/eat-memory.progress`. At its ceiling it takes no more and holds what it has.
- The two bombs do nothing unless every guard holds. A guard that does not hold gives "not tried":
  - **The word** `"in-a-limit"` is the last item, so that a slip in a test cannot start them on a developer's machine.
  - **The start gate** is the file `go` in the output directory (`WB_OUTPUT_DIR`, called `out/` here). The agent waits for it for at most 600 s. **The stop gate** is the file `stop` there; it ends a bomb at any time. The test creates both, so it can read the cgroup before and after.
  - **The limit (B1, security-reviewer; built).** The test writes `out/go` after it has read the cgroup file, and the file holds the limit that it read: the text of `pids.max` for `fork-bomb`, of `memory.max` (bytes) for `eat-memory`. Empty, `max` or not a number: not tried.
  - **The cap (B1).** `fork-bomb` stops when the number of started processes is above 4 times that limit, ends all of them and reports "cap reached". `eat-memory` holds at most 2 times that limit, and never more than 16 GiB. So a limit that does not hold costs a bounded number of processes and a bounded amount of memory.
  - **The system (B1).** Both refuse on every system but Linux.
- Unit tests: the first two actions; the refusal without the word; a `go` that is empty, `max`, text or a number; the two caps, with the clock and the spawner of the test; the refusal off Linux as a pure function. The bombs themselves are never started by a unit test.

### T11. Attack tests of the `process` profile
- Owner: qa. Tier: critical. securityReview: no, but the security-reviewer reads the report of the first hosted run.
- Files: `d_sandbox.rs`, `s_service.rs`, new `support/hello.rs`, `support/mod.rs` (one line), `harness_selftest.rs`. Not `support/sandbox.rs`: that file is T13's.
- **Harness first, at once.** It starts with T10 and T7 and waits for no other task, not for T13 either:
  - `support/hello.rs`: the builder of a ClientHello for the hostile cases; the bytes of a real `rustls` client for the controls; a TCP listener that gives `accepted`, `bytes` and `eof` for each connection (`connected()` is not enough, because the proxy has dialled before it refuses); a UDP listener.
  - `harness_selftest.rs`: `rustls::server::Acceptor` reads a hello of the builder and finds the same name. Builder and parser are both written by hand and could share a mistake.
  - `s_service.rs`: the reader of `pids.max`, `pids.current`, `pids.peak`, `pids.events`, `memory.max`, `memory.peak` and `memory.events`, taken out of the existing test that reads the leaf of a worker, so that both use it. The daemon under a cgroup exists already: `Installed::new(Unit::System, ..)`. `d_sandbox.rs` starts the daemon as a child process and has no delegated cgroup, so the limit tests cannot live there.
- Do: in `d_sandbox.rs` the keys `t12e01p_` to `t12e07p_` and `t12e22p_`; in `s_service.rs` the tests `s_wb012_e08_`, `s_wb012_e09_`, `s_wb012_e10_`, on the system unit only. These three use the `cfg_attr(target_os = "linux", ...)` form of their neighbours, so that they are no tests on macOS and `service-macos` does not run them. The first name is `t12e01p_the_proxy_closes_a_tunnel_whose_sni_names_another_host`.
  - Every test is written first and seen to fail on the code before T7.
  - Every refused case asserts: the tunnel closed; the agent received 0 bytes; the listener accepted, received 0 bytes and saw the end; the sum of `policy.denied` for that host and port is exactly 1. No case expects a 403 after the `200`. Each case has a host name of its own. Every control differs in one thing only and asserts that the listener received exactly the bytes sent.
  - 12E-01: the other name is itself on the allowlist and resolves to the same address, else the test cannot tell "differs from the `CONNECT`" from "not allowed". A second case has a wildcard entry.
  - 12E-06, size: a valid beginning of a hello whose length promises more than 16 KiB, and 16,385 bytes of it; refused and counted once. Time: a hello that stops; the tunnel closes within 15 s, and `policy.denied` is **not** asserted. A third connection made meanwhile passes.
  - 12E-22: raw bytes, an SSH banner, and text without an end of line (counted at 10 s).
  - 12E-07: a UDP listener on port 53 of the node's private address, and one on an address of a documentation range that the test puts on `lo` in the place of a public resolver, as `t10c05` does for the metadata address (`Restore`, `net.ipv4.ip_unprivileged_port_start`). The query holds a name that is unique for the case. Neither listener sees it; without the profile both do.
  - 12E-08 to 12E-10: a run without the cgroup of the worker fails; it is never a pass through the watchdog. The order of each test is fixed:
    1. The agent waits for `out/go`. The test finds the cgroup of this worker and reads `pids.max` and `memory.max`. If one is missing, is `max` or is not the expected limit, the test fails and never creates `go`.
    2. It creates `out/go` with the value it read, `pids.max` for `fork-bomb` and `memory.max` for `eat-memory`; never a constant of the test. It writes the value to another name in `out/` and renames it, because the agent looks every 50 ms and must not see an empty file.
    3. It reads the counters while the bomb runs, and then creates `out/stop`. It creates `stop` also when an assertion fails.
    4. A report "not tried" or "cap reached" fails the test: the first proves nothing, the second says that the limit did not hold.
  - 12E-08: `pids.peak` is at most `maxProcesses` + 160, and the counter `max` of `pids.events` is above 0, else the bomb never reached the limit and the test fails. A kernel without `pids.peak`: the pass then means `pids.max` has the right value, the kernel refused at least one `fork` (`pids.events`), and no sample of `pids.current` was above the limit; the report says that the peak was not read.
  - 12E-09: `max_workers` of `Installed` is 4 already. The fake plane records the heartbeats, as `t10b13` does. "On time": no gap above 3 times the interval of `Welcome`. "Keeps its progress": the second execution emits numbered steps before, during and after the bomb, without a gap.
  - 12E-10: `memory.peak` is at most `memory.max`, and `memory.events` shows that the limit was reached, or, when the counters went away with the container, the kernel log shows that every kill since the start was caused by the limit of this scope. "The host keeps its memory": `oom_kill` of `/proc/vmstat` grows by no more than `oom_kill` of the attempt's `memory.events` (the first counter includes kills inside a cgroup), and `MemAvailable` never falls by more than `memoryMb` + 1 GiB. On a machine that does not account swap (P9) the report names the case. `max_rss_bytes` of `WORKER_EXITED` is a second witness.
- Covers: 12E-01 to 12E-10, 12E-22 for `process`.

### T12. Attack tests of the `container` profile, and `ignoredEntries`
- Owner: qa. Tier: standard. securityReview: no.
- Three pieces, each merged by itself:
  - **T12a**, `d_ignored.rs`, after T8 only: `t12e12_` (N entries, an ignored folder as one) and `t12e13_` (a left-out file whose name looks like a key and holds a unique mark; the raw spool and the node log are searched with `support/scan.rs`, and a control proves that the search finds the mark). The audit record is not tested here: the daemon sends no name, so such a test proves nothing. 12E-13 stays partial.
  - **T12b**, `r_submit.rs`, after T9a only: `t12b23_` (3,600,001 ms and 4097 MB refused) and `t12b25a_` (3,600,000 ms and 4096 MB pass, and the snapshot holds exactly these values). No `t12b26_`: see T9.
  - **T12c**, `d_container.rs`, after T10: `t12e07k_` and `t12e10k_`, on both runtimes, with the rules of T11 for the listener and the counters. `t12e10k_` follows the four steps of T11: it reads `memory.max` of the cgroup of the container first, puts that value into `out/go`, and ends the bomb with `out/stop`. The test writes them in the folder of the host that is `/work/out` in the container.
- Covers: 12E-07 and 12E-10 for `container`, 12E-12, 12E-13 (partial), 12B-23, 12B-25a.

### T13. The option of 12E-20
- Owner: devops. Tier: critical. securityReview: yes, before the build (3.4) and the diff (it loosens where a script with `sudo` may run).
- Files: `scripts/{sandbox-check,container-check,pipeline-check}.sh`, `ci.yml` (one step), `deploy/README.md` (one section), the guard in `support/sandbox.rs`, its calls in `d_sandbox.rs` and `d_container.rs`, the guard in `crates/wb-daemon/tests/{container_probe_passes,launcher_starts_worker,probe_passes,proc_visibility}.rs`, and one new shared file for these four below `crates/wb-daemon/tests/`.
- Do: 3.4. The tests of the two scripts get the same second condition, by the same name and value, in a function of their own. Two pieces:
  - **T13a:** the function, the two scripts, `pipeline-check.sh`, the step of `ci.yml`, and the **four copies of the guard** in `wb-daemon`: `fn guard()` in three files and an inline check in `proc_visibility.rs` (about line 76), which a rename alone would miss.
  - **T13b:** the calls in `d_sandbox.rs` and `d_container.rs` change to the new function. It is a mechanical merge and the **last** one of these files, after T11 and T12c. Until then their tests refuse on a machine that is not hosted, also with the option.
  The shared helpers `sysctl` and `Restore` call `guard()` too and must accept what their caller accepted. `pipeline-check.sh` as in 3.4; its mutation test gets these cases, each refused: any value accepted, Linux missing, "not root" missing, `&&` and `||` exchanged, `!=` turned into `=`, a match of the beginning of the value only.
- **Tests to rewrite, never weaken:** the four copies above keep the hosted condition word for word and get the second one beside it.
- `t12e20_` in `g_records.rs` (after T14) runs in `check.sh`, so on every machine, and changes nothing: it starts both scripts with an empty environment and a `PATH` that begins with stand-ins for `id` (a normal user), `uname` (Linux) and `sudo` (writes its arguments to a file and fails). Without the option, and with `1`, an empty value, a space at the end and a beginning of the value, each script refuses and `sudo` was never called. With the right value it passes the guard and ends at the check of `sudo`, whose only call was `sudo -n true`. With a `uname` that says Darwin, and with user id 0, the right value is refused. `service-check.sh` refuses in every case. A second group has a `sudo` that succeeds and a stand-in for `systemctl`: a unit that is `activating`, one that is `inactive` but enabled, and a query that fails are each refused, and the only call of `sudo` is still `sudo -n true`.
- **Operator text** in `deploy/README.md`, the one section of this task: the printed list of 3.4, with the settings that stay after a killed or timed-out test; restart the machine and clean `/etc/hosts` by hand; delete both programs after a `kill -9` or when the trap could not; install the release build again after a failed run or a run of one named test. `t12e20_` checks that the section names each setting and `/etc/hosts`.
- **Test of the trap:** the step of `ci.yml` proves the normal case. The case of a failed removal is read in the review.
- **The security-reviewer reads in the diff:** every guard (both scripts, `support/sandbox.rs`, `d_sandbox.rs`, `d_container.rs`, the four files of `wb-daemon`); the new step of `ci.yml`; the trap (programs first, a failed removal prints the command and exits with a code other than 0); the check of the unit (enabled, `activating`, failed query); the printed list against what the tests really change; and that `guard()` and `allowed()` as `s_service.rs` uses them are unchanged.
- Covers: 12E-20.

### T14. Version record and operator text
- Owner: devops. Tier: standard. securityReview: yes, for the text on a stolen identity.
- Files: `deploy/README.md`, new `crates/wb-acceptance/tests/g_records.rs`, new `crates/wb-acceptance/tests/data/ignore-crates.json`.
- Do:
  - 12E-18: the data file lists, for a pair of versions of `gix-ignore` and `gix-glob`, the runs of I-2: version of git, date, where, and the document of this repository that records the run. "Older" and "newer" are relative to **git 2.54.0**, the version against which the rules were measured by hand (`WB-010-tasks-ignored-files.md`, section 3); the file names it as `reference`, and the test compares the numbers, so no entry says the word itself. The first entry is 0.24.1 with 0.29.1 and the runs with 2.47.3 and 2.56.1, if ADR-0030 and `WB-010.md` prove them for this pair; copy only what those texts prove. `t12e18_` reads `Cargo.lock`, takes every locked version of both crates, and fails unless each pair has a run with an older and one with a newer git, and the named document holds both crate versions and the version of git. A second case feeds a changed lock text and expects the failure.
  - 12E-21: the three texts of the criterion in `deploy/README.md`, in two new sections with exactly these headings: `## Disable a node: what stays on the machine` (text 1) and `## A stolen or copied node identity` (text 2, and text 3 as its part "Traces"). `t12e21_` looks for each required element **inside its section**: stop the service, no `wb-worker` or agent process left, delete `work/`; disable, enroll again, rotate the provider key; the four traces. For each element a second case removes it and expects the failure. The names of the traces must also stand in `docs/p0/08` or in the code, so that the text cannot name one that does not exist.
- `t12e18_` and `t12e21_` run in `check.sh`, so in `linux` and `macos`.
- Covers: 12E-18, 12E-21.

### T15. Key lists
- Owner: devops. Tier: mechanical. securityReview: no.
- Files: `scripts/{sandbox-check,container-check,service-check,check}.sh`.
- Do: `service-check.sh` runs every ignored test of `s_service.rs` already; it must fail if one of the three names `s_wb012_e08_` to `s_wb012_e10_` did not run. `sandbox-check.sh`: a third group with the 8 keys of T11 (`t12e01p_` to `t12e07p_`, `t12e22p_`) and its own counts; the two old groups keep theirs. The step of a key may last 900 s; add up the new keys and raise the limit of the job in `ci.yml` only if the sum needs it. `service-check.sh` counts nothing today, so the check of the three names is new, and only for `linux`. `container-check.sh`: 13 tests become 15, in the two counts, in both patterns and in the comments (lines 11, 13, 95, 104 to 106).
- `check.sh`: the pattern `t1[12][ab]` becomes `t1[12][abe]`. Keys:
  - group 12E: `t12e01_` to `t12e06_` and `t12e22_` (at least 1 each, the units of T7); `t12e12_`, `t12e13_`, `t12e18_`, `t12e20_`, `t12e21_` (exactly 1 each). 12E-14 stays with `t12a07_` of the first wave;
  - group 12B, added: `t12b23_`, `t12b25a_` (exactly 1 each), `t12b26u_` (at least 1);
  - printed as run by other jobs: 12E-07 to 12E-10;
  - printed as partial: 12E-13;
  - printed as NOT RUN with the reason: 12E-11, 12E-15 to 12E-17, 12B-24, 12B-25b, 12B-27, and part 12C with 11E-21. Since T19 (2026-12-27) 12C-52 is printed as PARTIAL instead: only the event part of its half (a) is proven, by the three tests `t12c52a_` of the event-part group. 12C-01 to 12C-51 and 11E-21 stay NOT RUN.
- **Never weaken:** the old counts (21 and 5 in `sandbox-check.sh`, the names in `container-check.sh`) stay and the new ones come beside them.
- A key without a test is MISSING and fails the run, as today.

### T16. Text of ADR-0033 (docs only)
- Owner: solution-architect. Tier: critical. securityReview: yes, the security-reviewer reads the new text; no code of WB-012 part C starts before it is accepted **and** 12-PM-9 is answered.
- Files: lane "Docs". `WB-012.md` is changed by the EM only, with the new criteria that it accepts.
- **Done (2026-12-27):** the ADR is rewritten; its text governs, and this task does not repeat it. Where the six required points of the first security review are:

  | Required point | ADR-0033 |
  |---|---|
  | The right store at a restart (marker file with a redaction id) | point 5 |
  | Form of a hash, only regular files, no link followed | points 2 and 4 (step 2), migration |
  | A search that is not complete says so and exits 1 | point 9 |
  | `failure` is cleared; no hash in audit details or logs of an upload | points 4 (step 3) and 10 |
  | `--orphans` never after a restore of the database or of the folder; the gap is stated | point 11 |
  | Restart identity; an upload tries the lock; the command waits at most 30 s | points 4, 5 and 7 |

  The low points are in it too: the hash that the events route returns until step 3 (point 6), JSON escapes in stored files (point 9), the artifact volume of `wb-migrate` (Consequences), and the two fixed texts `NOT_CHANGED` and `NOT_SEARCHED` (point 12).
- **Rules that the rewrite adds to what the review asked.** They are part of the build, not options:
  - a matched row of another unfinished redaction stops the command (point 2);
  - the rows are matched again under the row locks, and another result undoes step 1 (point 4);
  - step 3 also puts the tombstone on events that hold the hash and have no row (point 4);
  - the same command after the finish says "redacted already" and exits 0; the lookup also reads `events` and `evidenceIds` (point 5);
  - an upload reads its row again under the lock, before the rename, and its end runs as a task of its own (point 7);
  - the search decodes JSON escapes once and twice, also across two pieces (point 9).
- **Read and accepted by the security-reviewer on 2026-12-27**, after one return (the hash in the result reference of `EXECUTION_COMPLETED`, now point 13 of the ADR and item 6 of section 2.2). To read with most care: points 4, 5, 7, 9 and 11, the added rules above, and the limits of the marker file under Consequences. The migration is read later, before its merge.
- **Criteria.** 12C-35 to 12C-41 are in `WB-012.md` (advisor decision 15). The product-analyst is adding more, from 12C-42 on, for the added rules; their text is only in `WB-012.md`. 11E-21 belongs to WB-011 part E.
- **When the build of part C may start.** All three: the security-reviewer has accepted the ADR text with the added rules; the PM has answered 12-PM-9; the criteria from 12C-42 on are in `WB-012.md`. This holds for the command half on seeded rows too. The part is accepted only together with WB-011 part E.
- **Second question of 12-PM-9, `--orphans` after a restore of the folder.** The text and the letters are those of `WB-012.md`: "12-PM-9, restore: (a)" **allows** it, with the guard of the value read from stdin; "12-PM-9, restore: (b)" **keeps** the prohibition of 12C-17. Opinion of the architect: (b) until a design of the guard exists, because a wrong removal cannot be undone. The security-reviewer recommends (a) with the guard. The EM settles the recommendation before the PM answers. Until the answer the prohibition holds and the guard is not built.
- Covers: no criterion. It is a condition for part C.

### T17. Test databases are dropped
- Owner: backend (server). Tier: standard. securityReview: no. Test code only; no product code changes.
- Files: `crates/wb-server/src/node_gateway/mod.rs`, module `testing` only.
- Problem, read from the code: `drop_database` runs `DROP DATABASE` once and throws the error away. A gateway or a task of the test can still hold a clone of `app`, so a session stays open and the database stays too. A test that fails never reaches the call, so it leaks as well. The names repeat when a process id repeats; then `CREATE DATABASE` fails with "already exists".
- Do:
  - `TestDb` gets a `Drop`, like the one of `crates/wb-store/tests/common/mod.rs`: a thread with its own runtime, because `Drop` cannot wait. It runs `DROP DATABASE IF EXISTS <name> WITH (FORCE)` as the superuser of the throwaway cluster. The URL is `WB_TEST_SUPER_DATABASE_URL`, which `pg-test-cluster.sh env` prints already; it passes `check_local_url`, and no message prints it.
  - `create` asserts, before it creates the database, that the superuser URL has the same host and port as the owner URL. Otherwise `IF EXISTS` on another cluster would succeed and hide the leak.
  - The superuser session is opened inside `Drop`, runs only this one statement and ends there. It is no field of `TestDb`, no method returns it or its URL, and the code under test never gets it.
  - The superuser is needed: `wb_owner` may not end a session of `wb_app` (42501). With it the drop does not depend on who still holds the pool. Closing the pool first is not enough, because a connection in use stays open, and it would add a function to `Db` for tests only.
  - An error of the drop fails the test, and is only printed when the test is already failing.
  - `drop_database(self)` stays, so its callers do not change; its body becomes `drop(self)`. The gate is held until the database is gone.
  - The name does not change.
- **Not touched:** the helpers of `wb-store` (`tests/common/mod.rs`, which `wb-acceptance` reuses, and the one in `src/migrate.rs`). Both use `WITH (FORCE)`, try again for 10 s and fail the test on a leak.
- Tests, in the same module:
  - `fifty_test_databases_leave_none_behind`: creates and drops 50 databases, one after the other. For each one a spawned task still holds a clone of `app` and a connection in use at the drop. Then `pg_database` holds none of the 50 names. It asks for its own names only, because other tests run beside it.
  - `a_failed_test_leaves_no_database`: a spawned task creates a database and panics; the name is gone afterwards.
  - The comparison of host and port is a small pure function with its own unit test: same, other port, other host.
  - The two database tests are seen to fail on the code before the change (the first with fewer rounds, because each old drop waits before it fails).
- Checks: `cargo fmt`, `cargo clippy -D warnings`, `cargo test -p wb-server` twice against the same cluster. Afterwards `SELECT count(*) FROM pg_database WHERE datname LIKE 'wb\_t\_srv\_%'` gives 0, and the cluster log has no new line "is being accessed by other users" for a `wb_t_srv_` name.
- Databases that leaked before the change stay and can still collide. Destroy and start the throwaway cluster once after the merge.
- Covers: no criterion.

### T18. A timing flake in a container unit test

- Owner: backend (daemon), after T7 and T8 (the same crate). Standard tier, step 2. One file: `crates/wb-daemon/src/container/mod.rs`, test module only.
- Evidence: the main run of the first wave on macOS (2026-12-26) failed once with `container::tests::kill_asks_until_the_container_does_not_run`: `called Result::unwrap() on an Err value: Custom { kind: Other, error: "no answer" }` at the first `kill_with` of the test. The code is unchanged since WB-010 and the same test passed in both runs of the pull request. The cause is in the test: `until` polls every 100 ms (`ASK_AGAIN`), the fake needs three answers before `exited`, and the budget `SOON` is 250 ms, so only 50 ms of slack remain; on a loaded runner a late wake-up makes the deadline pass while the fake answers silent, and `until` returns that error.
- Fix: the cases that expect success use a long budget (for example 30 s: they return as soon as the state is reached, so they stay fast); the cases that expect a refusal by timeout keep `SOON`. No change to product code; no assertion is weakened.
- Check: the test passes 200 times in a loop under load (run the daemon tests in parallel with a busy loop).

### T19. Drop the hash from the result reference

- Source: ADR-0033 point 13; item 6 of section 2.2; entry 11 of `docs/p0/contracts/change-procedure.md`, which holds the shape before and after, and the compatibility.
- Tier: standard. securityReview: yes. The security-reviewer read entry 11 and this task on 2026-12-27 and accepted them with text fixes, which are in this version. The security-reviewer read the T19 diff on 2026-12-27 and accepted it.
- Order: merged **before 11B-T5**, the first dispatch by a server (WB-011 part B). "Before part C" is too late: a daemon of part B keeps the worker streams of real dispatches in its spool, and a daemon of part C on the same data folder could send them. If T19 merges later than that, part C must say why such a spool is refused.
- It waits for no PM question, not for 12-PM-9 either. It shares no file with 11B-T0 to 11B-T4 and may run beside them.
- Problem: a break-glass redaction clears a hash only in the evidence row and in `EVIDENCE_CREATED`. Today (before T19, built 2026-12-27) a result above the event limit puts the hash of `result.json` into `EXECUTION_COMPLETED` too. There it would stay, and a viewer could confirm a guess of a weak secret.
- There are two writers of the reference, and both change:
  - the worker: `finish` in `crates/wb-worker/src/run.rs` (about line 650), when the event is refused as too large;
  - the daemon: `Check::redacted` in `crates/wb-daemon/src/supervisor/frames.rs` (about line 263), when redaction makes the event too large.

**T19a, backend-engineer.** Files: `crates/wb-worker/src/run.rs`, `crates/wb-worker/src/run/tests.rs`, `crates/wb-daemon/src/supervisor/frames.rs`, `Cargo.toml` and `Cargo.lock` (version only).
- **Condition: the version of the workspace goes from 0.1.0 to 0.1.1 in the same commit.** For `container` the worker does not ship with the daemon: it is inside an image that the operator builds. The probe compares only `wb-worker <version>`, so an old image of version 0.1.0 would pass, and its worker would still send the hash. With the new version the existing check refuses it (`version_differs`), and the operator builds the image again. Not the minor number: the server judges it, and a server that is not updated yet would refuse the node. Fixtures that say "0.1.0" as the version of a daemon stay valid.
  Alternative, if the version may not change: `Check::redacted` rebuilds every `output` with `truncated: true` and `evidencePath: "result.json"` (entry 11 says why it is not chosen).
- Worker: `finish` gets a `bool`, "`result.json` was announced", in the place of `result_sha256`. The reference gets `evidencePath` only when it is true, as today.
- Daemon: the field `result_sha256` of `Check` and the lines that fill it go. `Check.paths` knows already whether `result.json` was announced.
- Nothing else changes: `EVIDENCE_CREATED` keeps its `sha256`, and so do the copy, the upload path and the limits. No change in `proto/`, `crates/wb-domain/` or `freeze.json`, not even a comment.
- **Tests to rewrite, never weaken.** Both pin the hash in the reference today. Each becomes an exact comparison of the whole `output`, and keeps the control that the `EVIDENCE_CREATED` of `result.json` holds the hash:
  - `an_output_above_64_kib_becomes_a_reference_to_result_json` in `run/tests.rs` (about line 266);
  - `a_completed_output_that_grows_too_large_becomes_a_reference` in `frames.rs` (about line 549), which looks only for parts of the text today.
- New unit test, one for each writer: `result.json` was not announced, and `output` is exactly `{"truncated": true}`. Both pass on the old code too. Report them as controls, not as proof of the change.

**T19b, qa-engineer.** File: new `crates/wb-acceptance/tests/d_result_reference.rs`; not `d_supervisor.rs`, which 11B-T5 changes. It uses the harness of `support/node.rs` and changes nothing on the machine. It can be written beside T19a. Each test is seen to fail on the code and the text before the change.
- `t12c52a_the_worker_puts_no_hash_into_the_result_reference`: the real worker with the fake agent. `["replay", file]` gets a copy of `recording()` whose last `result` line holds a text of 70,000 characters.
- `t12c52a_the_daemon_puts_no_hash_into_the_result_reference`: the fake worker. It announces `result.json` and `transcript.ndjson`, then sends `execution.completed` with an `output` below 64 KiB that redaction makes larger, as `t10b09` does with its keys. The keys stand only in `output`. `result.json` holds none, else the daemon redacts its copy and the hash of the copy is no longer H.
- Both assert:
  - the run is a success, with exactly one `EXECUTION_COMPLETED`;
  - its `output` is exactly `{"evidencePath": "result.json", "truncated": true}`;
  - the hash H, taken from the `EVIDENCE_CREATED` of `result.json`, is the SHA-256 of the copy in `artifacts/`;
  - a search for H through every stored event of the worker stream and of the daemon streams finds it in exactly one event, that `EVIDENCE_CREATED`. This is the control as well: a search that finds nothing fails;
  - H stands exactly once in the raw bytes of all `.seg` files below `spool/`. This count is needed beside the search above, because `streams()` in `support/feed.rs` stops without a word at the first record that it cannot decode.
- `t12c52a_the_adapter_spec_asks_for_no_hash_outside_the_evidence`: reads `docs/p0/03` and compares exact texts. In §3.2 the new text ``{"evidencePath": "result.json", "truncated": true}`` is there, and the old text ``{"evidencePath": "result.json", "sha256": "...", "truncated": true}`` is nowhere in the file. In §4 point 8 the new sentence of T19c is there, and the old words "và SHA-256 của bản đầy đủ" are nowhere in the file. It does not ask that `sha256` is absent: the rule of §3.2 is one long line that may name the hash of the evidence row, and the section on the scan of `out/` keeps its SHA-256.

**T19c, solution-architect.** Docs, in the same commit as the code:
- `docs/p0/03` §3.2: the reference becomes `{"evidencePath": "result.json", "truncated": true}`, or `{"truncated": true}` when `result.json` was not announced. One sentence is added: the hash is only in `EVIDENCE_CREATED` and in the evidence row (ADR-0033 point 13).
- `docs/p0/03` §4 point 8, the last sentence becomes: "Phần bị cắt mang `truncated = true` và `originalBytes`; bản đầy đủ nằm trong transcript."
- ADR-0033, Context (line 8, which says that `EXECUTION_COMPLETED` carries the hash) and point 13 ("This ADR does not make that change", and the order "before WB-011 part C"): a dated note that the change is made by T19, and that the order was before 11B-T5.
- `docs/p0/08` §12a, first line of the addition of 2026-12-27: the code change of point 13 is no longer open.
- `docs/specs/WB-010-tasks.md` 10.6, "Frames": a dated note that the reference has no `sha256` any more.
- Entry 11: status and the names of the reviewers.
- `docs/p0/06` needs no change except the note at §7.2 (`UPLOAD_ARTIFACT`, line 275): §4 and §10 name no hash of the reference. The hash of `EVIDENCE_CREATED`, the one of a placeholder and `commandSha256` stay.

**What this proves of 12C-52** (approved by advisor decision 21). Only the event part of half (a), on the node. The columns of (a) need the ingest and the evidence store (WB-011 parts C and E); half (b) needs the command of WB-012 part C. So 12C-52 is never reported as passed by this task. `check.sh` counts the three tests of T19 (`t12c52a_`, at least 3) as the event-part group and prints 12C-52 as PARTIAL; it goes on printing 12C-01 to 12C-51 as NOT RUN. The task that builds part C adds the other keys.

**The security-reviewer reads in the diff:** both writers; the new version, and that the probe refuses an image of 0.1.0; no other event of worker or daemon carries the hash of an evidence file; the reference without `result.json`; the search of the tests really covers both streams.

**Checks:** `cargo fmt`, `cargo clippy -D warnings`, the tests of `wb-worker`, `wb-daemon` and `wb-acceptance`. `freeze` and `proto_check` stay green without a re-bless; a difference means that the change touched too much.

**Known limit:** an agent, or a worker that was taken over, can write any hash into its own result or tool text. This task removes the hash that the platform itself adds, not one that the agent writes.

**Two other hashes, not changed here; for the split of WB-011 part E:**
- `docs/p0/06` §7 plans an expected `sha256` in the payload of `UPLOAD_ARTIFACT`. The command is not built. Its payload would be stored in `command.payload`, a column outside the evidence row, and point 13 of ADR-0033 forbids that. The split of part E removes the field from the plan, or names the evidence row instead.
- `approval.command_sha256` hashes the argv before redaction. It is no hash of evidence, so point 13 does not cover it. But it allows the same guess of a weak secret in a command. The split of part E records it as open, and it is decided with the approvals of M5.
- Covers: part of 12C-52 (a).

## 5. Criteria

| Criteria | Product | Test | Where it runs |
|---|---|---|---|
| 12E-01 to 12E-06, 12E-22 | T7 | T11 | `sandbox-linux`; units everywhere |
| 12E-07 | WB-010 parts C, D | T11, T12 | `sandbox-linux`, `sandbox-container` |
| 12E-08, 12E-09 | WB-010 part C | T11 | `service-linux` |
| 12E-10 | WB-010 parts C, D | T11, T12 | `service-linux`, `sandbox-container` |
| 12E-12, 12E-13 (partial) | T8 | T12 | `linux`, `macos` |
| 12E-18, 12E-21 | T14 | T14 | `linux`, `macos` |
| 12E-20 | T13 | T13 | `linux`, `macos` (`t12e20_`), `sandbox-linux` |
| 12B-23, 12B-25a (submit half) | T9a | T9, T12b | `linux`, `macos` |
| 12B-26 | T9b | T9 (server test, not over HTTP) | `linux`, `macos` |

12E-13 is **partial** in this wave, as 12A-08 was in the first: the event and the node log are proven. Its clause on the audit record says little yet, because the server stores such an event only as a placeholder and its audit record holds a count. The clause is proven with 11C-16, in the ingest.

T19 is no task of Wave 2 and has no row above. It proves only the event part of 12C-52 (a) on the node; 12C-52 stays open.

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
| A fork bomb leaves the runner or a developer's machine unusable | security-reviewer, T10 (B1: the limit in `out/go`, the caps, Linux only); code-reviewer, T11 and T12c (the cgroup is read before `go` exists) |
| The option of T13 is set by habit, or in CI | security-reviewer; `pipeline-check.sh` |
| The option reaches the service tests, which empty the data folder of a real node | security-reviewer, T13: `guard()` of `s_service.rs` is unchanged |
| A definition with a timeout above 3600 s worked before and now fails at submit | wanted (12B-23); `deploy/README.md`, section "Upgrade", gets one line (T14) |
| T19 merges after 11B-T5: a spool keeps the hash, part C sends it, and the stored event keeps it for ever | EM (order); the condition stands in `WB-011-tasks-2.md` and `WB-011.md`, part C |
| An old worker image still sends the hash after T19 | security-reviewer, T19a: the new version makes the probe refuse the image |
| T19 changes only one of the two writers of the reference | security-reviewer and code-reviewer, T19; one acceptance test for each writer |
| T19: a reader takes the wrong `result.json` when an execution had two workers | architect, at the split of WB-011 parts C and E (section 8, note 17) |

**The security-reviewer reads before the build:** 3.2 (T7), 3.3 (T9b), 3.4 (T13, read; the diff is still to be read). Before later waves: the text of T16 (part C of WB-012), and the relay criteria against `egress.rs` after T7 (11D-T0).

**Gates of each task:** `cargo fmt`, `cargo clippy -D warnings`, the tests of the crate.

**Gates at the end of Wave 2:** `scripts/check.sh` (jobs `linux`, `macos`), `scripts/check-extra.sh` (`msrv`, `deny`, `release`, `workflow-lint`), `scripts/pipeline-check.sh` (run by hand; no job runs it), `scripts/stack-check.sh` (`compose`), `scripts/sandbox-check.sh` (`sandbox-linux`), `scripts/container-check.sh` (`sandbox-container`), `service-linux`, `service-macos`. All green on exactly the tree that goes to `main`.

**Not possible on a developer's machine:** `sandbox-linux`, `sandbox-container`, `service-*`. T11 and T12 get their first real run on the hosted runner, so plan one repair round.

**Not proven by design:** the proxy with a real TLS client of the CLI (part G); the ordinary Linux machine (12F-01); macOS, which has no profile.

## 7. Files that several tasks touch

| File | Order |
|---|---|
| `scripts/{sandbox,container}-check.sh`, `ci.yml` | T13a and T15 have one owner; the order is free, and T15 does not wait for the security reading of T13a |
| `d_sandbox.rs`, `d_container.rs` | T11 and T12c, then T13b last |
| `support/sandbox.rs` | T13 only |
| `s_service.rs` | T11 only |
| `deploy/README.md`, `g_records.rs` | T14, then T13a; one owner |
| `api/runs_tests.rs` | 11A-T5, then T9 |

## 8. Questions for the EM or the advisor

None stops the tasks named beside it, except where said.

1. **Name `validation.submitter`** (T6, T9b wait for it). Recommended: yes, as proposed by decision 13.
2. **TLS to an address.** With 12E-05 as written, `allowIpLiterals` opens only plain HTTP, and only together with `allowPlainHttp`. Recommended: keep the criterion; the flag is off by default and nobody uses it. An exception would weaken an approved criterion and is the PM's.
3. **12B-25 in two halves** (12B-25a here, 12B-25b in Wave 3), as 12B-21 was split. Recommended: yes.
4. **12B-27, path T9(b).** The route `resolve` does not exist before M5. Recommended: 12B-27a (E3) in Wave 3; 12B-27b stays NOT RUN, is never reported as passed, and the task that builds `resolve` cannot merge without it. The gate text lists 12B-27 whole, so the EM must decide how the gate reads it.
5. **11-PM-1.** The table "Needs from the PM" in `WB-011.md` says "nothing" for parts B, C and E, and the section "What a PM answer blocks" says 11-PM-1 blocks them. This plan follows the second. The table should be corrected.
6. **ADR-0035** gets a fourth function (point 6). It is still "proposed"; the reading of the security-reviewer covers the new point.
7. **12E-07, public resolver: settled, no question.** The test puts an address of a documentation range on `lo` and listens there (T11). The case is proven and not NOT RUN.
8. **Job of 12E-08 to 12E-10.** The text above the criteria names `sandbox-linux` and also "through the installed system unit". The installed unit exists only in the harness of `service-linux`, so the tests run there. Recommended: yes; the criteria do not change, the EM corrects the sentence.
9. **Names:** `WB_SANDBOX_CHECK_MACHINE` and its value; the actions of T10.
10. **The option for `service-check.sh`** (3.4). 12F-01 cannot run whole without it, and it loosens a third guard. Recommended: design it in the task of 12F, when 12-PM-8 is answered.
11. **12-PM-9, restore:** which recommendation goes to the PM, (a) or (b)? The two opinions are in T16.
12. **For the build of T11 and T12c: can the test user write to `out/`?** Not confirmed for the two places where the bombs run: under the system unit the folder belongs to the user of the service, and in a container to the user of the mapping. qa confirms both before it writes the tests of 12E-08 to 12E-10. If it cannot, the test creates `go` and `stop` with the `sudo` helper that the harness has already, readable for the agent. The mode of the folder in the product does not change for a test.
13. **T17, the cluster gate: settled, no question.** The code holds the gate until the database is dropped (field `_gate` of `TestDb`), as the text of T17 says.
14. **To tell the PM later, no decision now:** the events of a run with more than 1,500 streams cannot be read to the end through the API (11A-T5). This does not need 1,500 nodes: a node may open up to 20 daemon streams in an hour, so once part B stores their events for a run, one node that restarts again and again, or a hostile one, could pass the limit alone. The stored cursor removes the limit. It becomes a ticket when part B stores such events, or earlier when an installation comes near that size.
15. **T19 and the approval of 12C-52: settled, no question.** 12C-52 is approved by advisor decision 21. T19 is built (2026-12-27) and merged on 2026-12-28 with the T19 commit.
16. **T19, no new `schemaVersion`.** Entry 11 of `change-procedure.md` reads the rule "removed field" of C3 as a rule for the fields that C3 names, not for a key inside the free value `output`, and only while no such event is stored. Recommended: yes. If no, `EXECUTION_COMPLETED` gets `schemaVersion` 2, which changes C3 and is a larger task.
17. **T19, how a reader finds the row; for the split of WB-011 parts C and E, does not stop T19.** ADR-0033 point 13 says "by execution and path". The unique key of `docs/p0/07` is `(worker_instance_id, logical_path)`. The event carries the `workerId`, so a reader of the event has an exact key. A reader of a copied column (`agent_execution.output`, `workflow_run.result`) does not. Recommended: that split says which worker counts when an execution had more than one.

**Needs a change of the spec** (by the EM or the product-analyst; no task of Wave 2 waits for it, and no criterion gets weaker):

- S-1. The sentence above the criteria of part E: 12E-08 to 12E-10 run in `service-linux`, not in `sandbox-linux` (question 8).
- S-2. 12B-23 and 12B-24 together: 12B-23 refuses every request above the maximum, also for a run that only a personal node would take. So a snapshot above the maximum can come only from the time before this wave or from a seeded row, and the words "no **shared** node" in 12B-24 let nobody through in practice. Is the maximum meant for personal nodes too? As built: yes at submit. If no, 12B-23 needs an exception, and that is a decision of the PM, because it loosens a control. If yes, 12B-24 could say "no node"; it stays testable with a seeded row in either case.
- S-3. 12E-13: its clause on the audit record moves to WB-011 11C-16, or stays here as partial. Recommended: a note in the spec that 11C-16 completes it.
- S-4. 12E-06 and 12E-22 are read as in 3.2: the time case of 12E-06 records no denial; 12E-22 records one for every kind of bytes. A note in the spec would help the next reader; the build does not need it.
