# WB-003: task split

Spec: `docs/specs/WB-003.md`, approved by the PM on 2026-12-15 with every recommended default (PM-1 (a), PM-2 (b), PM-3 (b), PM-4 (a), T-1 to T-17). Written by solution-architect, 2026-12-15. Where this file differs from the spec, this file wins. Two differences: no type is added to `wb-domain`, because every `wb-domain` file is in the frozen C2 (the role function, the HTTP error codes and the secret wrappers live in `wb-server`); and the metrics are hand-written Prometheus text instead of the `prometheus` crate of T-10 (a), approved by the PM on 2026-12-16 (section 9 item 7). Updated 2026-12-15 with the W0 result: section 9 records each decision and its reason; the contracts of section 2 and the tasks of section 3 already read as decided. Updated again 2026-12-15 by task A-2 after part A was built: contract text that the code proved wrong is corrected in place with an "as built" or "corrected" note (2.3, 2.5, 2.6, 2.10, 2.14), section 3.1 records task status and the deviations, section 5 gains the new risks, and section 10 holds the review of part A. Updated again 2026-12-15 by the solution-architect with the EM's decisions after the part A reviews: section 10 lists the findings and their status; 2.1, 2.3, 2.8, 2.9, 2.10, 2.11, 2.15, section 5 and 6.7 carry dated notes. The 2.11 change was ratified by the PM on 2026-12-15, together with the acceptance of part A (`docs/specs/WB-003.md`, "Approval record"). Updated again 2026-12-15 by the solution-architect after the part B reviews: section 10.2 lists the findings, the EM's decisions and two proposals that wait for the PM (D-1, D-2); 2.5, 2.12, 2.13, 2.15, section 3.1 and section 5 carry dated notes. Updated again 2026-12-15 by the solution-architect after the PM's reply "duyệt hết, theo đề xuất của em và advisor": part B accepted at `a727b43`; D-1 and D-2 approved as amendments built after that acceptance; their binding design (EM and advisor) is in 10.2 and folded into 2.5, 2.9, 2.11, 2.14, 2.15, 2.16, section 3.1 and section 5; what remains for part C is listed in section 1. Updated again 2026-12-15 by the solution-architect after the security and code reviews of D-1 and D-2 (no critical or high finding): the EM's decisions are in the new table "Review of D-1 and D-2" at the end of 10.2 and folded into section 1, 2.5, 2.11, 2.16, section 3.1, section 5 and 6.7; the D-1 key-share check in `create_organization` is confirmed by the EM. Updated again 2026-12-15 by the solution-architect after part C was built (`9123667`) and reviewed, and D-1 and D-2 were committed (`fcd845f`): the new section 10.3 lists the findings of the part C reviews and the EM's decisions (fix wave in progress); section 1, 2.4, 2.5, 2.17, the B-14, Q-05 and D-01 blocks, section 3.1 and section 5 carry dated notes. Updated again 2026-12-15 by the solution-architect with the final state of the 10.3 fix wave (working tree, EM and QA reports): the architect's questions are answered, the three architect remarks of 10.3 are closed, the QA deviations are recorded with the architect's sign-off (section 3.1 items 25 to 30), and every 10.3 row reads "fixed in the working tree, check.sh rerun pending" until the EM reports the green rerun. Updated again 2026-12-15 by the solution-architect after the fix wave was committed (`737e0b6`), the EM's `scripts/check.sh` run was green with 1056 tests (tree with the `737e0b6` code) and the security re-review of the fix wave was done (no critical or high; 3 medium, 6 low): the fixed 10.3 rows read "in `737e0b6`"; the re-review findings are new rows of 10.3, all known limits of the CI guards with one follow-up ticket proposed, WB-006 "CI guard hardening" (not specified; PM decides later); section 1, 2.4, 2.5, 2.17, the B-14, Q-05 and D-01 blocks, section 3.1 and section 5 carry dated notes, and `docs/p0/08` §16 lists the limits. Part C is ready for PM acceptance; it is not accepted. Updated again 2026-12-16 by the solution-architect after the PM's reply "duyệt hết" to the EM report that offered "Chấp nhận WB-003 phần C": part C accepted at `e5c68b7` (from the commit subject; the CI-11 `--offline` fix of the code review of the fix wave), where the EM's `scripts/check.sh` run is green with 1056 tests (EM report); WB-003 is fully accepted (`docs/specs/WB-003.md`, "Approval record"); WB-006 is not opened. Section 1, section 3.1 and 10.3 carry the dated status. Updated again 2026-12-16 by the solution-architect after the PM's reply "mở WB-004 và WB-005, các phần nhỏ còn mở làm theo đề xuất của em": T-10 (c) approved (section 9 item 7), the MSRV 1.88 proof assigned to a WB-004 CI job (section 8), `readOnly` kept strict (`docs/p0/08` §3); section 1 item 6 carries the status.

Subagents cannot start other subagents, so the EM runs the waves in order. Within a wave every task touches files no other task touches. A task that finds it needs a file owned by another task, or a new dependency, stops and reports to the EM. It does not edit the file. Where a task in a wave calls a function that a sibling task of the same wave writes, the full signature is in section 2 and the dependency is named in the task; the EM merges the wave, then runs `cargo check --workspace --all-targets` before the next wave.

Gates per wave. W2 and W3 are gated by `cargo check --workspace --all-targets` and the unit tests of the touched crates: much of what they write is not reachable from `main` until W4, and `wb-server` is a binary crate, so clippy's `dead_code` would fire. The full `scripts/check.sh` (with `clippy -D warnings`) gates the end of each part. An item written in part A that only part B uses (`validate::slug`, `description`, `repo_url`, `role`; `ApiError::last_admin`, `not_found_field`; `guard::Target::Scope`) carries `#[expect(dead_code, reason = "used by B-12 or B-13")]`; the part B task that first uses it removes the attribute (a stale `expect` fails the build, so none is forgotten).

Parts A, B and C are accepted separately and in that order. Waves W1 to W4 build part A, W5 and W6 part B, W7 part C. The EM asks the PM to accept a part when its criteria pass by `scripts/check.sh` and its reviews are done.

## 1. Waves

| Wave | Part | Tasks (run in parallel) | Starts when |
|---|---|---|---|
| W0 | - | R-01 tech-researcher (questions of section 2.1; done 2026-12-15, section 9); E-1 EM edits to `.claude/README.md` (section 7) | now |
| W1 | A | B-01 dependencies, versions and module layout; A-1 architect folds T-3, T-5, T-6, T-8, T-9, T-12, T-14 into `docs/p0` | W0 done |
| W2 | A | B-02 C5 change; B-03 config, logging, metrics; B-04 store core (pool, auth, audit, scope reads, schema check, failpoint); B-05 auth primitives (password, throttle, token); B-06 policy function; B-07 HTTP primitives (error, extractors, validation); Q-01 OpenAPI tests to 67 routes; Q-02 acceptance harness; D-01 `scripts/check.sh` | W1 merged |
| W3 | A | B-08 server wiring (middleware stack, state, router, guard, session layer, ops routes, serve) | W2 merged |
| W4 | A | B-09 auth handlers, `admin create`, `main.rs`, mount list; B-10 users and audit routes; Q-03 part A tests. Then A-2 (C5 hash in `freeze.json`), EM runs `scripts/check.sh`, code-reviewer and security-reviewer read every diff, PM accepts part A. Done: part A accepted 2026-12-15 | W3 merged |
| W5 | B | B-11 tenancy store writes and the `projects` module | part A accepted (met 2026-12-15; W5 may start) |
| W6 | B | B-12 tenancy routes and the mount list; B-13 member routes; Q-04 part B tests. Then EM check, reviews, PM accepts part B. Done: part B accepted 2026-12-15 at `a727b43` | W5 merged |
| W7 | C | B-14 `wb-workflow` lint and empty `orchestrator`, `--version` of daemon and worker; Q-05 guard checks (CI-02, CI-03, CI-06 (c), CI-07, CI-11, versions, seed scan, access log). Then EM check, reviews, PM accepts part C. Built in `9123667`; reviews done 2026-12-15 (10.3); fix wave committed as `737e0b6`; security re-review and code review of the fix wave done (no critical or high); `scripts/check.sh` green with 1056 tests (EM run); CI-11 fix `e5c68b7`. Done: part C accepted 2026-12-16 at `e5c68b7` | part B accepted (met 2026-12-15; W7 may start) |

Progress of part A (2026-12-15): W1 merged as `2296cbc`, W2 as `d44cbcd`, W3 as `acbf420`, W4 as `d50bf0c` (from the commit subjects); `scripts/check.sh` green at `d50bf0c` (EM report). A-2 done (section 3). Reviews done 2026-12-15 (section 10). Fix wave of section 10 merged as `e0624f5` (from the commit subject). **Part A: done and accepted by the PM on 2026-12-15**, with the 2.11 change ratified and the lockout of R-i1 kept for M1 (section 10, "PM decisions"; `docs/specs/WB-003.md`, "Approval record"). W5 may start. Per-task status and the deviations are in section 3.1.

Progress of part B (2026-12-15): W5 (B-11) merged as `b158903`, W6 (B-12, B-13, Q-04) as `48b54a0`, the fix wave of section 10.2 as `a727b43` (from the commit subjects). Reviews done 2026-12-15: no critical or high finding (section 10.2). `scripts/check.sh` green at `a727b43` with 936 tests (EM report). **Part B: accepted by the PM on 2026-12-15 at `a727b43`** (`docs/specs/WB-003.md`, "Approval record"). W7 may start.

Progress of part C (2026-12-15): W7 (B-14, Q-05 and the D-01 summary step) committed as `9123667`, then the D-1 and D-2 amendments as `fcd845f` (from the commit subjects). `scripts/check.sh` green with 1023 tests on the tree `fcd845f` plus the first fix of the `scripts/check.sh` summary, uncommitted (EM answer, 2026-12-15). Its summary showed 3A 33/33, 3B 26/26, 3C 8/8, and CI-01, CI-02, CI-03, CI-06, CI-07 and CI-11 each with a passing test. 3B counts 26 keys: 3B-18 and 3B-25 have no black-box test by construction (section 4), and 3B-24 had no key (the fix wave adds `t3b24`). 3C counts 3C-01 to 3C-08; 3C-09 is proved by the run itself. The reviews found that the summary did not show CI-05, CI-08, CI-10 and CI-12, which 3C-09 names (10.3); the rerun after the fix wave confirms 3C-09. `9123667` alone fails the `ci03` test (section 3.1 item 23). Security review (no critical or high; 9 medium, 5 low) and code review (no critical or high; 4 medium, 7 low) done 2026-12-15 (10.3). Fix wave of 10.3: first fixed in the working tree (EM and QA reports; the files the architect read are named in 10.3); the summary now keys CI-05 by the `proto_check` test binary and CI-08 and CI-10 by `t3b26`, `t3b27` and `t3c06`, and prints an informational line for CI-12. Update (2026-12-15): the fix wave is committed as `737e0b6` (from the commit subject). The EM's `scripts/check.sh` run on the tree with the `737e0b6` code is green with 1056 tests (EM report; the architect did not see the output), which confirms 3C-09. The security re-review of `737e0b6` found no critical or high finding, 3 medium and 6 low; EM decision: not fixed in M1, recorded as known limits of the CI guards, with one follow-up ticket proposed, WB-006 "CI guard hardening" (10.3, "Security re-review of the fix wave"; item 5 below). Update (2026-12-16): code-reviewer read the `737e0b6` diff: no critical or high finding, 2 medium and 7 low; one medium (M-b, CI-11 `--offline`) fixed by the EM, the rest known limits, WB-006 proposed (10.3, "Code review of the fix wave"). Update (2026-12-16): the M-b fix is committed as `e5c68b7` (from the commit subject). The EM's `scripts/check.sh` run at `e5c68b7` is green with 1056 tests; its summary shows 3A 33/33, 3B 27/27 (3B-18 and 3B-25 have no key, section 4), 3C 8/8, and the CI groups each with a passing test (EM report; the architect did not see the output). **Part C: accepted by the PM on 2026-12-16 at `e5c68b7`** (reply "duyệt hết" recorded in `docs/specs/WB-003.md`, "Approval record"). WB-003 is fully accepted.

Amendments after the acceptance of part B (approved by the PM on 2026-12-15): D-1 (last active organization admin) and D-2 (refusals audited per window). Binding design in 10.2. Each is done when its own `scripts/check.sh` run, its code and security reviews and its EM report are done; neither is part of what was accepted at `a727b43`.

Status of D-1 and D-2 (2026-12-15): QA-checked, with 89 acceptance tests and 131 store tests passing (QA report, passed on by the EM); security and code reviews done, no critical or high finding (10.2, "Review of D-1 and D-2"). Committed as `fcd845f` (from the commit subject), which carries every fix of the "Review of D-1 and D-2" fix wave (EM answer, 2026-12-15); `scripts/check.sh` green with 1023 tests on `fcd845f` plus the first fix of the `scripts/check.sh` summary ("Progress of part C"). The architect did not read the diff. Owners and files (EM to confirm):
- D-1, backend-engineer, tier critical, securityReview true: `crates/wb-store/src/projects.rs` (readers and the two `app_user` locks of 2.5, `count_org_admins` join, store tests), `crates/wb-server/src/projects.rs` (`check_user_disable`, the key-share checks in `set_membership` and `create_organization`, the T-16 count, the caller's key-share lock of the under-lock re-check), `crates/wb-server/src/api/auth/users.rs` (disable loop).
- D-2, backend-engineer, tier critical, securityReview true: `crates/wb-server/src/api/guard.rs` (window, gate and suppressed-403 log line in `append_denied`), `crates/wb-server/src/api/state.rs` (field), `crates/wb-server/src/metrics.rs` (series and `WRITE_ACTIONS`, moved there by the review fix wave, code L4).
- QA for both, qa-engineer, tier critical, securityReview true: the sweep list of 10.2 in `crates/wb-acceptance/tests/` (as built in the working tree: `b_tenancy.rs`, `b_at01.rs`, `b_common/mod.rs`, `a_logs_metrics.rs`, and the new `b_lastadmin.rs` with the `t3b15d_*` tests). The store test of the key-share check (review code M3) goes in `crates/wb-store/tests/store_projects.rs`, which holds the D-1 store tests; its owner (backend-engineer or qa-engineer, one of them) is the EM's call.

Remaining for part C (W7). The W7 files were disjoint from the files of the D-1 and D-2 amendments listed above; the gate of part C needs both amendments merged and `scripts/check.sh` green, because Q-05 checks the whole tree (met: both committed in `fcd845f`, and the green run of 1023 tests, EM report, included them). Status of part C (2026-12-15): built in `9123667` (B-14, Q-05, the D-01 summary step); reviewed (10.3); fix wave of 10.3 committed as `737e0b6`; security re-review done (10.3); code review of the fix wave done 2026-12-16 (10.3); `scripts/check.sh` green with 1056 tests (EM run, tree with the `737e0b6` code); ready for PM acceptance. Not accepted. Update (2026-12-16): the M-b fix committed as `e5c68b7`, `scripts/check.sh` green there with 1056 tests (EM report); **part C accepted by the PM on 2026-12-16 at `e5c68b7`**. Items 5 and 6 below stay open after the acceptance; WB-006 is not opened.
1. B-14 (section 3), done in `9123667`: `crates/wb-workflow/src/orchestrator.rs` (doc comment only), `crates/wb-workflow/clippy.toml`, `--version` and usage in `crates/wb-daemon/src/main.rs` and `crates/wb-worker/src/main.rs`. Covers 3C-03 (config) and 3C-08 (daemon, worker). Fix wave (10.3), in `737e0b6`: `clippy.toml` gains the entries of the B-14 note; the daemon and worker usage text takes the wording of `wb-server` (2.4 note).
2. Q-05 (section 3), done in `9123667`: `ci02_modules.rs`, `ci03_writers.rs`, `ci06_migrations.rs`, `ci07_clippy.rs`, `ci11_features.rs`, `c_seed_scan.rs`, `c_access_log.rs` and the shared `ci_scan/mod.rs` under `crates/wb-acceptance/tests/`, and the three `version.rs` tests. Covers 3C-01 to 3C-08. Two additions since Q-05 was written: CI-03 counts `lock_` as a writer prefix (2.5, part B code review L1); and the D-1 functions `wb_store::projects::lock_user_for_update` and `lock_user_key_share` fall under the `wb_store::projects` rule (callable only from `crates/wb-server/src/projects.rs`), while `wb_store::auth::*` writers stay under `crates/wb-server/src/api/auth/`. The `ci03` test depends on those two functions, which arrive in `fcd845f`, so `9123667` alone fails `ci03` (section 3.1 item 23). Deviations: section 3.1 items 17 to 22 and 25 to 30. Fix wave (10.3), in `737e0b6`: the CI-03 scope of 2.5 and the scanner changes of the Q-05 note. Known limits of the security re-review: 10.3, WB-006 proposed.
3. D-01 follow-up (devops-engineer, `scripts/check.sh`), done in `9123667` (a summary step was added): 3C-09 needs the output to show that 3A to 3C and CI-01 to CI-03, CI-05 to CI-08, CI-10, CI-11 and CI-12 (Rust part) ran. The part C reviews found that the summary did not show CI-05, CI-08, CI-10 and CI-12. Fix wave (10.3), in `737e0b6`: the changes of the D-01 note. Only `scripts/check.sh` is touched. The EM's run on the tree with the `737e0b6` code is green with 1056 tests and confirms 3C-09.
4. Reviews: done 2026-12-15 (10.3). Planned scope (section 5): security-reviewer reads Q-05 (CI-02, CI-03) and D-01, code-reviewer every diff; the findings also cover `clippy.toml` and the seed scan. Security review: no critical or high finding, 9 medium, 5 low. Code review: no critical or high finding, 4 medium, 7 low. Fix wave committed as `737e0b6`; `scripts/check.sh` green with 1056 tests (EM run). Security re-review of `737e0b6` done 2026-12-15: no critical or high finding, 3 medium, 6 low, all known limits, WB-006 proposed (10.3). Code review of the `737e0b6` diff: done 2026-12-16, no critical or high finding, 2 medium, 7 low; M-b fixed by the EM, the rest known limits, WB-006 proposed (10.3, "Code review of the fix wave").
5. Open items carried from part B, not criteria of part C (each one is the EM's to route): the workspace-level and project-level caller re-check (10.2, row "The guard reads the caller's role..."); `docs/p0/08` §2 layer row 1 "Bên cấp" (10.2, last row); the follow-up refactor ticket for the `crate::projects` to `api` dependency (10.2, row M2; section 3.1 item 14). The EM confirmation of the `create_organization` addition of D-1 is closed: confirmed by the EM on 2026-12-15 (10.2, D-1 rule 4). Proposed follow-up from the review of D-1 and D-2, for a later PM decision (no reply needed now): option (a) of section 5, row "An organization admin pins any known active user...". Proposed follow-up from the security re-review of part C, for a later PM decision (no reply needed now): WB-006 "CI guard hardening", proposed, not specified; scope: the known limits M-1 to M-3 and L-1 to L-6 of 10.3 ("Security re-review of the fix wave"), and M-a and L-a to L-g of 10.3 ("Code review of the fix wave", added 2026-12-16).
6. Still open with the PM and outside part C, as the EM handed them over: T-10 (section 9 item 7), Rust 1.88 (see also section 8), Mac/SP-01 (`docs/p0/00-gaps.md` duyệt lần 6, open item), `readOnly` (`filesystem.readOnly` under P-1 (b), `docs/p0/00-gaps.md` duyệt lần 4). Update (2026-12-16, `docs/p0/00-gaps.md` duyệt lần 10): T-10 closed, hand-written metrics approved by the PM; Rust 1.88 assigned, the MSRV build becomes a WB-004 CI job (section 8), not a PM question any more; `readOnly` closed, kept strict (fail closed, `docs/p0/08` §3). Still open: Mac/SP-01 (`api-key`) and the S-10 test-account item, option (a) of item 5, WB-006.

## 2. Contracts

Every later task depends on these. A change to a contract goes through the EM to the architect.

### 2.1 Dependencies (W0 questions, then B-01)

Only B-01 creates or changes any `Cargo.toml` and `Cargo.lock`. B-01 declares every dependency that W2 to W7 need, including dev-dependencies, so later tasks never touch them. Every third-party crate is pinned once in `[workspace.dependencies]`.

Already resolved in `Cargo.lock` (through `tonic` 0.14.10 and `tokio-postgres` 0.7.19): `axum` 0.8.9, `axum-core` 0.5.6, `tower` 0.5.3, `hyper` 1.13.1, `hyper-util` 0.1.22, `http` 1.6.0, `http-body` 1.1.0, `http-body-util` 0.1.5, `bytes` 1.12.2, `matchit` 0.8.4, `base64` 0.22.1 and 0.23.1, `getrandom` 0.2.17 and 0.4.4, `rand` 0.10.5, `rand_core` 0.10.1, `tracing` 0.1.45, `uuid` 1.26.1, `time` 0.3.55, `tokio` 1.54.2, `libc` 0.2.191, `async-trait` 0.1.92. Pin exactly these, so no second copy enters the tree.

Declarations (final, from the W0 result; reasons in section 9). In `[workspace.dependencies]` the entry carries the version and `default-features = false` where stated (a member cannot turn off defaults that the workspace entry turns on); the member line carries the features.

| Crate | Workspace entry | Declared by | Features in the member |
|---|---|---|---|
| `axum` | `{ version = "0.8.9", default-features = false }` | `wb-server` | `http1`, `tokio`, `matched-path` (no `json`, no `query`, no `macros`, no `tracing`) |
| `tokio` | existing `1.54.2` | `wb-server` | `rt-multi-thread`, `macros`, `net`, `signal`, `sync`, `time` |
| `tower` | `"0.5.3"` | `wb-server` | `util` |
| `tracing` | `"0.1.45"` | `wb-server` | default |
| `argon2` | `"0.6.0"` | `wb-server` | default (`alloc`, `getrandom`, `password-hash`); never `parallel` |
| `getrandom` | `"0.4.4"` | `wb-server` | none |
| `base64` | `"0.22.1"` | `wb-server`; `wb-acceptance` (dev) | default |
| `rpassword` | `"7.5.5"` | `wb-server` | none |
| `uuid` | existing `~1.26` | `wb-server`, `wb-store` | `v7`; `wb-acceptance` (dev) none |
| `time` | existing `0.3.55` | `wb-server` | `formatting` (stated, not left to unification through `wb-domain`) |
| `sha2`, `serde`, `serde_json` | existing | `wb-server`; `sha2`, `serde_json` also `wb-acceptance` (dev) | as today |
| `deadpool-postgres` | `"0.14.2"` | `wb-store` | default (`rt_tokio_1`) |
| `tokio-postgres` | existing `0.7.19` | `wb-acceptance` (dev) | as the workspace entry |
| `tokio` (dev) | existing | `wb-acceptance` | `rt-multi-thread`, `macros`, `process`, `time`, `net` |
| `hyper` | `"1.13.1"` | `wb-acceptance` (dev) | `client`, `http1` |
| `hyper-util` | `"0.1.22"` | `wb-acceptance` (dev) | `client-legacy`, `http1`, `tokio` |
| `http-body-util` | `"0.1.5"` | `wb-acceptance` (dev) | none |
| `http` | `"1.6.0"` | `wb-acceptance` (dev) | default |
| `bytes` | `"1.12.2"` | `wb-acceptance` (dev) | default |

Also:
- Root `[workspace.package]`: add `version = "0.1.0"`; every member gets `version.workspace = true` (3C-08).
- Features: `wb-store` `failpoints = []`; `wb-server` `failpoints = ["wb-store/failpoints"]`.
- `wb-workflow`, `wb-daemon`, `wb-worker`, `wb-domain`, `wb-proto`: no new dependency.
- `wb-acceptance` dev-dependencies are outside the third-party rules of CI-01 (WB-001 2.14); nothing else may depend on `wb-acceptance`.

Expected new crates in `Cargo.lock` (B-01 reports the real list from the lockfile diff): `argon2` 0.6.0, `password-hash` 0.6.1 (0.6.0 is yanked), `phc` 0.6.1, `base64ct` 1.8.3, `blake2` 0.11.0, `deadpool-postgres` 0.14.2 with the `deadpool` and `deadpool-runtime` versions it resolves (the researcher's 0.13.1 and 0.3.1 are the pins of 0.15.0, not of 0.14.2), `rpassword` 7.5.5, `rtoolbox` 0.0.6, `signal-hook-registry` 1.4.9. Anything else that appears is reported by name, with the crate that pulls it, before the EM merges.

Must NOT be declared by anyone in WB-003 (each is either not needed or hand-written; section 9 says which): `tracing-subscriber`, `prometheus`, `lazy_static`, `tower-http`, `thiserror`, `anyhow`, `secrecy`, `fail`, `rand`, `rand_core`, `password-hash`, `phc` (use the `argon2::` re-exports), `serde_urlencoded`, `serde_path_to_error`, `url`, `hex`, `subtle`, `zeroize`, `ureq`, `reqwest`, `libc`; `deadpool-postgres` or `tokio-postgres` in `wb-server` (CI-01). One conditional exception: if B-01 finds that a type of 2.7 is not reachable through any `argon2::` path, B-01 itself declares `password-hash` 0.6.1 (or `phc` 0.6.1) in `wb-server` with no features (already in the tree through `argon2`, so no new crate) and reports it. Otherwise, if a task finds it needs one of these, it stops and reports to the EM.

Where the contracts of section 2 need something a crate would usually give, it is hand-written in the named file: lower-case hex of the session id (`token.rs`), constant-time compare of the metrics bearer token (`ops.rs`; as changed after the part A reviews, 2026-12-15: SHA-256 of both the presented and the configured token, then an XOR fold over the two 32-byte digests, so the length of the token does not show in the time), the `WB_PUBLIC_URL` parser (`config.rs`), the query parser (`extract.rs`, 2.12), the cookie header parser (`session.rs`), the `occurredAt` text with 6 fractional digits (`wb-store` `audit.rs`, from the `OffsetDateTime` parts, no `time` feature), the log `ts` (`logging.rs`), the Prometheus text (`metrics.rs`).

**W0 questions for the tech-researcher** (each answer: exact version, licence, MSRV, and whether it builds on Rust 1.88 and 1.99.0). All thirteen were answered on 2026-12-15; the answers and the decisions taken on them are in section 9.
1. `axum` 0.8.9 as resolved by `tonic` 0.14.10: which features does `tonic` already enable; does a direct dependency with `http1, json, query, tokio, matched-path` add a second copy? Is `axum::extract::MatchedPath` available in a middleware added with `Router::layer` (outer layer), or only with `Router::route_layer`? What does a fallback or `method_not_allowed_fallback` see? Does `axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>())` work in 0.8.9?
2. `argon2` (RustCrypto): newest version that builds on 1.88; how it generates a salt (`password-hash` `SaltString::generate` and which `rand_core` it wants); PHC string output. The current OWASP Password Storage Cheat Sheet Argon2id configurations (memory, iterations, parallelism), quoted from the sheet with its date. Do not answer from memory.
3. `deadpool-postgres`: newest version compatible with `tokio-postgres` 0.7.19 and Rust 1.88; how to build a pool from a URL string with `NoTls`; how `sslmode` in the URL behaves with `NoTls` (does `require` fail at connect, does `prefer` fall back to clear text).
4. `prometheus` crate: newest version on 1.88; default features to turn off (`protobuf`?) so that only the text encoder is built; licence.
5. `tracing-subscriber`: version, and whether its `json` feature can emit exactly the fields `ts, level, service, version, instance_id, kind, msg, target` at the top level; if not, confirm that a hand-written `FormatEvent` (or `Layer`) with `serde_json` is the smaller path.
6. `base64` 0.22.1: confirm `URL_SAFE_NO_PAD` engine; why two versions are in the lockfile and which one `wb-server` should name.
7. CSPRNG for 32-byte session tokens and the Argon2 salt: `getrandom` 0.4.4 (`fill`) directly, or `rand_core` `OsRng`; which one `argon2` already pulls.
8. No-echo terminal prompt for `wb-server admin create` (T-5): `rpassword` (version, licence, dependencies), or `libc` termios by hand; which is smaller given the current tree.
9. Postgres 17 (minimum 15): does `INSERT ... ON CONFLICT (user_id, organization_id, workspace_id, project_id) DO UPDATE` infer the unique index `membership_scope_key` created `NULLS NOT DISTINCT`, and does it then treat two NULL `workspace_id` as a conflict? Cite the Postgres documentation.
10. clippy `disallowed-methods`: is `clippy.toml` looked up from the crate's manifest directory upward (so `crates/wb-workflow/clippy.toml` applies to `wb-workflow` only under `cargo clippy --workspace`)? What does clippy on Rust 1.99.0 do with an entry whose path does not resolve in the crate (`rand::random` while `wb-workflow` has no `rand`): ignored, warning, or error under `-D warnings`; is there an `allow-invalid` key, and since which version?
11. HTTP client for the harness in `wb-acceptance` dev-dependencies: `hyper-util` legacy client (already in the lockfile) with `http-body-util`, or `ureq`. Requirements: set any `Host` and `Origin` header by hand (421 tests), send a body that is not valid UTF-8 and an arbitrary `Content-Type`, read `Set-Cookie` raw, no cookie jar, no redirects. Recommend the one that adds fewest crates.
12. A common-password list: source, licence (must allow redistribution in the repository), size; we bundle only the entries of 12 or more characters, lower-cased. Recommend one.
13. `matchit` 0.8.4 (axum 0.8.9 router): can routes with different parameter names at the same segment be registered together (`/api/v1/projects/{projectId}` and `/api/v1/projects/{id}/members`; `/api/v1/organizations/{orgId}/workspaces` and `/api/v1/organizations/{id}/members`)? Does `MatchedPath` return the registered string exactly? The C5 paths are frozen and 3C-07 asserts `{projectId}`. (Answered: the pairs register together; no mapping through `ROUTES` is needed. B-08 proves the byte-exact template by a unit test, section 9 item 14.)

### 2.2 Module layout (files created empty by B-01; later tasks fill them and never edit `mod.rs` or `lib.rs`)

`crates/wb-server/src/`:
- `main.rs`: B-09 (B-01 adds only the `mod` lines: `mod api; mod config; mod logging; mod metrics; mod node_gateway; mod policy; mod projects;`).
- `config.rs`, `logging.rs`, `metrics.rs`: B-03.
- `policy.rs`: B-06.
- `projects.rs`: B-11.
- `node_gateway/mod.rs`: B-01, one doc comment ("gRPC listener of M2; empty at M1"), nothing else (3C-01).
- `api/mod.rs`: B-01: `pub mod audit; pub mod auth; pub mod dto; pub mod error; pub mod extract; pub mod guard; pub mod members; pub mod middleware; pub mod mounts; pub mod openapi; pub mod ops; pub mod router; pub mod routes; pub mod serve; pub mod state; pub mod tenancy; pub mod validate;`
- `api/routes.rs`, `api/dto.rs`, `api/openapi.rs`, `crates/wb-server/openapi.json`: B-02.
- `api/error.rs`, `api/extract.rs`, `api/validate.rs`: B-07.
- `api/middleware.rs`, `api/state.rs`, `api/router.rs`, `api/guard.rs`, `api/ops.rs`, `api/serve.rs`, `api/auth/session.rs`: B-08.
- `api/mounts.rs`, `api/planned-routes.txt`: B-09 in W4, then B-12 in W6.
- `api/auth/mod.rs`: B-01: `pub mod handlers; pub mod password; pub mod session; pub mod throttle; pub mod token; pub mod users;`
- `api/auth/password.rs`, `api/auth/throttle.rs`, `api/auth/token.rs`, `api/auth/common-passwords.txt`: B-05.
- `api/auth/handlers.rs`: B-09. `api/auth/users.rs`, `api/audit.rs`: B-10.
- `api/tenancy.rs`: B-12. `api/members.rs`: B-13.

Why `serve.rs` sits in `api/`: CI-02 allows `axum` only under `crates/wb-server/src/api/` (3C-01), and binding the listener uses `axum::serve`.

`crates/wb-store/src/`:
- `lib.rs`: B-01 adds `pub mod audit; pub mod auth; pub mod db; pub mod failpoint; pub mod projects;` and `pub use db::{Db, StoreError};` next to the existing `migrate` lines.
- `db.rs`, `failpoint.rs`, `auth.rs`, `audit.rs`, and the schema check in `migrate.rs`: B-04. `projects.rs`: the read functions by B-04 (W2), the write functions by B-11 (W5).

`crates/wb-workflow/src/`: `lib.rs` gets `pub mod orchestrator;` (B-01); `orchestrator.rs` and `crates/wb-workflow/clippy.toml`: B-14.

`crates/wb-daemon/src/main.rs`, `crates/wb-worker/src/main.rs`: B-14.

`crates/wb-acceptance/tests/`: `support/` (Q-02), test files of Q-01 (only `crates/wb-server/tests/openapi.rs`), Q-03, Q-04, Q-05 as listed in their tasks.

### 2.3 Configuration (environment; A-1 records it in `docs/p0/01` §9.1)

Read once at start by `config::Config::from_env(lookup: &dyn Fn(&str) -> Option<String>) -> Result<Config, ConfigError>` (pure; the lookup is `std::env::var` in `main`, a map in unit tests). `ConfigError` names the variable and never prints a value.

| Variable | Used by | Default | Rule |
|---|---|---|---|
| `WB_DATABASE_URL` | `serve`, `admin create` | required | app role URL. No TLS to Postgres at M1 (T-11): `Db::connect` (2.5) refuses `sslmode=require` with an error naming `sslmode`; `verify-ca`, `verify-full` and any unknown value fail to parse and are refused the same way; `disable`, `prefer` and no `sslmode` all connect in clear text, and the startup line says `db_tls` `off` (2.10). `WB_MIGRATION_DATABASE_URL` does not go through `Db::connect`, so `migrate` does not apply this refusal (unchanged WB-001 code) |
| `WB_MIGRATION_DATABASE_URL` | `migrate` only | required for `migrate` | `serve` and `admin create` exit 1 if it is set, naming it (3A-01) |
| `WB_PUBLIC_URL` | `serve` | required | `https://host[:port]`, or `http://` only with host `127.0.0.1` or `localhost`; anything else exits 1 (3A-03); no path other than `/`, no query, no user info |
| `WB_HTTP_ADDR` | `serve` | `127.0.0.1:8080` (changed 2026-12-15 after the part A reviews, EM decision (h); was `0.0.0.0:8080`) | socket address. Native runs listen on loopback unless told otherwise; containers and compose set `0.0.0.0:8080` explicitly (WB-004, `docs/p0/01` §9.1) |
| `WB_SESSION_ABSOLUTE_TTL_SECONDS` | `serve` | `43200` | integer 1 to 604800 |
| `WB_SESSION_IDLE_TTL_SECONDS` | `serve` | `1800` | integer 1 to 86400, at most the absolute TTL |
| `WB_LOGIN_FAIL_LIMIT` | `serve` | `5` | integer 1 to 1000000 |
| `WB_LOGIN_ADDR_PER_MINUTE` | `serve` | `20` | integer 1 to 1000000 |
| `WB_METRICS_TOKEN` | `serve` | empty | empty: `/metrics` answers 404. Not empty: at least 32 characters, else `serve` exits 1 naming the variable (added 2026-12-15, EM decision (h)) |
| `WB_LOG_LEVEL` | all | `info` | `error`, `warn`, `info`, `debug`, `trace` |
| `WB_LOG_FORMAT` | all | `json` | `json` or `text`; the harness always uses `json` |
| `WB_CLI_LOGIN_ENABLED` | `serve` | `true` | `true` or `false`; only read and audited at M1 (3A-31) |
| `WB_API_KEY_TO_PERSONAL_NODES` | `serve` | `false` | as above |
| `WB_API_KEY_RELAY_VERIFIED` | `serve` | `false` | as above |
| `WB_FAILPOINTS` | `serve`, feature `failpoints` only | empty | comma-separated failpoint names; ignored (never read) in a build without the feature. After the part A reviews (2026-12-15, EM decision (g)): not a field of `Config` (`Config.failpoints` removed); the feature fails to compile in a release build (`compile_error!` when `debug_assertions` is off); `serve` of a `failpoints` build logs one `warn` line listing the armed failpoints |

`WB_MASTER_KEY_FILE` and `WB_AUDIT_KEY_FILE` are not read at M1 (T-12). Any other `WB_` variable is ignored.

As built (2026-12-15, read in `main.rs` and `config.rs` at `d50bf0c`): `WB_PUBLIC_URL` is required by `serve` only. `Config::from_env` itself always requires it. `admin create` calls `Config::from_env` with a lookup that answers `http://127.0.0.1` for `WB_PUBLIC_URL`, so the operator need not set it, while the checks of `WB_DATABASE_URL` and the refusal of `WB_MIGRATION_DATABASE_URL` still run. `migrate` never calls `Config::from_env`: it reads `WB_MIGRATION_DATABASE_URL` and the two log variables only. The "Used by" column above already said `serve`; this paragraph states what the other two commands do.

### 2.4 Commands (`main.rs`, T-5)

- `wb-server serve`: start sequence in `api::serve::run` (2.10).
- `wb-server migrate`: `wb_store::migrate(&WB_MIGRATION_DATABASE_URL)`; exit 0 on success, 1 on error with the `MigrateError` text (3A-04).
- `wb-server admin create --email <email> --display-name <name>`: reads the password as one line from stdin; when stdin is a terminal, prompts twice without echo and refuses a mismatch. The password is never an argument. Creates an active installation admin through `api::auth::handlers::admin_create`; exit 0, or 1 with a reason (password rule, duplicate email, database). Audited `user.created`, `actor_type` `system` (3A-09 to 3A-11, 3A-26).
- `wb-server openapi`: unchanged.
- `wb-server --version` (and `wb-daemon --version`, `wb-worker --version`): prints `<binary> <CARGO_PKG_VERSION>` and a newline to stdout, exit 0 (3C-08).
- No argument, an unknown one, or extra ones: usage to stderr, exit 2 (the existing test `contract_wb_server_without_arguments_exits_2_with_usage` stays green; the unit test in `main.rs` that treats `serve` as unknown is changed by B-09).
- Exit codes: 0 success, 1 runtime or configuration error, 2 usage.
- Note (2026-12-15, part C code review; EM decision, fix wave of 10.3): as built in `9123667`, the usage text of `wb-daemon` and `wb-worker` was worded differently from that of `wb-server`. It takes the `wb-server` wording, with the binary's own name and commands. Exit code 2 and stderr are unchanged. Fixed in `737e0b6` (EM report); `scripts/check.sh` green with 1056 tests (EM run).

### 2.5 `wb-store` API (B-04 and B-11)

Errors (`db.rs`):

```rust
pub enum StoreError {
    Unavailable(String),                       // pool or connection failure, SQLSTATE class 08, 57P
    UniqueViolation { constraint: String },    // 23505
    ForeignKey { constraint: String },         // 23503
    Check { constraint: String },              // 23514, 23502
    Failpoint(&'static str),
    Config(&'static str),                      // the database URL is refused (Db::connect); fixed text, never the URL
    Other(String),
}
```

`Display` prints the variant, the SQLSTATE and the constraint name only. It never prints the Postgres `DETAIL` or `message`, because they carry row values (for example the duplicate email). `impl From<tokio_postgres::Error>` and `From<deadpool_postgres::PoolError>`.

Pool (`db.rs`):

```rust
pub struct Db { /* deadpool_postgres::Pool */ }
impl Db {
    pub async fn connect(url: &str, max_size: usize) -> Result<Db, StoreError>;
    pub async fn client(&self) -> Result<Conn, StoreError>;
    pub async fn ping(&self) -> Result<(), StoreError>;                    // SELECT 1
    pub fn target(&self) -> &str;   // "<host>:<port>/<dbname>" from the parsed Config, for the startup log; never user or password
}
```

`Db::connect` (T-11), in this order:
1. `url.parse::<tokio_postgres::Config>()`. A parse error becomes `StoreError::Config("database URL does not parse; sslmode, if set, must be disable or prefer")`. The tokio-postgres error text is not used: some of its parse messages quote characters of the input, which may be the password. `verify-ca` and `verify-full` end here.
2. `match cfg.get_ssl_mode()` (checked in the 0.7.19 source; `SslMode` is `#[non_exhaustive]` with `Disable`, `Prefer`, `Require`; the default when the URL has no `sslmode` is `Prefer`): `Disable` or `Prefer`: call `cfg.ssl_mode(SslMode::Disable)`, so no SSLRequest is ever sent; `Require` and any other value: `StoreError::Config("sslmode=require is refused: no TLS to Postgres at M1")`.
3. Build the pool from that `Config`: `deadpool_postgres::Manager::from_config(cfg, tokio_postgres::NoTls, ManagerConfig { recycling_method: RecyclingMethod::Fast })`, then `Pool::builder(mgr).max_size(max_size).runtime(Runtime::Tokio1).build()`. The URL string is not kept. The call names are the researcher's reading of the 0.15.0 docs; B-04 follows the 0.14.2 API where it differs. The order of the four steps and the two error texts are the contract. **Changed on 2026-12-23 (WB-008 part B):** `RecyclingMethod::Verified`, with limits of 10 s to wait for a place, 10 s to create a connection and 5 s to check one. With `Fast`, a dropped connection with an unanswered query went back as usable; the reason and the open points are at the end of `docs/specs/WB-008-tasks.md`.
4. `ping()` once. The pool is lazy, so without it an unreachable database would show only at the first request; with it `serve` and `admin create` exit 1 at start (3A-02).

`serve` uses `max_size` 16, `admin create` 1.

CI-01 allows `tokio-postgres` and `deadpool-postgres` only in `wb-store`, so `wb-server` never names a type of those crates. `tokio_postgres::GenericClient` is sealed and not implemented by a pooled connection, and `.transaction()` on a pooled connection returns `deadpool_postgres::Transaction`, so the store uses the deadpool types. `db.rs` re-exports what callers need:

```rust
pub type Conn = deadpool_postgres::Object;
pub type Tx<'a> = deadpool_postgres::Transaction<'a>;
pub use deadpool_postgres::GenericClient;                      // sealed; Sync is a supertrait
pub async fn begin(conn: &mut Conn) -> Result<Tx<'_>, StoreError>;   // conn.transaction()
pub async fn commit(tx: Tx<'_>) -> Result<(), StoreError>;           // so callers never see tokio_postgres::Error
```

(`Db::client` returns `Conn`.) A `Tx` dropped without `commit` rolls back. Every read takes `c: &impl GenericClient` (written `c` below); every write takes `tx: &Tx<'_>` (written `tx`), so no write runs outside a transaction. A caller passes `&tx` inside a transaction. Outside one it passes the pooled connection as `&conn` (`Conn` is `deadpool_postgres::Object`, which implements `deadpool_postgres::GenericClient` itself; `&*conn` does not compile: B-01 probed deadpool-postgres 0.14.2). B-04 states the form in the doc comment of `Conn`. Ids are UUIDv7, generated in the store.

Naming rule for CI-03 (3C-02): a function that writes starts with `insert_`, `update_`, `upsert_`, `delete_`, `revoke_`, `set_`, `touch_` or `lock_` (`lock_` added 2026-12-15 after the part B code review, L1: a row lock is part of a write, so `wb_store::projects::lock_organization(` is legal only where the other tenancy writers are, in `crates/wb-server/src/projects.rs`; Q-05 adds the prefix to CI-03); readers start with `get_`, `list_`, `count_`, `latest_` or are `scope_chain`, `schema_status`, `append`. `audit::append` may be called from any module. Callers name write functions by full path (`wb_store::auth::insert_user(...)`); `use wb_store::auth` and `use wb_store::projects` (or of an item in them) are forbidden in `wb-server`, so CI-03 can find every call by text. (Widened by the 10.3 fix wave to the `src/` of every crate outside `wb-store`; see the next paragraph.)

CI-03 scope, widened (2026-12-15, part C reviews; EM decision, fix wave of 10.3). The paragraph above and Q-05 named `wb-server` only, and `9123667` scanned only `wb-server`. The EM's decision: CI-03 covers the `src/` of every crate except `crates/wb-store`, so a call of a `wb_store::auth` or `wb_store::projects` writer outside its allowed module fails in any crate; and every `pub fn` of the non-infrastructure `wb-store` modules, and every `pub use` of `crates/wb-store/src/lib.rs`, is classified as a writer or a reader of this rule, so a writer cannot escape CI-03 by its name. The exact form is the fix wave's. As fixed in the working tree (final state, 2026-12-15; the architect read the rule table at the head of `ci03_writers.rs`; committed in `737e0b6`, EM's `scripts/check.sh` run green with 1056 tests; known limits of the security re-review, M-1 to M-3, L-1, L-4 and L-5, in 10.3, WB-006 proposed):
- The call rule applies to every `.rs` file under `crates/` outside `crates/wb-store/`.
- The `use` ban is widened together with the call rule (EM answer): `use wb_store::auth`, `use wb_store::projects`, an item of them, a group that holds them, `use wb_store::*` and `use wb_store as x` are forbidden in the `src/` of every crate outside `crates/wb-store`, and anywhere in `crates/wb-server/` as before (its tests and `build.rs` too).
- `db`, `migrate` and `failpoint` are infrastructure. Every `pub fn` (indented, `pub(..)`, `const`, `async`, `unsafe`, `extern`) of every other module that `crates/wb-store/src/lib.rs` lists with `pub mod` is a writer or a reader by its name, or is on `PURE_FNS`; any other name fails. A writer of a module with no row (today every module but `auth` and `projects`) has no allowed caller.
- `PURE_FNS` lists functions without database access whose names carry no prefix of the rule: `audit::canonical_json` and `ScopeChain::for_test` in `projects.rs` (feature `test-support`). Architect: confirmed (section 3.1 item 25).
- A `wb_store` path built by a macro (`wb_store::auth::$f()`, `wb_store::$m::f()`) is named, because the scan cannot read which function it calls. Limits: a macro that pastes the identifier together (`paste!`-style) is out of reach of a token scan (10.3). Likely also a split-argument macro, `macro_rules! m { ($m:ident, $f:ident) => { $m::auth::$f() } }` called as `m!(wb_store, insert_user)`: no `wb_store ::` token and no writer name before `(` appear, so the rule as read in `ci03_writers.rs` does not name it (architect's reading, not proven by a run). Proposed fix: name a writer module followed by `:: $` (`auth::$`, `projects::$`) in any file outside `crates/wb-store`. Update (2026-12-15): the security re-review of `737e0b6` reports this case as M-1 (10.3); EM decision: known limit, not fixed in M1, the proposed fix goes to WB-006 "CI guard hardening" (proposed). `ci02_modules.rs` has no macro rule.
Architect: confirmed. `docs/p0/10` CI-03 and `docs/p0/07` §4 state the rule per module for the whole tree, and 3C-02 says "a module that the table of `docs/p0/07` §4 does not name", not "a module of `wb-server`"; so the widening matches the criterion better than the Q-05 text did. No M1 row of 07 §4 names a caller outside `wb-server`. When M2 adds a store module (event ingest, outbox and others), the same change adds its row to the CI-03 table; the classification makes a missing row fail. Known limits (security re-review of `737e0b6`, 10.3; WB-006 proposed): a writer defined as a method inside an `impl` of a store module is not named at the call (M-2); raw SQL through the public `Tx` or `GenericClient` from any server file bypasses CI-03 (M-3); an inline `pub mod` in `crates/wb-store/src/lib.rs` and root types escape the classification (L-4); the `use` ban covers `src/` only outside `wb-server`, while CI-02 covers more (L-5).

`failpoint.rs`:

```rust
#[cfg(feature = "failpoints")] pub fn armed(name: &str) -> bool; // reads WB_FAILPOINTS once (OnceLock)
#[cfg(not(feature = "failpoints"))] pub const fn armed(_: &str) -> bool { false }
```

Failpoints at M1: `store.audit_fail` (inside `audit::append`, before the insert; returns `StoreError::Failpoint("store.audit_fail")`). A-1 adds it to the FJ-5 list of `docs/p0/10` §7.3.

`auth.rs` (writers called only from `crate::api::auth::*`):

```rust
pub struct UserRow { pub id: Uuid, pub email: String, pub display_name: String, pub password_hash: String,
                     pub status: UserStatus, pub is_installation_admin: bool,
                     pub created_at: OffsetDateTime, pub last_login_at: Option<OffsetDateTime> }
pub struct SessionUser { pub session_id: String, pub user: UserRow, pub last_seen_at: OffsetDateTime }
pub async fn count_users(c) -> Result<i64, StoreError>;
pub async fn get_user(c, id: Uuid) -> Result<Option<UserRow>, StoreError>;
pub async fn get_user_by_email(c, email: &str) -> Result<Option<UserRow>, StoreError>;   // citext compare
pub async fn list_users(c, after: Option<Uuid>, limit: i64) -> Result<Vec<UserRow>, StoreError>; // id ascending
pub async fn insert_user(tx, email: &str, display_name: &str, password_hash: &str, is_installation_admin: bool) -> Result<UserRow, StoreError>;
pub async fn set_user_status(tx, id: Uuid, status: UserStatus) -> Result<Option<UserRow>, StoreError>;
pub async fn set_password_hash(tx, id: Uuid, password_hash: &str) -> Result<Option<UserRow>, StoreError>;
pub async fn set_last_login(tx, id: Uuid) -> Result<(), StoreError>;
pub async fn insert_session(tx, session_id: &str, user_id: Uuid, absolute_ttl_seconds: i64) -> Result<(), StoreError>; // expires_at = now() + ttl
pub async fn get_session_user(c, session_id: &str, idle_ttl_seconds: i64) -> Result<Option<SessionUser>, StoreError>;
    // not revoked, expires_at > now(), last_seen_at > now() - idle, user active; Postgres clock only
pub async fn touch_session(c, session_id: &str, min_interval_seconds: i64) -> Result<(), StoreError>;
    // UPDATE ... SET last_seen_at = now() WHERE id = $1 AND last_seen_at < now() - interval; autocommit is allowed for this one write
pub async fn revoke_session(tx, session_id: &str) -> Result<bool, StoreError>;
pub async fn revoke_user_sessions(tx, user_id: Uuid) -> Result<u64, StoreError>;
```

`touch_session` interval: `min(60, idle_ttl / 2)` seconds, at least 1 (T-3).

`audit.rs`:

```rust
pub struct NewAudit<'a> {
    pub organization_id: Option<Uuid>,
    pub actor_type: ActorType,            // wb_domain::entity
    pub actor_id: Option<Uuid>,
    pub action: &'a str,                  // names of 2.11
    pub target_type: &'a str,             // "app_user", "organization", "workspace", "project", "membership", "audit_record", "installation"
    pub target_id: Option<String>,
    pub outcome: AuditOutcome,
    pub correlation_id: Option<Uuid>,
    pub details: serde_json::Value,       // object; integers, strings, bools, null only; no secret
    pub client_ip: Option<IpAddr>,
}
pub struct AuditRow { /* every column of audit_record */ }
pub async fn append(tx: &Tx<'_>, rec: &NewAudit<'_>) -> Result<AuditRow, StoreError>;
pub async fn list_audit(c, before_seq: Option<i64>, limit: i64) -> Result<Vec<AuditRow>, StoreError>; // chain_seq descending
pub async fn latest_audit(c, action: &str) -> Result<Option<AuditRow>, StoreError>;
```

`append` is the last statement of its transaction, in four statements (PM-3 (b), ADR-0020):
1. `SELECT pg_advisory_xact_lock(0x7762_5f61_7564_6974)` (the ASCII bytes of `wb_audit`). It is the last lock the transaction takes; no caller takes a lock after `append`.
2. `SELECT chain_seq, hash FROM audit_record ORDER BY chain_seq DESC LIMIT 1`, and `SELECT now()`. No row: `chain_seq` 1 and `prev_hash` 32 zero bytes.
3. `hash = SHA-256(prev_hash || canonical_json(record))`, computed in Rust.
4. `INSERT` with explicit `id`, `chain_seq`, `occurred_at` (the `now()` read in step 2), `prev_hash`, `hash`.

Canonical JSON of a record: one JSON object with exactly the keys `action, actorId, actorType, chainSeq, clientIp, correlationId, details, id, occurredAt, organizationId, outcome, targetId, targetType` (written here in byte order; corrected 2026-12-15, the list read `actorId, actorType, action, ...`, which is not byte order: `action` < `actorId` because `i` < `o`. `wb_store::audit::canonical_json` and the independent verifier of `crates/wb-acceptance/tests/a_common/mod.rs` both emit this order, and the fixed vectors of both start `{"action":...,"actorId":...,"actorType":...`), keys sorted by byte value at every level (including inside `details`), no whitespace, absent values as `null`, UUIDs lower-case hyphenated, `occurredAt` as RFC 3339 UTC with exactly 6 fractional digits and `Z` (formatted by hand from the parts of the UTC `OffsetDateTime`, `{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06}Z` with microseconds = `nanosecond() / 1000`; no `time` feature), `clientIp` as its text form, integers as JSON integers, no floats anywhere. The function `audit::canonical_json(&AuditRow) -> Vec<u8>` is public and unit-tested with a fixed record and its expected bytes.

`projects.rs` reads (B-04, W2; used by the guard):

```rust
pub enum ScopeRef { Organization(Uuid), Workspace(Uuid), Project(Uuid) }
pub struct ScopeChain {
    pub organization_id: Uuid, pub workspace_id: Option<Uuid>, pub project_id: Option<Uuid>,
    pub org_role: Option<MemberRole>, pub workspace_role: Option<MemberRole>, pub project_role: Option<MemberRole>,
}
pub async fn scope_chain(c, user_id: Uuid, scope: ScopeRef) -> Result<Option<ScopeChain>, StoreError>;
    // None: the object does not exist or is archived. The roles are the caller's membership rows at each level.
```

Decision (2026-12-15, part B security review, low 5): a `ScopeChain` cannot be constructed outside `wb-store`; `scope_chain` is the only way to get one. Callers read its fields. So `list_members` and every function that takes a chain receive one that the store built from stored rows, never one assembled from request values. The fix wave chooses the Rust form.

`projects.rs` writes and lists (B-11, W5; writers called only from `crate::projects`):

```rust
pub async fn insert_organization(tx, slug: &str, name: &str) -> Result<OrgRow, StoreError>;
pub async fn insert_workspace(tx, org: Uuid, slug: &str, name: &str) -> Result<WorkspaceRow, StoreError>;
pub async fn insert_project(tx, org: Uuid, ws: Uuid, slug: &str, name: &str, description: Option<&str>,
                            repo_url: Option<&str>, created_by: Uuid) -> Result<ProjectRow, StoreError>;
pub async fn upsert_membership(tx, user: Uuid, org: Uuid, ws: Option<Uuid>, project: Option<Uuid>,
                               role: MemberRole, created_by: Uuid) -> Result<MembershipRow, StoreError>;
    // INSERT ... ON CONFLICT (user_id, organization_id, workspace_id, project_id) DO UPDATE SET role = EXCLUDED.role
    // (W0 question 9: the NULLS NOT DISTINCT index is inferred and two NULL workspace_id conflict; read from the
    //  Postgres 15 and 17 source, not stated in the docs, so B-11's store test is the proof)
pub async fn delete_membership(tx, user: Uuid, org: Uuid, ws: Option<Uuid>, project: Option<Uuid>) -> Result<Option<MembershipRow>, StoreError>;
pub async fn lock_organization(tx, org: Uuid) -> Result<bool, StoreError>;   // SELECT ... FOR NO KEY UPDATE (EM 2026-12-15: does not block FK inserts)
    // false: no such organization, or archived. Taken first in the transaction, before any other lock and before audit::append.
pub async fn count_org_admins(tx, org: Uuid) -> Result<i64, StoreError>;     // org-level rows with role admin
    // D-1 (2026-12-15): only rows whose app_user is active (JOIN app_user, status = 'active'); no row lock
pub async fn count_other_active_org_admins(tx, org: Uuid, user: Uuid) -> Result<i64, StoreError>;
    // D-1: the same without the row of `user`; the T-16 check of a demotion or removal
pub async fn list_admin_org_ids(tx, user: Uuid) -> Result<Vec<Uuid>, StoreError>;
    // D-1: live organizations where `user` is active and holds an org-level admin row; id ascending; no lock
pub async fn lock_user_for_update(tx, user: Uuid) -> Result<bool, StoreError>;
    // D-1: SELECT ... FOR UPDATE on the app_user row (disable path only); false: no such user
pub async fn lock_user_key_share(tx, user: Uuid) -> Result<Option<bool>, StoreError>;
    // D-1: SELECT status = 'active' ... FOR KEY SHARE; Some(true) active, Some(false) disabled, None no such user
pub async fn get_membership(c, user: Uuid, org: Uuid, ws: Option<Uuid>, project: Option<Uuid>) -> Result<Option<MembershipRow>, StoreError>;
    // the row exactly at that scope (not inherited); added by B-11 (the last-admin rule needs the role a change replaces),
    // listed here 2026-12-15 after the part B code review (L1)
pub async fn get_project(c, id: Uuid) -> Result<Option<ProjectRow>, StoreError>;
pub async fn list_organizations_for(c, user: Uuid, after: Option<Uuid>, limit: i64) -> Result<Vec<OrgRow>, StoreError>;
    // organizations where the user has a membership at any level; id ascending
pub async fn list_workspaces(c, org: Uuid, after: Option<Uuid>, limit: i64) -> Result<Vec<WorkspaceRow>, StoreError>;
pub async fn list_projects(c, ws: Uuid, after: Option<Uuid>, limit: i64) -> Result<Vec<ProjectRow>, StoreError>;
pub async fn list_members(c, scope: &ScopeChain, after: Option<Uuid>, limit: i64) -> Result<Vec<MembershipRow>, StoreError>;
    // rows exactly at that scope (not inherited), joined with app_user for email and display name; user_id ascending
```

Rows are plain structs with the table columns (B-11 defines `OrgRow`, `WorkspaceRow`, `ProjectRow`, `MembershipRow` with `email` and `display_name`).

Why `FOR NO KEY UPDATE` (recorded 2026-12-15 after the part B reviews; the lock form was the EM's choice during B-11). The lock serialises every change that can remove an organization-level admin: two such transactions on one organization queue on the row, so the second one counts the admins after the first commits (T-16). `FOR UPDATE` would also do that, but it conflicts with the `FOR KEY SHARE` lock that Postgres takes on the referenced `organization` row for every foreign-key insert (a new workspace, project or membership of that organization). `FOR NO KEY UPDATE` does not conflict with `FOR KEY SHARE`, so creating workspaces, projects and memberships never waits for an admin change. Two admin changes still conflict with each other, because `FOR NO KEY UPDATE` conflicts with itself.

Admin re-check under the lock (2026-12-15, part B security review low 4 and code review L4). `guard::check` reads the caller's roles before the write transaction opens. A concurrent change can demote or remove the caller in between. So for a change of an organization-level membership, `set_membership` and `remove_membership` of `crate::projects` take `lock_organization` first and then read the caller's organization-level role again inside the transaction; if the caller is no longer an organization `admin`, the answer is 403 and nothing changes. That 403 is a 403 on a write route, so 3B-05 and 2.11 apply to it as to a guard `Deny`: one `denied` record in its own transaction after the refused one rolled back (the guard wrote none, because it allowed). Changes of workspace-level and project-level memberships take no organization lock and are not re-checked; a concurrent demotion of the caller there races as any read-then-write does. Whether that stays a limit for M1 is open for the EM (section 10.2).

Caller must be active (2026-12-15, review of D-1 and D-2, security L2; EM decision). The under-lock re-check also requires the caller's account to be active: after `lock_organization` and the read of the caller's role, `crate::projects` calls `wb_store::projects::lock_user_key_share(tx, caller)`; anything other than `Some(true)` answers 403, nothing changes, and the 403 appends its `denied` record through `guard::append_denied` like the role check. The lock order of the next paragraph is unchanged: the organization row first, then `app_user` rows (the caller's, then, for a grant of `admin`, the target's; `FOR KEY SHARE` locks do not conflict with each other), then the audit lock. A disable of the caller that holds the caller's row makes the re-check wait and then read `disabled`.

Last active admin and lock order (D-1, approved by the PM on 2026-12-15; binding design in 10.2). One lock order on every path: `organization` rows in ascending id order, then `app_user` rows, then the audit advisory lock last. No path takes an organization lock after a user-row lock. The two `lock_user_*` functions take row locks on `app_user`; they write no column. They live in `wb_store::projects` because they belong to the tenancy lock order, so CI-03 allows them only in `crates/wb-server/src/projects.rs`. The status update stays `wb_store::auth::set_user_status`, called from `api::auth` (the single writer of `app_user`, `docs/p0/07` §4, is unchanged).

Schema check (`migrate.rs`, B-04):

```rust
pub enum SchemaStatus { Current, Missing, Behind { db: u32, binary: u32 }, Ahead { db: u32, binary: u32 }, ChecksumMismatch { version: u32 } }
pub async fn schema_status(c) -> Result<SchemaStatus, StoreError>; // reads schema_migration with the app role (it has SELECT)
```

### 2.6 Session token and cookie (T-3, ADR-0010)

- Token: 32 bytes from the OS CSPRNG, encoded base64url without padding (43 characters). The cookie value is that string.
- `user_session.id` = lower-case hex SHA-256 of the ASCII bytes of the cookie value (64 characters; the frozen CHECK).
- A cookie value that does not match `^[A-Za-z0-9_-]{43}$` is treated as no session (401 on a session route) without a database query.
- Set on login: `Set-Cookie: wb_session=<value>; HttpOnly; Secure; SameSite=Lax; Path=/` (no `Domain`, no `Max-Age`, no `Expires`: the server decides expiry).
- Cleared on logout and on `POST /me/password`: `Set-Cookie: wb_session=; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=0`.
- `Secure` (amended 2026-12-22, "Amendment D-3" of `docs/specs/WB-003.md`): both headers omit `Secure;` only when `WB_PUBLIC_URL` is `http` on a loopback host, and always carry it over `https`. One predicate in `token.rs` serves both and reads the parsed configuration only. `cookie_header` and `clear_cookie_header` therefore take `&PublicUrl`.
- The cookie value is never logged, never stored, never in an audit record. `token.rs` exposes `struct SessionToken(String)` with `Debug` printing `SessionToken(<redacted>)`, `fn generate() -> Result<SessionToken, getrandom::Error>` (as built, 2026-12-15; the contract read `-> SessionToken`, but B-05's own rule is that a `getrandom` error is a 500, never a weaker fallback, so the error is returned to the handler), `fn parse(&str) -> Option<SessionToken>`, `fn session_id(&self) -> String`, `fn cookie_header(&self) -> HeaderValue` and `fn clear_cookie_header() -> HeaderValue`. (Since 2026-12-22, WB-003 amendment D-3: `cookie_header` and `clear_cookie_header` take the parsed public URL.)

### 2.7 Passwords (T-2, ADR-0010)

- Argon2id, version 0x13, stored as the PHC string (`$argon2id$v=19$m=19456,t=2,p=1$...`). Constants in `password.rs`, named and not taken from `Default`: `M_COST_KIB: u32 = 19456`, `T_COST: u32 = 2`, `P_COST: u32 = 1`, output 32 bytes, salt 16 bytes. Source, OWASP Password Storage Cheat Sheet (source commit `4d7a5dbd`, 2026-12-13, read 2026-12-15): "Use Argon2id with a minimum configuration of 19 MiB of memory, an iteration count of 2, and 1 degree of parallelism." The security-reviewer signs the numbers.
- Build: `Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(M_COST_KIB, T_COST, P_COST, Some(32))?)`. Hash with the crate's own salt: `PasswordHasher::hash_password(password_bytes)` with the default `getrandom` feature draws a 16-byte salt from the OS (`phc::Salt::generate()` is the explicit form if the 0.6.0 API needs one). Verify by parsing the stored PHC string and calling `PasswordVerifier::verify_password`; the parameters come from the stored string, so raising them later keeps old hashes valid. Every type is named through `argon2::` re-exports; no direct `password-hash` or `phc` dependency. If an item B-05 needs is not re-exported, B-05 stops and reports (adding `password-hash` 0.6.1 with no features would add no crate to the tree, but only B-01 edits Cargo files).
- No `parallel` feature: p=1, and the hashing pool is bounded by the semaphore below. Worst case memory is about 19 MiB times the permits.
- Rules (`password.rs`, `fn check_new(password: &str, email: &str) -> Result<(), &'static str>`): at least 12 Unicode scalar values, at most 1024 bytes, not only whitespace, not in the bundled list (compared lower-cased), not equal to the email (case-insensitive). The error is a fixed reason text, never the password.
- The bundled list `common-passwords.txt` (B-05, `include_str!`): source SecLists, file `Passwords/Common-Credentials/xato-net-10-million-passwords-100000.txt` at commit `c205c36a445bff37f8e58a9ec829105cd4975c58`; kept are the entries of 12 or more Unicode scalar values, lower-cased, de-duplicated, sorted, one per line. Header lines start with `#` (an entry that itself starts with `#` is dropped) and name the source URL with that commit, the author (Mark Burnett, 2015), the SecLists licence (MIT, covering the collection), and the data licence as found: "public domain per the author's 2015 statement, quoted second-hand; Chưa xác minh". B-05 records the final entry count in the header and in its report. The PM or the EM decides before any release whether that legal basis is enough (WB-004 licence item PM-7).
- Hashing and verifying run in `tokio::task::spawn_blocking` behind a `tokio::sync::Semaphore` of `std::thread::available_parallelism()` permits: `struct Hasher { fn new() -> Hasher; async fn hash(&self, pw: Secret) -> Result<String, HashError>; async fn verify(&self, pw: Secret, phc: Option<&str>) -> bool }`. `phc = None` (unknown email) verifies against a dummy PHC string made at start, so the time does not reveal whether the email exists.
- `struct Secret(String)`: `Debug` prints `Secret(<redacted>)`; no `Display`; no `Serialize`. Request DTOs that carry a password keep the hand-written redacting `Debug` (as `LoginRequest`).
- The API creates non-admin users only. Installation admins come only from `wb-server admin create` (PM-4 (a)).

### 2.8 Login throttle (T-6, T-8)

In memory, one `Throttle` per server, behind a `std::sync::Mutex` (`throttle.rs`):

```rust
pub struct Throttle { /* limits + maps */ }
pub enum Verdict { Allow, Limited { retry_after_seconds: u64 } }
impl Throttle {
    pub fn new(fail_limit: u32, addr_per_minute: u32) -> Throttle;
    pub fn check(&self, email_lower: &str, addr: IpAddr, now: Instant) -> Verdict; // counts the attempt for the address
    pub fn record_failure(&self, email_lower: &str, now: Instant);
    pub fn record_success(&self, email_lower: &str);
}
```

- Per address: at most `addr_per_minute` attempts in any 60-second window; the next answers 429 with `Retry-After` = seconds until the oldest attempt leaves the window.
- Per email: after `fail_limit` consecutive failures, every attempt answers 429 until `last_failure + min(2 s * 2^(failures - fail_limit), 900 s)`; the right password does not get through during that time (3A-17). Success resets the email. A throttled attempt is not a failure and does not extend the delay.
- Client address is the socket peer only; forwarded headers are ignored (T-8; weak behind an edge proxy, documented in A-1).
- Maps are capped at 100 000 entries each; when full, the oldest entry is dropped. `ponytail:` the cap bounds memory; a distributed flood is out of scope (spec risk list). Lost on restart (accepted, T-6).

Changed after the part A reviews (2026-12-15, EM decisions (c) and (b), section 10; the fix wave builds it). Where this list and the text above differ, this list wins. Method names may change in the fix wave; the behaviour is the contract.
- **Reservation.** On `Allow`, `check` counts the attempt as a provisional failure of the email before the password is hashed. So N parallel guesses for one email cannot all pass the limit while their hashes run. A success clears the email (as before); a confirmed failure keeps the provisional count and is not counted twice.
- **Address key.** An IPv6 peer is keyed by its /64 prefix; an IPv4-mapped IPv6 address (`::ffff:a.b.c.d`) is keyed as the IPv4 address. IPv4 is keyed by the full address.
- **Eviction.** Expired entries (address windows older than 60 s, email delays that have lapsed with no new failure) are purged first. When a map is still full, the least recently used entry is evicted through an index kept beside the map. No step scans the whole map while holding the mutex.
- **Transition.** A `Limited` verdict tells the caller whether it is the transition into the limited state: the first 429 of an address window, or the first 429 of an email delay. The handler audits only that one (2.11). Later 429s of the same window or delay are counted only in `wb_auth_logins_total{outcome="throttled"}`.
- **Throttled work.** A throttled attempt does not look up the user and does not hash.
- **Second user: `POST /me/password` (EM decision (d)).** The same `Throttle` instance guards it, keyed by the caller's email (lower-cased) and the socket address. The counters are shared with login: a wrong current password is a failure of that email, and a throttled login email also throttles its password change, and the reverse. When throttled, the route answers the 403 `auth.forbidden` body of a wrong current password, without hashing, audited on the transition only. No 429 is declared on that route and C5 does not change.

### 2.9 HTTP: error body, codes, status matrix (T-15)

Error body: `{"error":{"code":string,"message":string,"field"?:string}}`, unchanged C5 `ErrorResponse`. `field` only when one field is at fault. No request id in the body (02 §6.1, 09 §5 as changed on 2026-12-15); the id is in `X-Request-Id`.

Codes (`api/error.rs`, a separate set outside `wb_domain::error::ErrorCode`):

| Status | `code` | `field` | Message (fixed text, no value from the request) |
|---|---|---|---|
| 400 | `input.invalid` | the field, when known | which rule failed |
| 401 | `auth.unauthenticated` | - | "authentication required", or for login "invalid email or password" (identical body in the three cases of 3A-15) |
| 403 | `auth.forbidden` | - | "not allowed" |
| 403 | `request.origin_mismatch` | - | "origin not allowed" |
| 404 | `not_found` | `userId` only in 3B-11 | "not found" |
| 409 | `conflict.duplicate` | `slug` or `email` | "already exists" |
| 409 | `conflict.last_admin` | - | "an organization needs at least one admin" |
| 409 | `conflict.concurrent_change` | - | "the account changed during the request; retry" (row added 2026-12-15: `POST /me/password` compare-and-set miss, 2.9 note below; disable that lost three races, D-1) |
| 413 | `request.too_large` | - | "request body too large" |
| 415 | `request.unsupported_media_type` | - | "content type must be application/json" |
| 421 | `request.misdirected` | - | "host not served" |
| 429 | `rate.limited` | - | "too many attempts"; header `Retry-After: <seconds>` |
| 500 | `internal.error` | - | "internal error" (detail only in the log, without values) |
| 503 | `service.not_ready` | - | the failed check names, comma-separated (M1: `database`) |

`ApiError` (`error.rs`) is the one error type of handlers and layers: `pub struct ApiError { status: StatusCode, code: &'static str, message: &'static str, field: Option<String>, retry_after: Option<u64> }` with constructors per row (`ApiError::invalid(field: Option<&str>, msg)`, `unauthenticated()`, `login_failed()`, `forbidden()`, `origin_mismatch()`, `not_found()`, `not_found_field(f)`, `duplicate(field)`, `last_admin()`, `conflict_changed()` (added 2026-12-15), `too_large()`, `unsupported_media_type()`, `misdirected()`, `rate_limited(secs)`, `internal()`, `not_ready(&'static str)`), `impl IntoResponse`, and `impl From<StoreError>` (`UniqueViolation` on a slug or email constraint becomes `duplicate` with that field; anything else `internal`, logged with the store error's `Display`).

Status matrix, by predicates on `RouteSpec` (B-02 implements them in `routes.rs` and declares them in `openapi.rs`; Q-01 tests them):

| Status | Declared on |
|---|---|
| 400 | request body present, or a list route (`limit`, `cursor`) |
| 401 | `permission.needs_session()`, plus `login` and `getMetrics` |
| 403 | `permission.can_refuse()`, plus every method other than GET (the `Origin` check) |
| 404 | a path parameter, plus `getMetrics` (token not configured) |
| 409 | every method other than GET (unchanged) |
| 413, 415 | every method other than GET |
| 421, 500 | every operation |
| 429 (with `Retry-After` header) | `login` only |
| 503 | `getReadyz` only |

Not declared: the 404 of an unmounted route (it is not served yet, 3B-27) and the 404 that replaces 405 (below).

Added after the part A reviews (2026-12-15, section 10), all inside the statuses already declared, so C5 does not change:
- `POST /me/password` answers 409 when the stored hash changed between the check of the current password and the write (compare-and-set, EM decision (a)). 409 is already declared on every method other than GET. The fix wave names the `code` string and adds its row to the table above; code-reviewer checks it is a fixed text.
- A request body not received within 10 s answers 400 `input.invalid` with a fixed message and no `field` (400 is declared where a body is present).
- A request not answered within 30 s answers 500 `internal.error`; the log line carries `kind` `request_timeout` (500 is declared on every operation).

Router behaviour that every task relies on:
- A path that matches no mounted route, and a mounted path with a method that is not mounted, both answer 404 `not_found` (`fallback` and `method_not_allowed_fallback`). No 405 is ever sent.
- A path parameter that is not a UUID answers 404 `not_found` (no 400: the object cannot exist).
- A query that does not parse answers 400 `input.invalid` with `field` `limit` or `cursor`.
- Every 4xx and 5xx body is the error body above, including the ones the framework would make itself (3B-29).

### 2.10 Middleware stack and start sequence (B-08)

Order, outermost first; each step answers by itself and stops the request when it refuses:
1. Request id: a UUIDv7 per request, in the request extensions and in `X-Request-Id` of every response, including 421 and 404 (3B-29).
2. Access log and metrics: one log line per request with `kind` `access`, `method`, `route` (the matched route pattern from `MatchedPath`, or `<unmatched>`), `status`, `duration_ms`, `request_id`; never the raw path, the query, a header value or a body (3C-07). Increments `wb_http_requests_total{route,method,status}` with the same `route` value; `method` is one of `GET`, `HEAD`, `POST`, `PUT`, `DELETE`, `PATCH`, `OPTIONS`, else `OTHER`, so a client cannot grow the label set. `MatchedPath` is visible here because steps 1 to 5 are added with `Router::layer`, which runs after routing and also wraps both fallbacks (W0 question 1, read from the axum 0.8.9 source). Never wrap the finished `Router` from outside: routing has not run there. For an unmatched path `MatchedPath` is absent and the value is `<unmatched>`. Conditional fallback, used only if B-08's unit test of this step fails: the session layer (step 6) records the route into a response extension that this step reads.
3. Host check: the `Host` header must be one of: the authority of `WB_PUBLIC_URL`, `127.0.0.1:<listen port>`, `localhost:<listen port>`. Otherwise 421 (3A-07). Applies to every route, `/healthz` included (consequence for WB-004: health probes and scrapers send one of these hosts).
4. `Origin` and content type, for every method other than GET and HEAD: `Origin` must equal the origin of `WB_PUBLIC_URL`; when that host is `127.0.0.1` or `localhost`, the other loopback form with the same scheme and port is accepted too. Missing or other: 403 `request.origin_mismatch`. When the request has a body (`Content-Length` above 0, or `Transfer-Encoding`), `Content-Type` must be `application/json` (parameters such as `charset=utf-8` allowed): otherwise 415. A POST without a body needs no `Content-Type` (3A-08).
5. Body limit 64 KiB: a larger `Content-Length` answers 413 at once; `ApiBody` reads at most 64 KiB and answers 413 beyond (T-7).
6. Session layer (`api::auth::session`, a `route_layer`): finds the `RouteSpec` of the matched (method, path) in `ROUTES`; if `permission.needs_session()`, resolves the `wb_session` cookie (2.6) with `get_session_user`, calls `touch_session`, and puts a `Caller` into the request extensions; no valid session: 401 `auth.unauthenticated`. No `ROUTES` row for the (method, path): pass the request through unchanged, so a method that is not mounted reaches the 404 fallback of 2.9 (a mounted route without a row cannot exist once CI-08 is green). This case does occur: `Router::route_layer` wraps each MethodRouter's own fallback, so a wrong method on a mounted path runs this layer. As built (B-08, 2026-12-15), two refinements. (a) The row must also be mounted: `router::build` passes the set of mounted (method, path) pairs (`SessionState.mounted`), and a `ROUTES` row that is only planned passes through like a missing row. Without this, a planned method whose label needs a session, on a partly mounted path, would answer 401 instead of the 404 of 2.9 and 3B-27 (the layer runs for it, see above). (b) `HEAD` is looked up as `GET`, because axum serves `HEAD` through the `GET` handler; so a `HEAD` request never skips the session check of its `GET` route. Other methods (`PATCH`, `OPTIONS`, ...) have no row and pass through to the 404 fallback. No `MatchedPath` in this layer is a bug and answers 500 (fail closed).
7. Handler, in this order: path parameters (`IdPath`, 404 when not a UUID); `guard::check` exactly once (2.13) unless its label is `public`, `authenticated` or `metrics.bearer`; then the body (`ApiBody::parse`, 2.12) and query; then the work. Authorization comes before body validation, so a caller without the permission gets 403 or 404 (and the `denied` record of 3B-05), never a 400 that confirms the route accepted the input shape.

`router::build` assembles in this order: one `.route(path, method_router)` per distinct path (registering one path twice panics in axum, so mounts are grouped by path first); `.method_not_allowed_fallback(not_found)` (it applies only to MethodRouters registered before the call); `.fallback(not_found)`; `.route_layer(step 6)`; then `.layer(...)` for steps 5 to 1, so step 1 is the outermost. B-08 unit tests prove, with `tower::ServiceExt::oneshot`: a wrong method on a mounted path answers 404 `not_found` with `X-Request-Id`; a bad `Host` on that request and on an unmatched path answers 421; the access line of a request to `/api/v1/projects/{uuid}` carries `route` byte-equal to `/api/v1/projects/{projectId}`, and an unmatched path carries `<unmatched>`. The ordering of `method_not_allowed_fallback` against the layers is derived from source, not tested upstream, hence these tests.

The listener is served with connect info (`SocketAddr`), so `extract::ClientIp` is the socket peer: `axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).with_graceful_shutdown(signal)` (both available with the features of 2.1; the combination is believed to compile and B-08 confirms).

`api::serve::run(config: Config, mounts: Vec<Mount>) -> Result<(), ServeError>` (start sequence of `serve`; every refusal exits 1 before binding). As built (2026-12-15) it is `pub async fn run`: `main` is not async and owns the Tokio runtime (`block_on` in `main.rs`), so `openapi`, `--version` and usage start no runtime. Before calling it, `main.rs` runs `check_mounted` (2.14). Steps:
1. Configuration already validated by `Config::from_env` (3A-01, 3A-03).
2. `Db::connect(&WB_DATABASE_URL, 16)` (2.5: refuses `sslmode=require`, pings once), then `schema_status`: anything but `Current` exits 1 naming the versions or the migration (3A-02). A refused URL or a database that cannot be reached at start also exits 1, the message prefixed `WB_DATABASE_URL: ` and never containing the URL.
3. The three switches: compare with `details` of `latest_audit("install.config_changed")`; different or none: append one record, `actor_type` `system`, `details` `{"cliLoginEnabled":b,"apiKeyToPersonalNodes":b,"apiKeyRelayVerified":b}` (3A-31).
4. Build the router from `mounts` (2.14), bind `WB_HTTP_ADDR`, log one line `kind` `startup` with the bound address, the version, the public URL, `db` = `Db::target()` and `db_tls` = `"off"` (T-11: the operator sees that the database link is clear text), then serve until SIGTERM or SIGINT, then drain and exit 0.

Timeouts (added 2026-12-15 after the part A reviews, EM decision (e); the fix wave builds them):
- Body read: 10 s for the whole body; past it, 400 `input.invalid` with a fixed message (2.9).
- Per request: 30 s; past it, 500 `internal.error` and one log line with `kind` `request_timeout` (no path, query or header value, as step 2). The access line and `wb_http_requests_total` of that request carry status 500; code-reviewer checks that the timeout sits inside step 2 so they do.
- Drain: after SIGTERM or SIGINT the server stops accepting and waits at most 30 s for open requests, then drops what is left and exits.
- Header read: no timeout at M1. `axum::serve` builds hyper without a timer, so hyper's header-read timeout cannot be set. A slow client can hold a connection open while it sends headers. Known ceiling, recorded in `docs/p0/08` §16 and section 5. Upgrade path: replace `axum::serve` with an own accept loop on `hyper-util` (`TokioTimer`, `header_read_timeout`), a later ticket.
- `failpoints` build: `serve` logs one `warn` line listing the armed failpoints (2.3).

### 2.11 Audit actions and refusals (T-9; A-1 records the names in `docs/p0/08` §12)

| Action | When | `target_type` / `target_id` | Organization | `details` |
|---|---|---|---|---|
| `auth.login` | every login attempt that reaches the credential check; a throttled attempt only when it is the transition into the limited state (2.8; changed 2026-12-15, ratified by the PM 2026-12-15, see below) | `app_user` / user id when the email exists, else none; none on a throttled record (the throttle answers before the user lookup) | none | `{"reason": "ok" or "bad_password" or "unknown_email" or "disabled" or "throttled"}`; never the email when it does not exist (it may be a mistyped password), never the password or token |
| `user.created` | `POST /users`, `admin create` | `app_user` / new id | none | `{"isInstallationAdmin": bool}` |
| `user.disabled` | disable | `app_user` / id | none | `{"sessionsRevoked": n}` |
| `user.password_reset` | reset-password | `app_user` / id | none | `{"sessionsRevoked": n}` |
| `user.password_changed` | `POST /me/password` | `app_user` / caller | none | `{"sessionsRevoked": n}` |
| `organization.created` | create | `organization` / id | its id | `{"slug": s}` |
| `workspace.created` | create | `workspace` / id | org id | `{"slug": s}` |
| `project.created` | create | `project` / id | org id | `{"slug": s, "workspaceId": id}` |
| `membership.set` | `PUT .../members/{userId}` | `membership` / membership id | org id | `{"userId": id, "role": r, "scope": "organization" or "workspace" or "project"}` |
| `membership.removed` | `DELETE .../members/{userId}` | `membership` / membership id | org id | `{"userId": id, "scope": ...}` |
| `audit.read` | `GET /audit-records` answered 200 | `audit_record` / none | none | `{"limit": n}` |
| `install.config_changed` | `serve` start, values differ or no earlier record | `installation` / none | none | the three switches |

- Success records are appended in the same transaction as the action, as its last statement; if `append` fails, the action rolls back and the answer is 500 (3A-27, 3B-07).
- A 403 on a state-changing route appends one record with the action the caller attempted, `outcome` `denied`, in its own transaction after the refused one rolled back (3B-05). A 401 or 404 appends nothing, except login.
- Refusals per window (D-2, approved by the PM on 2026-12-15; binding design in 10.2; the bullet above holds with this limit). Only the first 403 of a 60-second window per (actor id, attempted action) appends the `denied` record; later 403s of the same actor and action inside the window append nothing. Every 403 on a write route, audited or not, counts in `wb_authz_denied_total{action}` (2.16). The answer stays 403, never 429. The gate is inside `guard::append_denied`, so it covers the guard's `Deny` and the under-lock 403 of 2.5. Login and `POST /me/password` keep the throttle rule below. Reason: under the old rule any signed-in user could append an unbounded number of immutable rows, each under the one global audit lock.
- Suppressed refusals leave a log line (2026-12-15, review of D-1 and D-2, security L1; EM decision). A 403 that the window suppresses writes one structured log line (2.16) with `kind` `authz_denied_suppressed` and the fields `actor_id`, `action` and `organization_id` (none for an installation-level action), at level `info`. It is telemetry, not audit: it is outside `audit_record` and its hash chain, and the actor id is in the log event, never a metric label. So every 403 leaves an actor trace: the audited first one in `audit_record`, each suppressed repeat in the log, as long as `WB_LOG_LEVEL` is `info` (the default, 2.3) or lower; an operator who sets `warn` or `error` drops these lines (a known limit of this fix).
- Failed logins append `outcome` `denied` in their own transaction. If that append fails, login answers 500.
- Throttled attempts (changed 2026-12-15 after the part A security review, EM decision (b); ratified by the PM on 2026-12-15 through the reply "ok" to the proposal "Chấp nhận WB-003 phần A, duyệt ghi kiểm toán lần bị giới hạn chỉ khi chuyển trạng thái, khoá tài khoản giữ như hiện tại"). A throttled login appends one `auth.login` `denied` record with reason `throttled` only on the transition into the limited state: the first 429 of an address window, or the first 429 of an email delay. Later 429s of that window or delay append nothing; they are counted only in `wb_auth_logins_total{outcome="throttled"}`. A throttled attempt does not look up the user and does not hash. The same rule applies to a throttled `POST /me/password` (2.8): one `user.password_changed` `denied` record on the transition only. Reason: under the old rule one address could append an unbounded number of immutable rows, each under the one global audit lock, which fills the disk and starves the connection pool.
- `actor_type` `user` with the caller's id for HTTP actions; `system` with no id for `admin create` and `install.config_changed`. `client_ip` is the socket peer for HTTP actions.

### 2.12 Extractors and validation (B-07)

- `ApiBody`: an extractor that only reads the raw bytes (2.10 step 5); `fn parse<T: DeserializeOwned>(&self) -> Result<T, ApiError>` parses with `serde_json::from_slice::<T>`, called by the handler after `guard::check` (2.10 step 7); every DTO has `deny_unknown_fields`. Syntax error, wrong type or invalid UTF-8: 400 `input.invalid` without `field`; `unknown field` or `missing field`: 400 with `field` set to the name serde reports. `ponytail:` the field name is taken from serde's message text (`unknown field \`x\``); a structured error path needs `serde_path_to_error`, add it if the message format changes.
- No `axum::Json` and no `axum::extract::Query` (the `json` and `query` features are off, 2.1). Responses with a JSON body go through `pub fn json_response<T: Serialize>(status: StatusCode, body: &T) -> Response` in `extract.rs`: `serde_json::to_vec`, header `Content-Type: application/json`; a serialisation failure answers `ApiError::internal()`.
- `PageQuery { limit: i64, cursor: Option<String> }`, parsed by hand from `uri.query()` (`PageQuery::from_uri(&Uri) -> Result<PageQuery, ApiError>`): split on `&`, each pair on the first `=`; keys other than `limit` and `cursor` are ignored; a key given twice is 400 with that `field`; no percent-decoding is done, so a value containing `%` or `+` is 400 with that `field` (neither a decimal `limit` nor a base64url cursor needs encoding); an empty value is 400 with that `field`. `limit`: ASCII digits only, default 50, 1 to 200, else 400 `field` `limit`. Cursor: base64url without padding of either 16 bytes (a UUID, for id-ordered lists) or 8 bytes big-endian (a `chain_seq`, for audit). `fn uuid_cursor(&self) -> Result<Option<Uuid>, ApiError>` and `fn seq_cursor(&self) -> Result<Option<i64>, ApiError>`; a wrong length or encoding is 400 `field` `cursor`. `nextCursor` is present only when the page is full (`items.len() == limit`) and is the cursor of the last item.
- `IdPath`: path parameters read with `axum::extract::RawPathParams` (no feature needed) and parsed with `Uuid::parse_str`; not a UUID, or any rejection, is 404.
- `ClientIp(IpAddr)`: from `ConnectInfo<SocketAddr>`.
- `validate.rs` (pure, unit-tested): `slug(field, s)`: `^[a-z][a-z0-9-]{0,62}$`; `name(field, s)`: 1 to 200 Unicode scalar values after trimming, no control and no bidi characters (the set of `docs/p0/08` §3 `abs-path`), stored trimmed; `description`: at most 2000, same character rule, empty means none; `email`: 3 to 254 bytes, exactly one `@`, no whitespace, no control characters, stored as given (the column is `citext`); `repo_url`: the D29 rules of `wb_domain::command` (absolute `https://`, host present, no user info, no fragment), reimplemented here because that function is private in the frozen C2; `role(s)`: one of the four role names, else 400 `field` `role`.
- `repo_url` tightened (2026-12-15, part B security review, low 3; EM decision): on top of the D29 rules, `validate::repo_url` also refuses bidi characters (the same set as `name`), an unclosed `[` in the host (a broken IPv6 literal), and any query (`?`); a fragment (`#`) stays refused as D29 says; each is 400 with `field` `repoUrl`. This tightens the input rule of 3B-22 at the `wb-server` layer only: `wb_domain::command` (D29, frozen C2) is not changed, so the daemon's own check of `docs/p0/08` §9a stays as D29 says until a C2 change aligns it. Not refused at save time: an IP-literal host or a host that resolves to a private range; that is the clone-time network check of `docs/p0/08` §9a (M2 and later).
- Cursor validity (2026-12-15, part B code review, M4): a cursor is accepted when it decodes as above (right length and encoding). A well-formed cursor that no earlier answer produced is accepted as a position in the order of the list; it reveals nothing, because the list is still filtered by the caller's memberships. So "a cursor that is not from a previous answer" in 3B-23 means "not decodable as a cursor of this section". Signed or opaque cursors are out of M1.

### 2.13 Permission check (B-06, B-08)

`policy.rs` (pure, no IO; unit tests prove 3B-18):

```rust
pub struct ScopeRoles { pub org: Option<MemberRole>, pub workspace: Option<MemberRole>, pub project: Option<MemberRole> }
pub enum Decision { Allow, Deny, Hidden }
pub fn role_grants(role: MemberRole, perm: Permission) -> bool;      // the role table of docs/p0/08 §2
pub fn is_installation_permission(perm: Permission) -> bool;         // user.manage, org.create, secret.write, audit.read, node.enroll_shared
pub fn decide(perm: Permission, is_installation_admin: bool, roles: Option<&ScopeRoles>) -> Decision;
```

`decide`: an installation permission is `Allow` when `is_installation_admin`, else `Deny` (no scope). A scoped permission with `roles` absent or all three `None` is `Hidden`; when any role on the chain grants the permission it is `Allow`; otherwise `Deny` (every role holds `scope.read`, so a member who lacks the permission sees 403, not 404). Roles inherit downward: the organization role applies to every workspace and project of it, the workspace role to its projects. `is_installation_admin` gives nothing at scope level (PM-2 (b)).

`guard.rs`, the one function every handler with a permission label calls:

```rust
pub enum Target { Installation, Scope(wb_store::projects::ScopeRef) }
pub async fn check(state: &AppState, caller: &Caller, perm: Permission, target: Target,
                   deny_action: Option<&'static str>) -> Result<Option<ScopeChain>, ApiError>;
```

It loads the chain with `wb_store::projects::scope_chain` (object missing: 404), calls `policy::decide`, maps `Deny` to 403 and `Hidden` to 404, and on `Deny` with `deny_action` set appends the `denied` record of 2.11 in its own transaction (append failure: 500). Handlers pass `deny_action` on state-changing routes and `None` on reads. It returns the chain on `Allow` so the handler uses the stored organization and workspace ids, never ids from the body (3B-01, 3B-19).

Note (D-2, approved by the PM on 2026-12-15): the `denied` append of `check` goes through `append_denied`, which holds the per-window gate and the metric (2.11, 10.2 D-2). `check` itself is unchanged.

Note (2026-12-15, part B code review, M6; EM decision): the fix wave merges duplicate helpers, among them a `guard::check_scope` for scope targets. For the rule "one `guard::check` per handler" (section 5), a call of `guard::check_scope` counts as that one call; code-reviewer reads it so.

### 2.14 Router, mounts, planned routes (B-08, B-09, B-12)

```rust
// api/router.rs
pub struct Mount { pub method: routes::Method, pub path: &'static str, pub handler: axum::routing::MethodRouter<AppState> }
pub fn build(state: AppState, mounts: Vec<Mount>) -> axum::Router;   // groups by path, applies 2.10
pub fn check_mounted(mounted: &[(routes::Method, &str)], planned: &[(routes::Method, &str)]) -> Vec<String>;
    // empty when: every mounted pair is a ROUTES row and is not planned; mounted ∪ planned = ROUTES; no duplicate.
    // Each problem is one line naming the (method, path).
pub fn planned() -> Vec<(routes::Method, &'static str)>;              // parses planned-routes.txt (include_str!)
```

- `api/planned-routes.txt`: one `METHOD /path` per line, the ROUTES rows not mounted, sorted. After part A it holds 54 lines; after part B 38.
- `api/mounts.rs`: `pub fn all() -> Vec<Mount>` concatenating `ops::mounts()`, `auth::handlers::mounts()`, `auth::users::mounts()`, `audit::mounts()` (part A), then `tenancy::mounts()` and `members::mounts()` (part B); and `pub const MAX_PLANNED: usize` (54, then 38). Its unit tests: `check_mounted(all(), planned())` is empty (3B-24) and `planned().len() <= MAX_PLANNED` (3B-27, "can only shrink"; lowering the constant is the only allowed edit).
- Every handler module exposes `pub fn mounts() -> Vec<Mount>`.
- As built (2026-12-15, `d50bf0c`): `planned()` lives in `router.rs`, next to `pub fn parse_planned(text: &str) -> Result<Vec<(Method, &'static str)>, String>` (blank lines and `#` lines skipped; a line that is not a `ROUTES` row is an error naming its number); `planned()` panics on such an error. `check_mounted(all(), planned())` also runs at every `serve` start, in `main.rs` (`serve_command`) after `Config::from_env` and before `serve::run`: a non-empty result exits 1 with `route table: ...` before the database is opened or anything listens. `MAX_PLANNED` is `#[cfg(test)]`: only the unit test of `mounts.rs` reads it. B-12 lowers it to 38 and keeps it test-only. `router::build` also hands the session layer the set of mounted (method, path) pairs (`SessionState.mounted`, see 2.10 step 6).

Mounted at the end of part A (13): `POST /api/v1/auth/login`, `POST /api/v1/auth/logout`, `GET /api/v1/me`, `POST /api/v1/me/password`, `GET /api/v1/users`, `POST /api/v1/users`, `POST /api/v1/users/{userId}/disable`, `POST /api/v1/users/{userId}/reset-password`, `GET /api/v1/audit-records`, `GET /api/v1/openapi.json`, `GET /healthz`, `GET /readyz`, `GET /metrics`. Added in part B (16): `GET` and `POST /api/v1/organizations`, `GET` and `POST /api/v1/organizations/{orgId}/workspaces`, `GET` and `POST /api/v1/workspaces/{wsId}/projects`, `GET /api/v1/projects/{projectId}`, and the nine `members` routes.

`AppState` (`api/state.rs`, `Clone`, cheap): `db: Arc<wb_store::Db>` (as built; the contract read `db: wb_store::Db`, but `Db` is not `Clone`), `config: Arc<Config>`, `hasher: Arc<Hasher>`, `throttle: Arc<Throttle>`, `metrics: Arc<Metrics>`, `denied_window: Arc<guard::DenyWindow>` (D-2, 2026-12-15; 10.2), `listen_port: u16`; built by `AppState::new(db: Db, config: Config, listen_port: u16)`. `Caller` (request extension), 7 fields as built: `user_id: Uuid`, `email: String`, `display_name: String`, `is_installation_admin: bool`, `session_id: String`, `client_ip: Option<IpAddr>`, `request_id: Option<Uuid>`. The last two were added by B-08 (2026-12-15; the contract listed five), because the guard writes the `denied` record of 2.11 with the socket peer and the correlation id and its signature carries neither. The session layer fills them from `ConnectInfo` and the `RequestId` extension; `None` only in unit tests without connect info. `Caller` is also an extractor: a handler without the extension answers 401 (fail closed).

### 2.15 Routes of WB-003 (C5 after B-02)

All bodies JSON with `deny_unknown_fields`. Errors: the matrix of 2.9 applies to every route; listed below are the cases each route produces. Local and hosted mode answer the same (3B-28).

```
POST /api/v1/auth/login                      Permission: public (08 §2)
Body: { "email": string, "password": string }
200: UserDto; Set-Cookie of 2.6; a valid session cookie sent with the request is revoked first (3A-14)
Errors: 400 input.invalid, 401 auth.unauthenticated (wrong password, unknown email, disabled: identical bodies),
        403 request.origin_mismatch, 413, 415, 429 rate.limited + Retry-After
Audit: auth.login, every attempt that reaches the credential check; a throttled one only on the transition (2.11, changed 2026-12-15)
Race (2026-12-15, EM decision (a)): the login transaction starts with a compare-and-set on the app_user row:
        the password_hash is the one just verified and status is active. A reset, change or disable that
        commits while the password is hashed wins; the login then fails as a wrong password (401, identical body).

POST /api/v1/auth/logout                     Permission: authenticated
Body: none. 204; revokes the session; clears the cookie
Errors: 401, 403 request.origin_mismatch

GET /api/v1/me                               Permission: authenticated
200: UserDto. Errors: 401

POST /api/v1/me/password                     Permission: authenticated (new, PM-4 (a), 08 §2)
Body: ChangePasswordRequest { "currentPassword": string, "newPassword": string }
204; sets the hash, revokes every session of the caller in the same transaction, clears the cookie
Errors: 400 input.invalid field newPassword (rules of 2.7), 401, 403 auth.forbidden (wrong current password; nothing changes; audited denied),
        403 request.origin_mismatch, 409 (stored hash changed since the check, compare-and-set; 2.9), 413, 415
Audit: user.password_changed
Throttle (2026-12-15, EM decision (d)): the login throttle of 2.8, keyed by the caller's email and the socket
        address. Throttled: the 403 auth.forbidden body of a wrong current password, no hashing, audited on the
        transition only (2.11). No 429 on this route; C5 unchanged.

GET /api/v1/users?limit&cursor               Permission: user.manage (installation)
200: UserPage { "items": UserDto[], "nextCursor"?: string }   (id ascending)
Errors: 400 limit|cursor, 401, 403 auth.forbidden

POST /api/v1/users                           Permission: user.manage
Body: CreateUserRequest { "email": string, "displayName": string 1-200, "password": string }
201: UserDto (isInstallationAdmin false; never a password or hash field)
Errors: 400 field email|displayName|password, 401, 403 (audited denied user.created), 409 conflict.duplicate field email, 413, 415
Audit: user.created
Hashing (2026-12-15, EM decision (f)): the password is hashed before the transaction opens, so no pool
        connection is held while Argon2id runs. The same holds for reset-password and for admin create.

POST /api/v1/users/{userId}/disable          Permission: user.manage
Body: none. 200: UserDto (status disabled); revokes every session of that user in the same transaction
Errors: 401, 403 (audited denied), 404, 409 conflict.last_admin (D-1: the user is the last active org-level admin
        of a live organization; nothing changes, sessions stay live), 409 conflict.concurrent_change (D-1: lost the
        race to a concurrent promotion three times; nothing changes)
Audit: user.disabled
D-1 (2026-12-15, binding design in 10.2): the transaction locks the user's admin organizations in id order, then
        the app_user row FOR UPDATE, re-reads the set and starts again if it grew (at most 3 attempts). 409 is
        already declared on this operation (2.9 matrix: every method other than GET), so C5 does not change.

POST /api/v1/users/{userId}/reset-password   Permission: user.manage
Body: ResetPasswordRequest { "password": string }
200: UserDto; sets the hash; revokes every session of that user in the same transaction
Errors: 400 field password, 401, 403 (audited denied), 404, 413, 415
Audit: user.password_reset
Hashing: before the transaction opens (as POST /users). An installation admin may reset the password of
        any user, another installation admin included, without that user's current password (6.7; known limit, section 10).

GET /api/v1/audit-records?limit&cursor       Permission: audit.read (installation)
200: AuditRecordPage { "items": AuditRecordDto[], "nextCursor"?: string } newest first (chain_seq descending)
Errors: 400 limit|cursor, 401, 403 auth.forbidden (not audited: a read)
Audit: audit.read, in the same transaction as the read

GET /api/v1/openapi.json                     Permission: authenticated. 200: the committed document
GET /healthz                                 Permission: public. 200 {"status":"ok"} without touching the database
GET /readyz                                  Permission: public. 200 {"status":"ok"} when ping and schema_status Current; else 503 service.not_ready "database"
GET /metrics                                 Permission: metrics.bearer. Token empty: 404. Header "Authorization: Bearer <token>" compared in
                                             constant time; wrong or missing: 401. 200 text/plain; version=0.0.4; charset=utf-8 with wb_http_requests_total and wb_auth_logins_total{outcome}
```

Part B:

```
GET /api/v1/organizations?limit&cursor       Permission: authenticated, filtered by membership at any level
200: OrganizationPage (id ascending). Errors: 400 limit|cursor, 401

POST /api/v1/organizations                   Permission: org.create (installation)
Body: CreateOrganizationRequest { "slug", "name" }
201: OrganizationDto; same transaction: membership admin for the caller, created_by caller (PM-2 (b))
Errors: 400 field slug|name, 401, 403 (audited denied organization.created), 409 conflict.duplicate field slug (slugs are unique across the installation), 413, 415
Audit: organization.created
D-1 (2026-12-15; architect addition, EM to confirm, 10.2 rule 4): before the insert the caller's app_user row is
        locked FOR KEY SHARE and its status read; disabled (a disable won the race): 401 auth.unauthenticated, nothing written.

GET /api/v1/organizations/{orgId}/workspaces?limit&cursor   Permission: scope.read on the organization
200: WorkspacePage. Errors: 400, 401, 404 (no role at the organization)

POST /api/v1/organizations/{orgId}/workspaces               Permission: org.manage on the organization
Body: CreateWorkspaceRequest { "slug", "name" }
201: WorkspaceDto (organizationId from the path's stored row)
Errors: 400 field slug|name or unknown field, 401, 403 (audited denied workspace.created), 404, 409 duplicate slug in the organization, 413, 415
Audit: workspace.created

GET /api/v1/workspaces/{wsId}/projects?limit&cursor          Permission: scope.read on the workspace
GET /api/v1/projects/{projectId}                             Permission: scope.read on the project
POST /api/v1/workspaces/{wsId}/projects                      Permission: project.create on the workspace
Body: CreateProjectRequest { "slug", "name", "description"?, "repoUrl"? }
201: ProjectDto (organizationId and workspaceId from the stored workspace row; created_by caller)
Errors: as for workspaces; 409 duplicate slug in the workspace
Audit: project.created

GET /api/v1/{scope}/{id}/members?limit&cursor   scope ∈ organizations, workspaces, projects. Permission: scope.read
200: MembershipPage { "items": MembershipDto[], "nextCursor"? }; rows exactly at that scope

PUT /api/v1/{scope}/{id}/members/{userId}       Permission: member.manage
Body: PutMemberRequest { "role": "admin"|"maintainer"|"operator"|"viewer" }
200: MembershipDto. Org-level change away from admin of the last admin: 409 conflict.last_admin (lock the organization row first, T-16)
Errors: 400 field role, 401, 403 (audited denied membership.set), 404 (no role on the scope), 404 field userId (unknown user), 409, 413, 415
Audit: membership.set
D-1 (2026-12-15, 10.2): the last-admin count takes only active users. An org-level PUT with role admin locks the target's
        app_user row FOR KEY SHARE after the organization lock and reads its status; disabled: 404 field userId (as an
        unknown user; EM-approved sub-decision), nothing written. Other roles and levels: unchanged.

DELETE /api/v1/{scope}/{id}/members/{userId}    Permission: member.manage
204. Last org-level admin: 409 conflict.last_admin
Errors: 401, 403 (audited denied membership.removed), 404 (no role on the scope; unknown user; no such membership), 409
Audit: membership.removed
Org-level PUT and DELETE (2026-12-15, part B reviews): under the organization lock the caller's own org-level
        role is read again; no longer admin: 403, audited denied as above (2.5, "Admin re-check under the lock").
Enrolment by id (2026-12-15, part B security review; by design, docs/p0/08 §2): an admin of the scope may PUT
        any existing user id, member of the organization or not, and the 200 answer and GET .../members show that
        user's email and display name.
```

New or changed DTOs (B-02, `dto.rs`; schema names are part of C5):
- `UserDto` gains `"status": "active"|"disabled"`.
- `UserPage`, `CreateUserRequest` (Debug redacts `password`), `ResetPasswordRequest` (redacts), `ChangePasswordRequest` (redacts both).
- `MembershipDto { userId, email, displayName, role, organizationId, workspaceId?, projectId?, createdAt }`, `MembershipPage`, `PutMemberRequest { role }` (the schema lists the four values; the Rust field is `String`, checked by `validate::role`, so a wrong value is 400 with `field` `role`).
- `AuditRecordDto { id, chainSeq, organizationId?, occurredAt, actorType, actorId?, action, targetType, targetId?, outcome, correlationId?, details, clientIp? }`, `AuditRecordPage`. Hashes are not exposed at M1.
- `getMe`, `listUsers`, `createUser`, `disableUser` (response), `resetUserPassword`, the members routes, `listAuditRecords`: generic bodies replaced by these schemas (additive, change-procedure "Generic bodies").

### 2.16 Logging and metrics (B-03)

- `logging::init(format, level, service: &'static str, version: &'static str, instance_id: Uuid)`: JSON lines on stdout, one object per line with exactly the top-level keys `ts` (RFC 3339 UTC, millisecond precision, `Z`, as `docs/p0/09` §6), `level`, `service`, `version`, `instance_id`, `kind`, `msg`, `target`, plus event fields; `kind` defaults to `log`. Text format only when `WB_LOG_FORMAT=text`. Panics are logged through the same writer (3A-32).
- Implementation, no new crate: `logging.rs` implements `tracing::Subscriber` itself (`tracing` 0.1.45 is in the tree) and installs it with `tracing::subscriber::set_global_default`. `tracing-subscriber` cannot rename `timestamp` to `ts` or `message` to `msg` (W0 question 5), and M1 uses events only, no spans. Rules: `enabled` compares the level with `WB_LOG_LEVEL` and returns `false` for every span callsite; `new_span` still returns a fixed `Id::from_u64(1)` and `record`, `record_follows_from`, `enter`, `exit` do nothing, so spans that dependencies create (hyper, h2, deadpool) are tolerated and ignored; `event` collects the fields with a `tracing::field::Visit` into a `serde_json::Map`, maps `message` to `msg`, takes `kind` from a field of that name, never lets any other event field replace one of the eight fixed keys (the colliding field is dropped), and writes the object plus `\n` with one `write_all` on a locked stdout. Panics: `std::panic::set_hook` emits one `error` event with `kind` `panic`, the payload text and the location. Records of the `log` crate (tokio-postgres) are not bridged and so not printed.
- Never logged: request bodies, query strings, header values, cookie values, passwords, tokens, the database URL with its password (log `Db::target()` only, 2.5, never the URL text).
- Event `authz_denied_suppressed` (2026-12-15, review of D-1 and D-2, security L1): one `info` line per 403 that the D-2 window suppresses, with `actor_id`, `action`, `organization_id` (2.11). A log event, not a metric label: `wb_authz_denied_total` keeps the one label `action`.
- `metrics::Metrics`, hand-written Prometheus text exposition, no crate (two series at M1, three families after D-2; T-10 (c), section 9 item 7):

```rust
pub struct Metrics { /* Mutex<BTreeMap<(String, &'static str, u16), u64>>, one AtomicU64 per login outcome */ }
impl Metrics {
    pub fn new() -> Metrics;
    pub fn http_request(&self, route: &str, method: &str, status: u16); // method capped here as 2.10 step 2;
        // &str, not axum's Method: CI-02 allows axum only under api/ (3C-01)
    pub fn login(&self, outcome: &'static str);   // "ok", "bad_password", "unknown_email", "disabled", "throttled" (2.11)
    pub fn render(&self) -> String;
}
```

`render` writes, for each family, `# HELP`, `# TYPE <name> counter`, then one line per series sorted by labels, label values escaped (`\` as `\\`, `"` as `\"`, newline as `\n`); `wb_auth_logins_total` always lists its five outcomes, zero included. Third family (D-2, approved by the PM on 2026-12-15; 2.11, 10.2): `wb_authz_denied_total{action}`, method `authz_denied(&self, action: &str)`, one counter per name of `WRITE_ACTIONS` (the list lives in `metrics.rs`, beside the login outcomes, and `api::guard` imports it; moved there from `api::guard` by the fix wave of the review of D-1 and D-2, code L4, EM decision 2026-12-15, so no module outside `api` depends on `api` for it; the eight write actions of 2.11 are: `membership.removed`, `membership.set`, `organization.created`, `project.created`, `user.created`, `user.disabled`, `user.password_reset`, `workspace.created`), always all eight, zero included; an action outside that list is not counted, so the label set is fixed. The `route` label takes only registered templates and `<unmatched>`, so the set is bounded by the route table. `/metrics` answers with `Content-Type: text/plain; version=0.0.4; charset=utf-8`.

### 2.17 Harness (Q-02; used by Q-03, Q-04, Q-05)

`crates/wb-acceptance/tests/support/` (a module each test file includes with `mod support;`):
- Database: reuses `crates/wb-store/tests/common/mod.rs` through `#[path = "../../../wb-store/tests/common/mod.rs"] mod db;` (`TestDb::create`, owner and app URLs, seeds). Missing `WB_TEST_*` variables fail the test, never skip it.
- Binary: `WB_SERVER_BIN` if set, else `<workspace>/target/wb-acceptance/debug/wb-server`, built with `--features failpoints` by `scripts/check.sh` (D-01). Missing binary: the test fails with the build command in the message. The harness never builds it and never uses `CARGO_BIN_EXE_*` (that name does not exist in `wb-acceptance`, and a dev-dependency on `wb-server` is impossible).
- `Server::start(opts: ServerOpts) -> Server`: `ServerOpts` carries the owner and app URLs explicitly (from a `TestDb` in most tests; from the second cluster in FJ-4), so the harness never reads or sets process environment for them. It picks a free loopback port, runs `wb-server migrate` with the owner URL once per database, starts `wb-server serve` with the app URL, `WB_PUBLIC_URL` (`http://127.0.0.1:<port>` by default, or the hosted form of 3B-28), the limits (`WB_LOGIN_FAIL_LIMIT=1000000`, `WB_LOGIN_ADDR_PER_MINUTE=1000000` unless the test sets them), `WB_METRICS_TOKEN` when asked, `WB_FAILPOINTS` when asked; stdout and stderr to a per-test log directory under `target/wb-acceptance/logs/<test name>/`; waits for `/healthz`. `Server::restart()` (FJ-3), `Server::stop()`.
- Hosted form for 3B-28: `WB_PUBLIC_URL=https://wb.test` and requests carrying `Host: wb.test` and `Origin: https://wb.test` over plain HTTP to the loopback port (TLS is the edge proxy's job, 01 §4.2).
- `Client`: sends any method, path, headers (it sets `Host` and `Origin` as a browser would unless the test overrides them), raw body bytes; keeps the last `wb_session` value it received; returns status, headers and body bytes. Built on the `hyper-util` legacy client (`hyper_util::client::legacy::Client::builder(TokioExecutor::new()).pool_max_idle_per_host(0).build_http()`) with `http_body_util::Full<bytes::Bytes>` bodies: zero new crates (all in the lock through `tonic`), `Host` set by hand is kept (the builder adds one only when absent), no cookie jar, no redirect following. `pool_max_idle_per_host(0)` so a restarted server (FJ-3) never meets a stale pooled connection. `Set-Cookie` is read raw with `headers().get_all(SET_COOKIE)`.
- `admin_create(db, email, password_line) -> Output` runs the command with the password on stdin.
- Seeds: every `Server` registers its seeds (the test passwords, every cookie value the `Client` received, the metrics token). `Server::finish().await` (called at the end of every test) stops the server, checks that every stdout line parses as the JSON object of 2.16 (3A-32), then scans the log directory, a `pg_dump --data-only` of the test database (`$WB_PG_BIN/pg_dump` with the owner URL) and the test's artifact directory (empty at M1) for every seed (3C-06). A found seed fails the test naming the file and line or the table. `Drop` without `finish` panics unless the thread is already panicking. The scan runs before `TestDb` drops the database.
- Test names start with the criterion id: `t3a01_...`, `t3b24_...`, `t3c06_...`, `ci02_...`, so the output of `scripts/check.sh` shows which criteria ran (3C-09).
- Note (2026-12-15, part C reviews; EM decision, fix wave of 10.3): the seed scan looked for each seed only in its raw form and its JSON-escaped and `COPY`-escaped forms (Q-02 code). It also looks for the standard and the URL-safe base64 encoding of each seed, its percent-encoded form, and its first 16 characters. As fixed in the working tree (the architect read `support/scan.rs`; committed in `737e0b6`, EM's `scripts/check.sh` run green with 1056 tests): base64 without padding, at each of the three byte offsets a seed can have inside a longer base64 text (only the characters that do not depend on the neighbouring bytes); percent-encoding with upper- and lower-case hex and `+` for a space; the 16-character prefix (`PREFIX_LEN`) of the raw and the JSON-escaped form, only for a seed of 24 characters or more (`PREFIX_MIN_LEN`). Limits: a seed shorter than 24 characters has no prefix needle, so a log that cuts a short seed is not found; other encodings (hex, gzip, encryption) are a known ceiling (section 5). Architect: confirmed (section 3.1 item 28).

## 3. Tasks

**R-01 Crate pins and facts**
- Owner: tech-researcher. Tier: standard. securityReview: false.
- Files: none (report to the EM).
- Do: answer the thirteen questions of 2.1 with sources; flag any answer that changes a contract of section 2.
- Covers: inputs for B-01, B-05, B-11, Q-02, Q-05.
- Status: done 2026-12-15; folded into sections 2, 3 and 9 by the solution-architect.

**E-1 README lines**
- Owner: EM. Files: `.claude/README.md` (section 7).

**A-1 Fold the technical answers into `docs/p0`**
- Owner: solution-architect. Tier: standard. securityReview: true (security sections).
- Files: `docs/p0/01-system-context-deployment.md` (§9.1), `docs/p0/08-security-sandbox.md` (§11, §12), `docs/p0/09-error-handling-observability.md` (§9), `docs/p0/10-implementation-plan-acceptance-tests.md` (§7.3), `docs/adr/0010-local-accounts-sessions-audit-hash-chain.md` (status line only, a dated note pointing to the aligned text).
- Do: 01 §9.1: the variables of 2.3 (new: session TTLs, throttle limits, `WB_FAILPOINTS`; `WB_MASTER_KEY_FILE` not required until the ticket that uses it). 08 §11: password input from stdin or a no-echo terminal prompt (T-5, aligning 08 §11, ADR-0010 and 01 §9.1), cookie format of 2.6, throttle of 2.8 and the T-8 limit behind an edge proxy, the Host and Origin rules of 2.10. 08 §12: the action table of 2.11 and the refusal rule. 09 §9: `/readyz` checks at M1 (T-12). 10 §7.3: failpoint `store.audit_fail` in FJ-5, harness of 2.17 (T-13, T-14).
- Covers: the documentation gaps listed in the spec; no criterion.
- Status: done 2026-12-15, together with the W0 fold. Also touched, because W0 decisions changed them: `docs/p0/09` §6 (own `tracing::Subscriber` at M1) and §7 (hand-written text, label caps), `docs/p0/10` §7.2 (native harness of 2.17), and one wrong cross-reference in ADR-0020 ("hợp đồng 2.6" read 2.5). No C1 to C6 file changed.

**B-01 Dependencies, versions, module layout**
- Owner: backend-engineer. Tier: mechanical. securityReview: true (new dependencies).
- Files: `Cargo.toml`, `Cargo.lock`, every `crates/*/Cargo.toml`, `crates/wb-server/src/main.rs` (only the `mod` lines of 2.2), `crates/wb-server/src/api/mod.rs`, `crates/wb-server/src/api/auth/mod.rs`, `crates/wb-server/src/node_gateway/mod.rs`, the empty files of 2.2, `crates/wb-store/src/lib.rs`, `crates/wb-workflow/src/lib.rs`.
- Do: 2.1 and 2.2, exactly the table of 2.1; nothing from its "must NOT" list. Empty files hold one doc comment naming the task that fills them. Report: the lockfile diff as a list of added crates with versions (compare with the expected list of 2.1; name the crate that pulls any surprise), `cargo tree -p wb-server -e normal`, `cargo tree -e features` for the three binaries (no `failpoints`, no `axum/json`, no `axum/query`, no `argon2/parallel`), and two source checks in the fetched crates under `~/.cargo/registry/src/` after resolving: (a) in `argon2-0.6.0`, whether `PasswordHash` (or its 0.6 name), `PasswordHasher`, `PasswordVerifier`, `Params`, `Algorithm`, `Version` and, if needed, `Salt` are reachable through some `argon2::` path (B-05 needs them; if not, apply the conditional exception of 2.1); (b) in `deadpool-postgres-0.14.2`, which type implements `deadpool_postgres::GenericClient` (`ClientWrapper` or `Object`), so the `&*conn` or `&conn` form of 2.5 is fixed before W2. Prove `cargo +1.88.0 check --workspace --all-targets` if that toolchain is installed, else report it skipped; `rtoolbox` 0.0.6 declares no MSRV and `time` 0.3.55 declares exactly 1.88, so this check is the only proof for them. If `deadpool-postgres` 0.14.2 does not resolve with `tokio-postgres` 0.7.19 or does not build, stop and report; the EM decides on 0.15.0.
- Covers: base for every criterion; 3C-08 (shared version).

**B-02 C5 change: route 67, statuses, typed bodies**
- Owner: backend-engineer. Tier: critical. securityReview: true (C5, permission labels).
- Files: `crates/wb-server/src/api/routes.rs`, `crates/wb-server/src/api/dto.rs`, `crates/wb-server/src/api/openapi.rs`, `crates/wb-server/openapi.json`.
- Do: add `POST /api/v1/me/password` (`changeMyPassword`, tag `auth`, label `authenticated`, body `ChangePasswordRequest`, 204) after `getMe`; the status matrix of 2.9 as `RouteSpec` predicates and their declarations (with `Retry-After` on login's 429); the DTOs of 2.15; widen the 409 description. Update the inline tests of `routes.rs` and `openapi.rs` (66 becomes 67; the health and metrics assertions follow the matrix). Regenerate `openapi.json` with `cargo run -q -p wb-server -- openapi > crates/wb-server/openapi.json`. Do not edit `docs/p0/contracts/freeze.json`: the live freeze test is red from this merge until A-2 (the planned red window).
- Covers: 3A-25 (route), 3B-29 (declared shapes), T-15; with Q-01.

**B-03 Configuration, logging, metrics**
- Owner: backend-engineer. Tier: standard. securityReview: true (refusals, secrets in logs).
- Files: `crates/wb-server/src/config.rs`, `crates/wb-server/src/logging.rs`, `crates/wb-server/src/metrics.rs`.
- Do: 2.3 (with unit tests for every rule, including that `ConfigError` text never contains a value), 2.16.
- Unit tests for 2.16: a JSON line has exactly the eight keys plus event fields, `message` becomes `msg`, an event field named `ts` does not replace `ts`, a span created before an event does not break the line; `render` output for a fixed set of counts is compared byte for byte, including escaping and a method outside the known set counted as `OTHER`.
- Covers: 3A-01, 3A-03 (rules), 3A-32 (format), 3A-33 (rendering).

**B-04 Store core**
- Owner: backend-engineer. Tier: critical. securityReview: true (audit chain, sessions, concurrency).
- Files: `crates/wb-store/src/db.rs`, `crates/wb-store/src/failpoint.rs`, `crates/wb-store/src/auth.rs`, `crates/wb-store/src/audit.rs`, `crates/wb-store/src/projects.rs` (reads only), `crates/wb-store/src/migrate.rs` (schema check only), new test files `crates/wb-store/tests/store_auth.rs`, `crates/wb-store/tests/store_audit.rs`.
- Do: 2.5. Tests on the throwaway cluster: `append` from 20 concurrent transactions gives consecutive `chain_seq` and a linked `prev_hash` (the store-level half of 3A-28); a rolled-back transaction consumes no `chain_seq`; `canonical_json` fixed vector; session expiry by the Postgres clock; `StoreError` `Display` of a unique violation contains no row value; `Db::connect` refuses `sslmode=require` and `sslmode=verify-full` with `StoreError::Config`, connects with no `sslmode` and with `sslmode=prefer`, and no error text contains the URL or its password (2.5). The first compile also settles the `&*conn` or `&conn` call form of 2.5; report it.
- Covers: 3A-02 (status), 3A-13, 3A-21, 3A-27 and 3B-07 (failpoint), 3A-28, 3A-31 (latest record).

**B-05 Auth primitives**
- Owner: backend-engineer. Tier: critical. securityReview: true (passwords, tokens, throttle).
- Files: `crates/wb-server/src/api/auth/password.rs`, `crates/wb-server/src/api/auth/throttle.rs`, `crates/wb-server/src/api/auth/token.rs`, `crates/wb-server/src/api/auth/common-passwords.txt` (built as 2.7 says, with its header).
- Do: 2.6, 2.7, 2.8 with unit tests (rules per case, PHC prefix `$argon2id$v=19$m=19456,t=2,p=1$`, verify against the dummy, a hash made with other parameters still verifies, throttle windows with an injected `Instant`, token format and session id). Tokens: `getrandom::fill(&mut [0u8; 32])`, encoded with `base64::engine::general_purpose::URL_SAFE_NO_PAD`; a `getrandom` error is a 500, never a weaker fallback. Download the SecLists file at the pinned commit into a scratch directory, filter it there, and commit only the filtered file; record the entry count.
- Covers: 3A-09, 3A-10, 3A-17 (logic), 3A-20 (malformed value), 3A-23 (password rules).

**B-06 Policy function**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/policy.rs`.
- Do: 2.13 first block. Unit tests transcribe the role table of `docs/p0/08` §2 independently and compare every (role, permission) pair; tests for inheritance and for `Hidden` versus `Deny`.
- Covers: 3B-18 (fully, by unit test), 3B-03, 3B-04, 3B-16, 3B-17 (logic).

**B-07 HTTP primitives**
- Owner: backend-engineer. Tier: standard. securityReview: true (input validation at the trust boundary).
- Files: `crates/wb-server/src/api/error.rs`, `crates/wb-server/src/api/extract.rs`, `crates/wb-server/src/api/validate.rs`.
- Do: 2.9 (`ApiError` and codes), 2.12. Unit tests per rule and per code.
- Covers: 3B-19, 3B-22, 3B-23 (rules), 3B-29 (body).

**B-08 Server wiring**
- Owner: backend-engineer. Tier: critical. securityReview: true (Host, Origin, session resolution, default deny, guard).
- Files: `crates/wb-server/src/api/middleware.rs`, `crates/wb-server/src/api/state.rs`, `crates/wb-server/src/api/router.rs`, `crates/wb-server/src/api/guard.rs`, `crates/wb-server/src/api/ops.rs`, `crates/wb-server/src/api/serve.rs`, `crates/wb-server/src/api/auth/session.rs`.
- Do: 2.10, 2.13 (guard), 2.14 (`Mount`, `build`, `check_mounted`, `planned`), `ops::mounts()` for `/healthz`, `/readyz`, `/metrics`, `/api/v1/openapi.json`. Unit tests in `router.rs`: `check_mounted` on a list with an extra scratch route names it (3B-25), on a missing row, on a duplicate; the router tests of 2.10 (wrong method gives 404 with `X-Request-Id`, bad `Host` gives 421 on a wrong method and on an unmatched path, `MatchedPath` byte-equal to the C5 template, `<unmatched>`). Unit tests for the Host and Origin rules, and for the metrics bearer compare (right token, wrong token of the same length, different length).
- Covers: 3A-02 (refusal), 3A-05, 3A-06, 3A-07, 3A-08, 3A-20, 3A-21 (layer), 3A-31, 3A-33, 3B-24, 3B-25, 3B-26, 3B-29, 3C-07.

**B-09 Auth handlers, commands, mount list**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/api/auth/handlers.rs`, `crates/wb-server/src/main.rs`, `crates/wb-server/src/api/mounts.rs`, `crates/wb-server/src/api/planned-routes.txt`.
- Do: login, logout, `GET /me`, `POST /me/password`, `admin_create` (2.4, 2.15, 2.11); the commands of 2.4. Password input of `admin create` in `main.rs`: `std::io::stdin().is_terminal()` (`std::io::IsTerminal`) decides; terminal: `rpassword::prompt_password` twice, a mismatch exits 1; not a terminal: read one line from stdin, strip one trailing `\n` or `\r\n` only, nothing else (rpassword's behaviour on a non-terminal is undocumented, so it is never called then). The value goes straight into `Secret`; `mounts::all()` with `MAX_PLANNED = 54` and the 54-line planned list. Depends on B-10 in the same wave only through `auth::users::mounts()` and `audit::mounts()` (2.14).
- Covers: 3A-04, 3A-09 to 3A-16, 3A-18, 3A-19, 3A-25, 3A-26 (CLI), 3B-24, 3B-27 (list), 3C-08 (`wb-server`).

**B-10 Users and audit routes**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/api/auth/users.rs`, `crates/wb-server/src/api/audit.rs`.
- Do: the four users routes and `GET /audit-records` of 2.15, each with one `guard::check` call.
- Covers: 3A-22, 3A-23, 3A-24, 3A-26 (HTTP), 3A-27, 3A-29, 3A-30.

**B-11 Tenancy writes and the `projects` module**
- Owner: backend-engineer. Tier: critical. securityReview: true (tenancy, concurrency, last admin).
- Files: `crates/wb-store/src/projects.rs` (writes and lists), `crates/wb-server/src/projects.rs`, new test file `crates/wb-store/tests/store_projects.rs`.
- Do: the writers of 2.5 (upsert by `ON CONFLICT`, W0 question 9 answered yes; the store test below is the proof); `crate::projects` holds one function per write route (`create_organization`, `create_workspace`, `create_project`, `set_membership`, `remove_membership`) that opens the transaction, writes, applies T-16 (`lock_organization` then `count_org_admins` before changing an org-level admin row), appends the audit record last and commits. Store tests: two concurrent identical upserts leave one row, run for an organization-level membership (NULL `workspace_id` and `project_id`) and for a workspace-level one; two concurrent removals of the last two admins leave one.
- Covers: 3B-06, 3B-07, 3B-09, 3B-12, 3B-15, 3B-21.

**B-12 Tenancy routes**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/api/tenancy.rs`, `crates/wb-server/src/api/mounts.rs`, `crates/wb-server/src/api/planned-routes.txt`.
- Do: the seven tenancy routes of 2.15; add `tenancy::mounts()` and `members::mounts()` to `all()`; remove the 16 part B rows from the planned list; `MAX_PLANNED = 38`. Depends on B-13 in the same wave only through `members::mounts()`.
- Covers: 3B-01 to 3B-04, 3B-08, 3B-10, 3B-16, 3B-17, 3B-19, 3B-20, 3B-22, 3B-23, 3B-27.

**B-13 Member routes**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/api/members.rs`.
- Do: the nine members routes of 2.15 through `crate::projects`.
- Covers: 3B-04, 3B-11 to 3B-15.

**B-14 Part C code**
- Owner: backend-engineer. Tier: mechanical. securityReview: false.
- Files: `crates/wb-workflow/src/orchestrator.rs`, `crates/wb-workflow/clippy.toml`, `crates/wb-daemon/src/main.rs`, `crates/wb-worker/src/main.rs`.
- Do: `orchestrator.rs` holds one doc comment (T-17), no logic. `clippy.toml`: `disallowed-methods` for `std::time::SystemTime::now`, `std::time::Instant::now`, `rand::random`, `rand::rng`, `uuid::Uuid::new_v4`, `uuid::Uuid::now_v7`, each with a reason ("workflow code takes time and randomness from its context", `docs/p0/05`). `rand::thread_rng` is not listed: it does not exist in `rand` 0.10.5 (`rand::rng` replaced it). Every `rand::*` and `uuid::*` entry carries `allow-invalid = true`, for example `{ path = "rand::random", reason = "...", allow-invalid = true }`: clippy resolves paths against every crate loaded in the compilation (`rand` reaches `wb-workflow` through `wb-store` and `tokio-postgres`), and `uuid::Uuid::new_v4` does not resolve without the `v4` feature, which would print a warning that `-D warnings` may turn into an error. The two `std` entries always resolve and keep `allow-invalid` off, so a typo there still shows. `--version` and usage in the daemon and worker (2.4); nothing else in them.
- Covers: 3C-03 (config), 3C-08 (daemon, worker).
- Status: done in `9123667`. Note (2026-12-15, part C reviews; EM decision, fix wave of 10.3): the six entries above left gaps (`UNIX_EPOCH.elapsed()`, `Instant::elapsed`, `RandomState`, `time::OffsetDateTime::now_utc`, `std::thread::sleep`). `clippy.toml` adds `disallowed-types` for `std::time::Instant`, `std::time::SystemTime` and `std::collections::hash_map::RandomState`, and `disallowed-methods` entries for `time::OffsetDateTime::now_utc` (with `allow-invalid = true`, as for `rand` and `uuid`) and `std::thread::sleep`, each with a reason. The usage text of the daemon and worker follows the 2.4 note.
- Final state (2026-12-15; the architect read `crates/wb-workflow/clippy.toml` in the working tree; committed in `737e0b6`, EM's `scripts/check.sh` run green with 1056 tests). Known limit of the security re-review (L-3, 10.3; WB-006 proposed): `#![allow(clippy::disallowed_*)]` or a `.clippy.toml` in `wb-workflow` is not named by CI-07. QA's CI-07 mutation cases showed that `std::time::UNIX_EPOCH.elapsed()`, `HashMap::new()` and `HashSet::new()` passed clippy with the first `clippy.toml` of the fix wave (architect remark 3 of 10.3, confirmed). The EM added to `disallowed-methods`: `std::time::SystemTime::elapsed`, `std::time::SystemTime::duration_since`, `std::time::Instant::elapsed`, `std::collections::HashMap::new`, `std::collections::HashSet::new` (all `std`, no `allow-invalid`). `ci07_clippy.rs` has 13 tests, green (QA report), among them scratch-crate cases for `SystemTime::UNIX_EPOCH.elapsed()`, `std::time::UNIX_EPOCH.elapsed()`, `HashMap::new()` and `HashSet::new()`.
- Limits, recorded (10.3, architect remark 3): `HashMap::default()`, `HashMap::with_capacity`, `HashMap::from`, `Default::default()` and `collect()` into a `HashMap` or `HashSet` are not proven caught; `REQUIRED_STD` and `REQUIRED_EXTERNAL` of CI-07 hold only the six entries above, so deleting `sleep`, `now_utc`, `duration_since`, `Instant::elapsed` or one of the three types passes CI-07 (the `UNIX_EPOCH` and `HashMap`/`HashSet` entries are pinned by their mutation cases). Neither blocks 3C-03: `wb-workflow` has no logic at M1 (T-17). Follow-up when `wb-workflow` gets logic: `disallowed-types` for `std::collections::HashMap` and `std::collections::HashSet` (workflow code would use `BTreeMap`), and every `clippy.toml` entry in the required lists.

**Q-01 OpenAPI tests to 67 routes**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-server/tests/openapi.rs`.
- Do: add row 67 to the transcribed table (66 becomes 67); assert the status matrix of 2.9 per operation from the transcribed table, independently of `routes.rs`; assert `Retry-After` on login's 429. Merges in the same wave as B-02.
- Covers: 3B-29 (declared), T-15.

**Q-02 Acceptance harness**
- Owner: qa-engineer. Tier: critical. securityReview: true (seed scan, process spawning).
- Files: `crates/wb-acceptance/tests/support/mod.rs`, `crates/wb-acceptance/tests/support/server.rs`, `crates/wb-acceptance/tests/support/client.rs`, `crates/wb-acceptance/tests/support/scan.rs`, `crates/wb-acceptance/tests/harness_selftest.rs`.
- Do: 2.17. The self-test proves the scan on a fixed log file with a planted seed and on a clean one, and the JSON-line check on a bad line, without a server.
- Covers: 3A-32 and 3C-06 (mechanism), base for Q-03 to Q-05.

**Q-03 Part A tests**
- Owner: qa-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-acceptance/tests/a_startup.rs`, `a_postgres_down.rs`, `a_http_edges.rs`, `a_accounts_cli.rs`, `a_sessions.rs`, `a_throttle.rs`, `a_users.rs`, `a_audit.rs`, `a_logs_metrics.rs` (all under `crates/wb-acceptance/tests/`).
- Do: one test per criterion, parameterised per case. `a_postgres_down.rs` uses its own cluster and never stops the shared one: it runs `scripts/pg-test-cluster.sh start` with `WB_PG_PORT=54331` and `WB_PG_DIR=$TMPDIR/wb-pg-test-54331` set on that child process only, reads the two URLs from the `env` file the script writes, passes them in `ServerOpts` (no `TestDb`, so `crates/wb-store/tests/common/mod.rs` is not touched), uses `stop` and `start` for FJ-4, and `destroy` at the end. `a_throttle.rs` is the only file with small limits. 3A-28 sends 20 concurrent audited requests and reads `audit_record` with the owner URL.
- Covers: 3A-01 to 3A-33.

**Q-04 Part B tests**
- Owner: qa-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-acceptance/tests/b_tenancy.rs`, `b_members.rs`, `b_input.rs`, `b_routes.rs`, `b_at01.rs`.
- Do: one test per criterion. `b_routes.rs`: for every `ROUTES` row (parsed from the committed `openapi.json`, not from code) assert 401 without a session on mounted non-public rows (3B-26), 404 on planned rows and that the planned set equals `planned-routes.txt` (3B-27), and the error body and `X-Request-Id` for each status seen in parts A and B (3B-29). 3B-20 notes that organization slugs are unique across the installation, so the "another parent" case is proved for workspaces and projects. `b_at01.rs` runs the AT-01 sequence in the local and the hosted configuration (3B-28).
- Covers: 3B-01 to 3B-17, 3B-19 to 3B-29 (3B-18 is proved by B-06's unit tests; 3B-24 and 3B-25 also by B-08's and B-09's unit tests).

**Q-05 Part C guard checks**
- Owner: qa-engineer. Tier: standard. securityReview: true (CI guards).
- Files: `crates/wb-acceptance/tests/ci02_modules.rs`, `ci03_writers.rs`, `ci06_migrations.rs`, `ci07_clippy.rs`, `ci11_features.rs`, `c_seed_scan.rs`, `c_access_log.rs`; and `crates/wb-server/tests/version.rs`, `crates/wb-daemon/tests/version.rs`, `crates/wb-worker/tests/version.rs` (each runs its own binary through `CARGO_BIN_EXE_<name>`, which exists only in the binary's own crate, and compares with `env!("CARGO_PKG_VERSION")`, the shared workspace version).
- Do: each checker is a pure function over file paths and text, run on the real tree (exits clean) and on mutated input (names the file and line), as WB-001 did. CI-02 rules of 3C-01 (framework id literals allowed after `#[cfg(test)]` and under `tests/`). CI-03: every call `wb_store::auth::<writer>(` only under `crates/wb-server/src/api/auth/`, `wb_store::projects::<writer>(` only in `crates/wb-server/src/projects.rs`, and no `use wb_store::auth` or `use wb_store::projects` anywhere in `wb-server` (2.5 naming rule). CI-07: a temporary crate under the test's temp directory with a copy of `crates/wb-workflow/clippy.toml` and a file calling only `SystemTime::now()` (no `rand` call: the temporary crate has no dependency, so it needs no registry fetch), `cargo clippy -- -D warnings` fails on that line. CI-11: `cargo tree -e features` for `wb-server`, `wb-daemon`, `wb-worker` with default features lists neither `failpoints` nor `temporal-spike`. 3C-08: the three `version.rs` tests. 3C-06: a server whose test prints a seed to the log fails the scan, naming the place. 3C-07: request `/api/v1/projects/<id>?token=secret-value`, read the access line.
- Covers: 3C-01 to 3C-08.
- Status: done in `9123667`. As built (deviations, section 3.1 items 17 to 22): the shared lexer and file walk are in `crates/wb-acceptance/tests/ci_scan/mod.rs`, a file outside the list above; CI-07's scratch crate is under `target/ci07` (inside the git-ignored target directory), not under a temp directory; CI-11 runs `cargo tree -p <bin> -e normal,build --prefix none --format '{p} [{f}]'` per binary, because `cargo tree -e features` does not print the root package's own features; CI-02's known `frameworkId` literals are `claude-code` and `codex` only (`claude_code` and `acp` are adapter kinds, not `frameworkId` values); 3C-06's "a seed printed to the log" is simulated by appending a line that holds the seed to the server log before the scan; `c_access_log.rs` uses the `b_common` helpers.
- Note (2026-12-15, part C reviews; EM decisions, fix wave of 10.3): CI-03 takes the scope of 2.5 ("CI-03 scope, widened"). The scanners cover `extern crate`, `#[path]`, `include!`, aliasing re-exports (`pub use axum as ...`) and raw identifiers (`r#...`); the mechanism is the fix wave's. As fixed in the working tree (final state; the architect read the rule tables of `ci02_modules.rs`, `ci03_writers.rs`, `ci06_migrations.rs`, `ci07_clippy.rs` and `ci11_features.rs`; committed in `737e0b6`, EM's `scripts/check.sh` run green with 1056 tests), `ci02_modules.rs` names `extern crate` of `wb_store`, `axum`, `tonic` or `wb_proto`, any `#[path]` attribute, and any `include!` except `include!(concat!(env!("OUT_DIR"), ..))` in `crates/wb-proto/src/lib.rs` (the prost output), plus `pub use axum as ..` and `pub use tonic as ..`; the shared lexer reads `r#axum` as `axum`. The walk skips only the top-level `crates/<crate>/target`; the test exemption is `crates/<crate>/tests/` only; the `#[cfg(test)]` exemption of the literal rule covers only the module body. CI-06 refuses a down word of its list as the whole first or last word of a migration slug, and ignores `.DS_Store`. CI-07 requires the six entries of B-14 exactly (`REQUIRED`) and allows extra entries. CI-11 also runs `cargo tree --workspace --target all` with the same refusal, so a feature enabled only for a non-host target shows too. The seed scan follows the 2.17 note.
- Final state, added to the note above (2026-12-15):
  - `KNOWN_FRAMEWORK_IDS` holds `claude-code`, `codex`, `langgraph`, `crewai` and `openai-agents` (architect remark 2 of 10.3; fixed in `737e0b6`); `custom`, `native` and `acp` are legal anywhere (section 3.1 item 20).
  - The `include!` exception is checked by form and file: only `include!(concat!(env!("OUT_DIR"), ..))` with the literal `OUT_DIR`, only in `crates/wb-proto/src/lib.rs` (section 3.1 item 26).
  - The shared lexer (`ci_scan`) reads a char literal (`'a'`, `'\n'`, `'\u{..}'`, `'"'`) apart from a lifetime (`'a`); the char-literal finding is fixed.
  - CI-03 names a `wb_store` path built by a macro (2.5, "CI-03 scope, widened").
  - CI-06 down words: `down`, `undo`, `revert`, `rollback`, `reverse`, `rewind`, as the whole first or last slug word; middle words are legal (section 3.1 item 27).
  - CI-11 runs both listings, per binary and workspace-wide, with `--target all`; `WORKSPACE_ALLOWED` is empty (section 3.1 item 29).
  - `ci07_clippy.rs` has 13 tests (B-14 note).
  - `ci02_modules.rs` runs in 14 to 27 s (section 3.1 item 30).
  - Known limits found by the security re-review of `737e0b6` (M-1 to M-3, L-1 to L-6 of 10.3) and by its code review (M-a, L-a to L-g of 10.3, 2026-12-16) are not fixed in M1; WB-006 "CI guard hardening" is proposed for them. The code review's M-b is fixed: CI-11 runs `cargo tree --locked` without `--offline` (section 3.1 item 29). These checkers catch honest mistakes; deliberate evasion by an insider or an injected agent is covered by human review, not by the scans.

**D-01 Check command**
- Owner: devops-engineer. Tier: standard. securityReview: true (CI).
- Files: `scripts/check.sh`.
- Do: before `cargo test --workspace`, a step `cargo build -q -p wb-server --features failpoints --target-dir target/wb-acceptance` and `export WB_SERVER_BIN=target/wb-acceptance/debug/wb-server` (absolute path). Add `cargo clippy -p wb-server --features failpoints --target-dir target/wb-acceptance -- -D warnings`, so the feature-only code is linted too. Keep every existing step. The second cluster for FJ-4 is started and stopped by the test itself, not by this script. Every step prints its `==>` line.
- Covers: 3C-09; 3C-04 (the failpoints build never shares the default target directory).
- Status: summary step (section 1, "Remaining for part C" item 3) done in `9123667`. Note (2026-12-15, part C reviews; EM decisions, fix wave of 10.3): `unset CLIPPY_CONF_DIR` before the clippy steps; summary keys `3B=t3b24`, `CI-08=t3b26`, `CI-08=t3b27` and `CI-10=t3c06`; a minimum count for `t3c08` of 9 (EM answer: three tests in each of the three binary crates; the summary cannot tell the crates apart, so it counts the total); an informational line for CI-05 and CI-12. Final state (2026-12-15; the architect read `scripts/check.sh` in the working tree before the commit; committed in `737e0b6`, EM's run green with 1056 tests): CI-05 is keyed by the `proto_check` test binary (any passing test of it counts), not by an informational line (architect remark 1 of 10.3; fixed in `737e0b6`); CI-12 keeps the informational line, because the fmt and clippy steps run before the summary under `set -e`. Limit: a crate with more `version.rs` tests can hide a crate with none in the `t3c08` total (also L-6 of the security re-review, 10.3; with `RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS` and `CLIPPY_ARGS` not unset; known limit, WB-006 proposed).

**A-2 C5 hash at the end of part A**
- Owner: solution-architect. Tier: mechanical. securityReview: false.
- Files: `docs/p0/contracts/freeze.json` (the C5 `sha256` only), `docs/p0/contracts/change-procedure.md` (entry 1 status to "built").
- Do: after W4 is merged and `cargo run -q -p wb-server -- openapi` is byte-identical to the committed file, copy the hash that the live freeze test prints into C5, nothing else.
- Covers: closes the red window; WB-001 A-28, A-41 green.
- Note (2026-12-15): the R2 change (entry 2 of "Changes recorded after G1" in `change-procedure.md`) changes the C1 and C3 hashes and has its own red window. If it lands before A-2, a C1 or C3 difference at A-2 belongs to entry 2, not to an unreviewed change; A-2 still copies only C5, and the live freeze test turns green only after both updates.
- Status: done 2026-12-15 (not committed), in a changed form. The EM had already written the C5 hash `7f023b05...adb4c` into `freeze.json` after B-02 (EM report; the commit was not checked), so the red window closed before A-2, and A-2 did not copy or recompute a hash. A-2 recorded the change as built in entry 1 of `change-procedure.md` (status "built, reviews pending", the new hash, the exception that the EM wrote it), added a `note` to the C5 entry of `freeze.json` (the checker ignores that key), and corrected the contract text that W2 to W4 proved wrong (sections 2.3, 2.5, 2.6, 2.10, 2.14; ADR-0020 note; `docs/p0/01` §9.1; WB-003.md 3A-02 note). A-2 had no shell: it did not run `cargo test -p wb-acceptance --test freeze` or `scripts/check.sh` after its edits. Its only edit under a checked file is the `note` key; the EM reruns `scripts/check.sh` before review.

### 3.1 Task status and deviations, parts A to C (2026-12-15)

Status. Commit ids are the merge commits of each wave, read from the log subjects; per-task file contents were not re-read against each commit.
- B-01: done, `2296cbc` (W1).
- B-02, B-03, B-04, B-05, B-06, B-07, Q-01, Q-02, D-01: done, `d44cbcd` (W2).
- B-08: done, `acbf420` (W3).
- B-09, B-10, Q-03: done, `d50bf0c` (W4).
- A-2: done, not committed (section 3, A-2).
- A-1, R-01: done earlier (their blocks). E-1: the EM's.
- Fix wave of section 10: merged as `e0624f5` (from the commit subject).
- Part A: accepted by the PM on 2026-12-15 (`docs/specs/WB-003.md`, "Approval record").
- B-11: done, `b158903` (W5).
- B-12, B-13, Q-04: done, `48b54a0` (W6). `scripts/check.sh` green with 926 tests after W6 (EM report).
- Part B reviews: done 2026-12-15 (section 10.2). Fix wave of section 10.2: merged as `a727b43` (from the commit subject); `scripts/check.sh` green there with 936 tests (EM report).
- Part B: accepted by the PM on 2026-12-15 at `a727b43` (`docs/specs/WB-003.md`, "Approval record").
- D-1 and D-2 amendments: approved by the PM on 2026-12-15 (section 1, "Amendments"; design in 10.2). Built and QA-checked: 89 acceptance tests and 131 store tests pass (QA report, passed on by the EM). Security and code reviews done 2026-12-15, no critical or high finding (10.2, "Review of D-1 and D-2"). Committed as `fcd845f` (from the commit subject), with every fix of the "Review of D-1 and D-2" fix wave (EM answer, 2026-12-15); `scripts/check.sh` green with 1023 tests on `fcd845f` plus the first fix of the `scripts/check.sh` summary, uncommitted (EM answer).
- B-14, Q-05, D-01 summary step: done, `9123667` (W7). `scripts/check.sh` green with 1023 tests on the same tree (section 1, "Progress of part C"): 3A 33/33, 3B 26/26, 3C 8/8, CI-01, CI-02, CI-03, CI-06, CI-07, CI-11.
- Part C: built; reviews done 2026-12-15, no critical or high finding (10.3); fix wave of 10.3 committed as `737e0b6` (from the commit subject); security re-review done, no critical or high finding, 3 medium and 6 low recorded as known limits, WB-006 proposed (10.3); `scripts/check.sh` green with 1056 tests on the tree with the `737e0b6` code (EM run); code review of the fix wave done 2026-12-16, no critical or high finding, 2 medium and 7 low, M-b (CI-11 `--offline`) fixed by the EM with `ci11` 8 tests green, the rest known limits, WB-006 proposed (10.3, "Code review of the fix wave"). Ready for PM acceptance. Not accepted.
- M-b fix: committed as `e5c68b7` (from the commit subject). `scripts/check.sh` green there with 1056 tests: 3A 33/33, 3B 27/27, 3C 8/8, CI groups each with a passing test (EM report, 2026-12-16).
- Part C: accepted by the PM on 2026-12-16 at `e5c68b7` (`docs/specs/WB-003.md`, "Approval record"). WB-003 fully accepted (parts A, B, C).

Deviations from section 2: the list the EM passed on from the engineers' reports, each stated as the code at `d50bf0c` shows it (A-2 did not see the engineers' reports themselves). Each one either is folded into the contract text above (marked "as built") or needs nothing more. None changes a criterion.
1. **`route_layer` and the method fallback (B-08).** `Router::route_layer` also wraps a MethodRouter's own fallback, so the session layer runs for a method that is not mounted on a mounted path. Fix: the layer acts only on a `ROUTES` row that is mounted (`SessionState.mounted`, built by `router::build`); otherwise it passes the request to the 404 fallback. Folded into 2.10 step 6 and 2.14. Unit test in `router.rs`: `an_unmounted_method_of_a_mounted_path_is_404_even_when_its_row_needs_a_session`.
2. **`HEAD` looked up as `GET` (B-08).** axum serves `HEAD` through the `GET` handler, so the session layer maps `HEAD` to the `GET` row; a `HEAD` request never skips the session check. Folded into 2.10 step 6.
3. **`main` does not hold the stdout lock (B-09).** `main` passes `std::io::stdout()`, not `stdout().lock()`, to `run`: `serve` lives as long as the process and its worker threads log to stdout through the subscriber of 2.16, so a lock held by `main` would block every log line. 2.16 is unchanged (each event still writes under a short-lived lock).
4. **`check_mounted` at `serve` start, `planned()` in `router.rs`, `MAX_PLANNED` test-only (B-08, B-09).** Folded into 2.14.
5. **`Caller` has 7 fields, `AppState.db` is `Arc<Db>` (B-08); `serve::run` is `async` (B-08); `SessionToken::generate` returns `Result` (B-05).** Folded into 2.14, 2.10 and 2.6.
6. **`WB_PUBLIC_URL` (B-09).** Required by `serve` only; `admin create` supplies a placeholder, `migrate` does not read the configuration. Folded into 2.3 and `docs/p0/01` §9.1.
7. **Canonical JSON key order (B-04, Q-03).** The list in 2.5 was not in byte order; the code and the independent verifier agree on byte order. Folded into 2.5 and a note in ADR-0020.
8. **Test names (Q-02, Q-03).** Every part A criterion 3A-01 to 3A-33 has a test whose name starts with its id. Differences from "one test per criterion": 3A-05 and 3A-06 share one scene, so their two tests are named `t3a05_t3a06_...`; case 1 of 3A-06 (database reachable) is `t3a06_...` in `a_startup.rs`, not in `a_postgres_down.rs` as section 4 says; 3A-28 has a second test, `t3a28_verifier_pins_the_canonical_form_and_detects_tampering`; the harness self-tests of Q-02 carry the ids of what they prove (`t3c06_...`, `t3a32_...`). 3C-09 reads its criterion ids from these prefixes.
9. **3A-27 needs the `failpoints` build (Q-03).** A default build ignores `WB_FAILPOINTS`; the test then fails (never skips) with a message naming the build command. `scripts/check.sh` builds that binary and sets `WB_SERVER_BIN` (D-01). Running `cargo test` by hand without it fails 3A-27 only.
10. **Second cluster on port 54331 (Q-03).** `t3a05_t3a06_postgres_stopped_on_its_own_cluster` starts, stops and destroys its own cluster on 54331 as Q-03 says, so `cargo test --workspace` (and `scripts/check.sh`) needs that port free. Q-03 also added `t3a05_t3a06_database_unreachable_through_a_proxy`, which runs on the shared cluster behind a TCP forwarder in the test file and closes it; it proves the same two criteria without a second cluster.
11. **Extra file outside Q-03's list.** `crates/wb-acceptance/tests/a_common/mod.rs` holds the helpers the part A files share, including the independent audit chain verifier (`canonical_json`, `verify_chain`). It does not change `support/` (Q-02).
12. **C5 hash written by the EM after B-02 (EM report; the commit that carries it was not checked).** The planned red window closed before A-2; recorded as an exception in entry 1 of `change-procedure.md`.
13. **3A-02 "lower" case.** The binary embeds only migration 1, so "lower" is the schema-missing case. Spec gap, low, recorded under 3A-02 in `WB-003.md`; the criterion is not reworded.

Part B deviations (2026-12-15, from the reviews; the architect did not read the W5 and W6 diffs):
14. **`crate::projects` depends on `api` (B-11; code review M2).** `crates/wb-server/src/projects.rs` imports `api::{dto, error, state, validate}`, while `docs/p0/02` §5 says `api` calls `projects`, not the reverse. Kept for M1 (no criterion depends on it); a follow-up refactor ticket gives `crate::projects` plain values in and an error enum out, and `api` maps them to DTOs and `ApiError` (section 10.2, row M2).
15. **`get_membership` outside 2.5 (B-11; code review L1).** Added to 2.5.
16. **`lock_` prefix (B-11; code review L1).** `lock_organization` is a writer for CI-03; added to the 2.5 naming rule.

Part C deviations (2026-12-15, from the EM's handover; the architect did not read the `9123667` diff). None changes a criterion.
17. **Extra file outside Q-05's list.** `crates/wb-acceptance/tests/ci_scan/mod.rs` holds the lexer and file walk that the checkers share (`mod ci_scan;`).
18. **CI-11 command (3C-04).** `cargo tree -p <bin> -e normal,build --prefix none --format '{p} [{f}]'` per binary, not `cargo tree -e features`: the latter does not print the features of the root package. The fix wave adds `--target all` to the per-binary listing and a workspace-wide listing (item 29).
19. **CI-07 scratch crate (3C-03).** Under `target/ci07`, inside the git-ignored target directory, not under a temp directory.
20. **Known `frameworkId` literals (3C-01).** `claude-code` and `codex` only in `9123667`. `claude_code` and `acp` are adapter kinds, not `frameworkId` values (`docs/p0/00-overview.md`, D-05). The fix wave adds `langgraph`, `crewai` and `openai-agents` (architect remark 2 of 10.3). `custom` and `native` stay legal anywhere, because they are ordinary words that a text scan would find in unrelated code; `acp` stays legal because it is an adapter kind, not an `AgentFrameworkId` value (`docs/p0/00-overview.md`). The code comment in `ci02_modules.rs` calls `acp` an ordinary word; the list is right, the comment's reason is not (code-reviewer may fix the comment; not a criterion).
21. **3C-06 "printed to the log".** Simulated: the test appends a line that holds a seed to the server log, then runs the scan, which fails naming the file and line.
22. **`c_access_log.rs` uses the `b_common` helpers** (`crates/wb-acceptance/tests/b_common/mod.rs`), not only `support/`.
23. **`9123667` alone fails the `ci03` test.** The test depends on the two D-1 functions `lock_user_for_update` and `lock_user_key_share`, which arrive in `fcd845f`. History is not rewritten (EM decision). Effect: a checkout or bisect at `9123667` shows a red `ci03`; the green run of 1023 tests included D-1 (EM report).
24. **CI-03 scope (3C-02).** Widened by the fix wave beyond `wb-server` (EM answer; confirmed by the architect). Corrected 2026-12-16 (code review of the fix wave, L-b; read in the module header of `ci03_writers.rs`): the two rules do not share one scope. The call rule covers every `.rs` file under `crates/` outside `crates/wb-store/`, tests included. The `use` ban covers the `src/` of every crate but `wb-store`, and all of `crates/wb-server/` (security re-review L-5). Inside `crates/wb-store/src`, a call from one module into another module's writer by a short path is not named (code review M-a). The wording "every crate's `src/` ... for the call rule and the `use` ban together" in 2.5 ("CI-03 scope, widened"), in the 10.3 row "CI-03 scanned `wb-server` only" and in the 10.3 answers reads as this item.

Part C fix-wave deviations (2026-12-15, from the QA report passed on by the EM; the architect read the files named in each item, not the whole diff). Each carries the architect's sign-off. None changes a criterion.
25. **`PURE_FNS` in CI-03 (3C-02).** `ci03_writers.rs` exempts `("audit", "canonical_json")` and `("projects", "for_test")` from the writer or reader name rule. Architect: confirmed. `wb_store::audit::canonical_json(r: &AuditRow) -> Vec<u8>` builds bytes from a row, and `ScopeChain::for_test` (under `#[cfg(feature = "test-support")]`) builds a value; neither takes a `c` or `tx` parameter or touches the database (read in `crates/wb-store/src/audit.rs` and `projects.rs`). Condition: an entry on `PURE_FNS` needs architect review (the rule table says so) and a signature with neither `Tx` nor `GenericClient`; a function that gains database access loses its entry. Known limit (security re-review L-1, 10.3; WB-006 proposed): `PURE_FNS` and `READER_NAMES` are keyed by name only.
26. **`include!` allowance (3C-01).** The one legal `include!` is `include!(concat!(env!("OUT_DIR"), ..))` with the literal `OUT_DIR`, in `crates/wb-proto/src/lib.rs` only (the two prost includes). Another variable is named, and so is an include whose line holds `OUT_DIR` only in a comment (the case the test proves; corrected 2026-12-16, code review L-b: an earlier wording said "in a string"). Architect: confirmed. Known limit (security re-review L-2, 10.3; WB-006 proposed): the allowance is checked per line, and `use std::include as ..` is not named.
27. **CI-06 down words (3C-05).** A down word (`down`, `undo`, `revert`, `rollback`, `reverse`, `rewind`) is refused as the whole first or last slug word; a middle word (`0002_shut_down_log.sql`) and a longer word (`0002_downtown.sql`) are legal; `0002_add_x.down.sql` is refused (its last slug word is `down`); `rewind` stays on the list. Architect: confirmed. Limit: a down migration named with the word in the middle passes the name rule; the SQL comment rule ("-- Down" and its forms) and review remain.
28. **Seed needles (3C-06).** Base64 (standard and URL-safe, unpadded) at the three byte offsets, percent-encoded, and a 16-character prefix only for seeds of 24 characters or more (2.17 note). The `base64` crate was already a workspace dependency of `wb-acceptance`: no new dependency. Architect: confirmed.
29. **CI-11 (3C-04).** Both listings use `--target all`: per binary (`-p <bin> -e normal,build`) and workspace-wide (`--workspace`). Since 2026-12-16 both run `cargo tree --locked` without `--offline` (code review M-b of the fix wave, 10.3; committed as `e5c68b7`): `--target all` needs the crates of other hosts, which a clean runner downloads. The workspace listing refuses `failpoints` and `temporal-spike` on any package, with an empty `WORKSPACE_ALLOWED`; it is stricter than 3C-04 (release builds of the three binaries), so a later non-binary crate that needs the feature in a normal dependency needs an allowance with architect review. Architect: confirmed. Known limit (security re-review L-1, 10.3; WB-006 proposed): `test-support` is not in the `FORBIDDEN` list.
30. **`ci02_modules.rs` run time.** 14 to 27 s (QA report). Each mutation case feeds the check every live file with one change (rule table of the file), which is the likely cost; not measured by the architect. Accepted for M1; if `scripts/check.sh` time grows, the cases can share one parsed tree.

## 4. Coverage

Every criterion has a code task and a test. "unit" means the test lives in the code task's own module, because the logic is in a binary crate that `wb-acceptance` cannot import.

| Criteria | Code | Test |
|---|---|---|
| 3A-01, 3A-03 | B-03, B-09 | Q-03 `a_startup` |
| 3A-02 | B-04, B-08 | Q-03 `a_startup` |
| 3A-04 | B-09 | Q-03 `a_startup` |
| 3A-05, 3A-06 | B-08 | Q-03 `a_postgres_down` |
| 3A-07, 3A-08 | B-08 | Q-03 `a_http_edges`; unit in B-08 |
| 3A-09 to 3A-11 | B-05, B-09 | Q-03 `a_accounts_cli` |
| 3A-12 to 3A-16, 3A-18 to 3A-21 | B-04, B-05, B-08, B-09 | Q-03 `a_sessions` |
| 3A-17 | B-05, B-09 | Q-03 `a_throttle`; unit in B-05 |
| 3A-22 to 3A-25 | B-09, B-10 | Q-03 `a_users` |
| 3A-26 to 3A-31 | B-04, B-08, B-09, B-10 | Q-03 `a_audit` |
| 3A-32, 3A-33 | B-03, B-08 | Q-03 `a_logs_metrics`; Q-02 line check in every test |
| 3B-01 to 3B-10 | B-06, B-08, B-11, B-12 | Q-04 `b_tenancy` |
| 3B-11 to 3B-17 | B-06, B-11, B-13 | Q-04 `b_members` |
| 3B-18 | B-06 | unit in B-06 only (no black-box form exists; 3B-03, 3B-16, 3B-17 exercise it end to end) |
| 3B-19 to 3B-23 | B-07, B-11, B-12 | Q-04 `b_input` |
| 3B-24, 3B-25 | B-08, B-09, B-12 | unit in B-08 (`check_mounted`) and `mounts.rs`; Q-04 `b_routes` (black-box form of 3B-24) |
| 3B-26, 3B-27, 3B-29 | B-08, B-09, B-12 | Q-04 `b_routes`; Q-01 for the declared statuses |
| 3B-28 | all part B code | Q-04 `b_at01` |
| 3C-01, 3C-02, 3C-05 | tree as built | Q-05 `ci02_modules`, `ci03_writers`, `ci06_migrations` |
| 3C-03 | B-14 | Q-05 `ci07_clippy` |
| 3C-04 | B-01, B-04, D-01 | Q-05 `ci11_features` |
| 3C-06 | Q-02 | Q-02 in every test; Q-05 `c_seed_scan` |
| 3C-07 | B-08 | Q-05 `c_access_log` |
| 3C-08 | B-01, B-09, B-14 | Q-05 `version.rs` in each of the three binary crates |
| 3C-09 | D-01 | the EM runs `scripts/check.sh` |

Counts: 33 + 29 + 9 = 71. Criteria without a QA black-box test, by construction: 3B-18 (unit only) and 3B-25 (a test on mutated input, unit only). 3C-09 is proved by running the command. No criterion is uncovered.

## 5. Risks and who verifies them

| Risk | Where | Verifies |
|---|---|---|
| Login flood exhausts CPU and memory through Argon2id | B-05 semaphore, B-09 | security-reviewer |
| Timing reveals whether an email exists | B-05 dummy hash, B-09 | security-reviewer (no test measures time) |
| Session fixation, revocation gaps on disable, reset, password change | B-09, B-10 | security-reviewer; Q-03 3A-14, 3A-22, 3A-25 |
| Postgres `DETAIL` (row values such as emails) leaks into logs or responses | B-04 `StoreError` `Display`, B-07 mapping | code-reviewer; B-04 unit test; Q-02 seed scan |
| Secrets in logs: cookie, password, metrics token, database URL password | B-03, B-08, B-09 | security-reviewer; Q-02 seed scan on every test |
| Audit deadlock or gap: a lock taken after the audit lock, or `chain_seq` read before the lock | B-04 `append`, B-11 | code-reviewer; B-04 and Q-03 3A-28 concurrency tests |
| Denied audit lost because it shares the refused transaction | B-08 guard | code-reviewer; Q-04 3B-05 |
| Two concurrent removals leave an organization without an admin | B-11 row lock | code-reviewer; B-11 store test |
| `ON CONFLICT` does not infer the `NULLS NOT DISTINCT` index (W0: it does, read from the Postgres source, not the docs) | B-11 | B-11 store test with NULL scope columns |
| A database URL with `sslmode=require` connects in clear text, or an error prints the URL with its password | B-04 `Db::connect` | security-reviewer; B-04 unit tests |
| `sslmode=prefer` or no `sslmode` connects in clear text by design at M1; an operator may read `prefer` as "TLS when possible" | B-04, A-1 (`docs/p0/01` §9.1 says so) | accepted at M1 (T-11: no TLS to Postgres, internal compose network); TLS to Postgres with the hosted-deployment ticket |
| Argon2id cost: 19 MiB per hash times the semaphore permits; parameters weaker than the OWASP minimum by mistake | B-05 constants | security-reviewer signs m=19456, t=2, p=1; B-05 PHC prefix test |
| Access log or metrics show the raw path, or a client grows the `method` label without bound | B-08 step 2, B-03 `Metrics` | B-08 `MatchedPath` and `<unmatched>` tests; B-03 `OTHER` test; Q-05 3C-07 |
| Hand-written logging subscriber drops or breaks lines when a dependency opens spans | B-03 | B-03 unit test with a span; Q-02 JSON-line check on every test (3A-32) |
| The bundled password list's data licence is second-hand ("public domain", Chưa xác minh) | B-05 | PM or EM decision before release (WB-004 PM-7); recorded in the file header |
| Ids from the body reach a write (cross-tenant row) | B-12, B-13 | security-reviewer; Q-04 3B-19 |
| A route mounted outside the table, or a handler that forgets the guard | B-08 session layer, every handler | CI-08 tests; code-reviewer reads every handler for its one `guard::check` |
| Failpoint code in a release build | B-01, B-04, D-01 | Q-05 3C-04 |
| Host check breaks health probes and scrapers behind compose (WB-004) | B-08 | recorded for WB-004 |
| Unknown login emails stored in audit (they may be passwords) | B-09 | security-reviewer |
| In-memory throttle resets on restart; weak per-address limit behind an edge proxy | B-05 | accepted (T-6, T-8), recorded by A-1 |
| Every login attempt, throttled ones included, appends an audit row under the one global audit lock, so an anonymous flood from many addresses grows `audit_record` and serialises every audited write | B-09 | **Changed 2026-12-15 (section 10, EM decision (b), ratified by the PM 2026-12-15):** the part A security review rated the old acceptance wrong for one address, since throttled attempts were unbounded. Throttled attempts are now audited on the transition only and do not hash. Left: up to `addr_per_minute` audited attempts a minute per address (per /64 for IPv6), so a distributed flood still grows the table; revisit with the hosted-deployment ticket |
| Login race: a reset, change or disable commits while a login hashes, and the login still creates a session with the old password (security review, high) | B-09 login, B-10 | fix wave: compare-and-set on `app_user` at the start of the login transaction, and in `POST /me/password` (2.15); code-reviewer and security-reviewer read it; QA adds a test if a failpoint can hold the hash open (section 10) |
| N parallel guesses for one email all pass the limit while their hashes run (security review) | B-05 `check` | fix wave: `check` reserves the attempt (2.8); B-05 unit test with parallel `check` calls |
| Throttle maps evicted by an O(n) scan under the mutex; IPv6 attacker rotates addresses inside one /64 | B-05 | fix wave: purge expired, LRU index, /64 key (2.8); B-05 unit tests |
| Slow client holds a connection while it sends headers (no header-read timeout) | B-08 `serve.rs` | known ceiling at M1 (2.10 timeouts, `docs/p0/08` §16); body 10 s, request 30 s and drain 30 s are in the fix wave; upgrade: own accept loop with `hyper-util` `TokioTimer` |
| Anyone who knows an email keeps that account in the 900 s email delay with one failed login per delay window; on a local install the only admin is locked out until the delay lapses or the server restarts | B-05, 3A-17 | recorded limit, not fixed in M1 (section 10; PM decided 2026-12-15: keep for M1); candidate for a later ticket: key the delay on (email, address prefix) with a looser global cap per email |
| Shared counters: a holder of a stolen session can push the user's email into the delay through `POST /me/password` and so block that user's login | B-05, B-09 | accepted with EM decision (d): the delay is the same one a login guesser causes; restart clears it |
| Throttle key lower-cases the email with Rust `to_lowercase`; the database compares with `citext` `lower()`; the two differ only on a non-C-locale UTF-8 database for some letters | B-05, B-09 | recorded limit, not verified; effect: two spellings of one email may get separate throttle entries |
| Concurrent hashing capacity: 16 pool connections and `available_parallelism` hasher permits; a flood of valid-format logins queues behind the permits | B-05, B-08 | recorded limit; the per-address limit and the throttled no-hash path bound one source |
| `failpoints` feature in a release build | B-01, B-04 | fix wave: `compile_error!` when `debug_assertions` is off, `warn` line at `serve`; Q-05 3C-04 (CI-11) still checks the release artefact |
| Test port race (the harness picks a free port, then the server binds it) | Q-02 | retry once on bind failure; known ceiling |
| C5 freeze test red between B-02 and A-2 | B-02, A-2 | EM keeps the window inside part A. Closed before A-2 (2026-12-15): the EM wrote the C5 hash after B-02 (EM report; section 3.1 item 12) |
| The C5 hash was set before the security and code reviews of part A; a finding that changes `openapi.json` reopens the red window (added 2026-12-15) | B-02, A-2 | EM: such a fix adds a line, with its new hash, under entry 1 of `change-procedure.md`, reviewed by the same three reviewers |
| A `HEAD` request skips the session check of its `GET` route (added 2026-12-15) | B-08 session layer | code-reviewer and security-reviewer confirm `HEAD` maps to the `GET` row (section 3.1 item 2); unit tests in `session.rs` (`route_of`) and `router.rs` (401 for `GET` and `HEAD` on a session route); no acceptance test sends `HEAD` yet |
| A planned method on a partly mounted path answers 401 instead of 404, so the route's existence and its session need leak (added 2026-12-15) | B-08 session layer, `router::build` | B-08 unit test (section 3.1 item 1); Q-04 3B-27 end to end |
| `planned-routes.txt` that does not parse makes `planned()` panic at `serve` start (exit code of a panic, not 1) (added 2026-12-15) | B-08, B-09 | low: the file is compiled in and the unit tests of `mounts.rs` parse it, so a build that passed `scripts/check.sh` cannot carry a bad file |
| The second cluster of `a_postgres_down` needs port 54331 free; a busy port fails that test, not the others (added 2026-12-15) | Q-03 | EM, when the Linux CI runner arrives (section 8); the proxy variant proves 3A-05 and 3A-06 without it |
| A default build of `wb-server` used by hand fails 3A-27 (added 2026-12-15) | Q-03, D-01 | by design: the test fails with the build command and never passes silently; `scripts/check.sh` always uses the `failpoints` build |
| An organization ends with no admin who can log in: the last-admin count includes disabled users, and disabling a user ignores memberships; recovery needs database access, because the installation admin is not an implicit member (PM-2 (b)) (added 2026-12-15, part B reviews) | B-10 disable, B-11 `count_org_admins` | **D-1 approved by the PM on 2026-12-15**; built, QA-checked and reviewed 2026-12-15, no critical or high finding; review fixes committed in `fcd845f`, green run of 1023 tests (EM report; 10.2, "Review of D-1 and D-2"). Security-reviewer and code-reviewer read the lock order on every path (organizations in id order, then the user row), the re-read and the bounded retry of the disable, the key-share check in `set_membership` and `create_organization`, and the active-only counts. QA adds the cases of 10.2. A deadlock (40P01) answers 500; none is expected |
| Any signed-in user floods `audit_record` with `denied` rows through 403s on write routes, each under the one global audit lock, which grows the table and starves the pool (the part A R-b class) (added 2026-12-15, part B reviews) | B-08 guard | **D-2 approved by the PM on 2026-12-15**; built, QA-checked and reviewed 2026-12-15, no critical or high finding; review fixes committed in `fcd845f`, green run of 1023 tests (EM report; 10.2, "Review of D-1 and D-2"). Security-reviewer reads the window key (actor, action), the reserve-and-release around the append, the map bound and the fixed label set. QA changes the 3B-05 assertions (sweep list in 10.2). Left: one `denied` row per (actor, action) per 60 s, so a user still appends up to eight rows a minute; a restart audits the first 403 again. A suppressed 403 leaves the `authz_denied_suppressed` log line (2.11; review security L1), not an audit row |
| A caller demoted at the organization level between the guard and the write still changes a membership (added 2026-12-15) | B-11, B-13 | done for org-level changes, in `a727b43` and, with the caller's key-share lock of the D-1 review, in `fcd845f` (2.5, "Admin re-check under the lock"); the re-check's 403 must append its `denied` record (3B-05); workspace and project level: open (EM) |
| A scope admin enrols any user whose id they know and sees that user's email and display name (added 2026-12-15) | B-13 | by design (`docs/p0/08` §2): only `member.manage` holders can do it, and only `GET /users` (installation admin) lists every user |
| `repo_url` with an IP-literal or private-range host is stored (added 2026-12-15) | B-11 `validate::repo_url` | by design at M1: nothing clones before M2; the clone-time network check of `docs/p0/08` §9a refuses it |
| `crate::projects` imports `api` types, the reverse of the layering in `docs/p0/02` §5 (added 2026-12-15) | B-11 | recorded limit; follow-up refactor ticket (section 10.2, M2) |
| A compromised sole organization admin cannot be disabled through the API (D-1 refuses it), and under PM-2 (b) the installation admin cannot add a second admin; the only API lever is reset-password, which revokes every session (added 2026-12-15, D-1) | D-1 disable | security-reviewer confirms this is acceptable at M1; recorded in 6.7 and `docs/p0/08` §16 |
| An organization admin pins any known active user X as a last admin: the admin gives X the organization-level `admin` role (`PUT .../members/{userId}`, enrolment by id, `docs/p0/08` §2), then leaves; X cannot be disabled (409 `conflict.last_admin`, D-1) and the installation admin cannot add another admin (PM-2 (b)); the only containment is reset-password of X, which revokes all of X's sessions (added 2026-12-15, review of D-1 and D-2, security medium M1; not the part B security M1, which became D-1) | D-1, B-13 | **Recorded limit for M1 (EM decision 2026-12-15), not fixed.** A test pins today's behaviour: `t3b15d_known_limit_an_org_admin_can_pin_a_user_as_last_admin` (in `fcd845f`). Proposed follow-up, for a PM decision later (no reply needed now): option (a), refuse an organization-level `admin` grant to a user who has no membership in that organization. Recorded in 6.7, 10.2 and `docs/p0/08` §16 |
| Lock order broken by a later change: a path that takes an organization lock after an `app_user` row lock can deadlock with the disable (added 2026-12-15, D-1) | D-1, every tenancy writer | code-reviewer reads every new tenancy or user writer against the order of 2.5; 40P01 answers 500 |
| `metrics.rs` imports `WRITE_ACTIONS` from `api::guard`, a module outside `api` depending on `api` (the class of section 3.1 item 14) (added 2026-12-15, D-2) | D-2 | **Resolved (EM decision 2026-12-15, review of D-1 and D-2, code L4):** the list moves into `metrics.rs`, and `guard` imports it (2.16); done in `fcd845f` (EM answer) |
| The guard checks CI-02 and CI-03 read source text, not the compiler's view: an alias, a raw identifier, `#[path]`, `include!`, a macro or a lexer slip hides a call or an import (added 2026-12-15, part C reviews) | Q-05 `ci_scan`, `ci02_modules`, `ci03_writers` | fix wave of 10.3, in `737e0b6`, `scripts/check.sh` green with 1056 tests: the named forms are covered, every store `pub fn` is classified (`PURE_FNS` as the reviewed exception), a `wb_store` path built by a macro (`$`) is named, and the char-literal lexer bug is fixed. Left (recorded limits): a macro that pastes an identifier together (`paste!`-style) is out of reach of a token scan; a split-argument macro (`$m::auth::$f()` called as `m!(wb_store, insert_user)`) is not named either (security re-review M-1; rows below, WB-006 proposed); a test named for a criterion that asserts nothing passes the `scripts/check.sh` summary, which counts names, so only review catches it. `docs/p0/10` CI-03 allows a lint in place of the text scan if the scan proves noisy. Code-reviewer reads every new `wb-store` module together with its CI-03 row, every new `macro_rules!` near a store call, and the assertions of every new `t3*` test |
| The `wb-workflow` clippy ban misses a clock or randomness source (added 2026-12-15, part C reviews) | B-14 `clippy.toml` | fix wave of 10.3, in `737e0b6`, `scripts/check.sh` green with 1056 tests: the types and methods of the B-14 note. The question is answered: QA showed that `std::time::UNIX_EPOCH.elapsed()`, `HashMap::new()` and `HashSet::new()` passed the first `clippy.toml`; the EM added five `disallowed-methods` entries, and CI-07 (13 tests, QA report) proves `SystemTime::now`, `Instant::now`, both `UNIX_EPOCH.elapsed()` forms, `HashMap::new` and `HashSet::new`. Left: `HashMap::default`, `with_capacity`, `from`, `collect()` into a hash map or set not proven caught; the required lists of CI-07 pin only the six B-14 entries. Not blocking at M1 (no workflow logic); follow-up when `wb-workflow` gets logic, in the B-14 note |
| A seed leaks in an encoded form the scan does not decode (added 2026-12-15, part C reviews) | Q-02 scan | fix wave of 10.3, in `737e0b6`, `scripts/check.sh` green with 1056 tests: base64 (standard, URL-safe, three offsets), percent-encoded and 16-character prefix needles (prefix only for seeds of 24 characters or more; 2.17 note). Known ceiling: other encodings, and a cut-short seed under 24 characters |
| The CI guards treated as a security boundary. The checks catch honest mistakes; deliberate evasion by an insider or by an injected agent is covered by human review, not by these scans (added 2026-12-15, security re-review of `737e0b6`) | the CI guards (findings touch CI-01, CI-02, CI-03, CI-07, CI-11, `scripts/check.sh`) | EM decision 2026-12-15: stated here, in 10.3 and in `docs/p0/08` §16. Code-reviewer and security-reviewer read every diff (as for every change), in addition to that human review |
| CI-03 store-write rule evaded (security re-review M-1 to M-3, medium): a macro that takes the crate and the function as separate arguments (`m!(wb_store, insert_user)`); a writer defined as a method inside an `impl` of a store module, never named at the call; raw SQL (`tx.execute("UPDATE ...")`) from any server file, because `Tx` and `GenericClient` are public (added 2026-12-15) | Q-05 `ci03_writers`, `wb-store` public API | **Known limit, not fixed in M1 (EM decision 2026-12-15); WB-006 "CI guard hardening" proposed** (10.3). Code-reviewer reads every new `wb-store` method, `macro_rules!` near a store call and SQL string outside `crates/wb-store` |
| Allowances and repository config switch gates off or widen them (security re-review L-1 to L-6, low): `PURE_FNS` and `READER_NAMES` keyed by name only and `test-support` not in CI-11's `FORBIDDEN` list (L-1); the `include!` allowance per line and `use std::include as ..` (L-2); a dependency rename of `axum`, `tonic`, `wb-proto` or `wb-store` not refused by CI-01, `#![allow(clippy::disallowed_*)]` or a `.clippy.toml` in `wb-workflow` not named by CI-07 (L-3); an inline `pub mod` in `crates/wb-store/src/lib.rs` and root types escape the store classification (L-4); the CI-03 `use` ban covers `src/` only outside `wb-server` while CI-02 covers more (L-5); `scripts/check.sh` counts the `t3c08` minimum in total across crates and does not unset `RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS` or `CLIPPY_ARGS` (L-6) (added 2026-12-15) | Q-05, D-01, B-14 `clippy.toml`, `Cargo.toml` files | **Known limit, not fixed in M1 (EM decision 2026-12-15); WB-006 proposed** (10.3). Code-reviewer reads every change to `Cargo.toml`, `clippy.toml`, crate-level `allow` attributes, the allowance lists and `scripts/check.sh` |
| Likely false positives at M2 (security re-review, no severity): a server function named like a store writer; inherent `new` or `as_str` in store modules; the `disallowed-types` entries `Instant` and `SystemTime` once `wb-workflow` has logic; no allowed caller for a future `wb_store::workflow` writer (added 2026-12-15) | Q-05 rule tables, B-14 `clippy.toml` | Rule table edit in M2 (10.3) |
| Guard checks that pass for the wrong reason or whose documentation claims more than the code; CI-03 misses a call inside `crates/wb-store/src` from one module to another module's writer by a short path (`use crate::auth; auth::insert_user(..)`); CI-11 needs other hosts' crates for `--target all` (code review of the fix wave: M-a, M-b, L-a to L-g) (added 2026-12-16) | Q-05 `ci02_modules`, `ci03_writers`, `ci07_clippy`, `ci11_features`, Q-02 scan, B-14 usage text | M-b fixed by the EM 2026-12-16 (`cargo tree --locked`, no `--offline`; `ci11` 8 tests green). M-a and L-a to L-g: **known limits, not fixed in M1 (EM decision 2026-12-16); WB-006 proposed** (10.3). Code-reviewer reads every new cross-module call inside `crates/wb-store/src` and checks that a new guard test fails on the old code |


Security-reviewer reads before part A acceptance: B-04 (`append`, sessions), B-05, B-08, B-09, B-10, Q-02 (scan), and the C5 diff of entry 1 of `change-procedure.md` (the statuses from security rules: 401, 403, 421, 429). Before part B: B-06, B-11, B-12, B-13. Before part C: Q-05 (CI-02, CI-03), D-01 (done 2026-12-15, 10.3). Code-reviewer reads every diff. The diff of the 10.3 fix wave (committed as `737e0b6`) touches Q-05, Q-02 (scan) and D-01, all `securityReview: true`. Security-reviewer re-reviewed it (2026-12-15; 10.3, "Security re-review of the fix wave"). Code-reviewer read it: done 2026-12-16 (10.3, "Code review of the fix wave").

## 6. Ambiguities and decisions taken here

1. **Request id in the error body.** `docs/p0/09` §5 put it in the body; 3A-15 needs byte-identical bodies across three failed logins. Decided: header only; 02 §6.1 and 09 §5 changed on 2026-12-15. 3B-29 holds as written.
2. **405.** A mounted path with another method answers 404, not 405, so that planned routes on a partly mounted path answer 404 (3B-27).
3. **Host check on `/healthz`, `/readyz`, `/metrics`.** 3A-07 says "any route", so they are included; WB-004 must send an accepted host from probes and scrapers.
4. **3B-20 "another parent" for organizations.** Organization slugs are unique across the installation (frozen 0001), so the case applies to workspaces and projects only.
5. **3B-27 "66 routes".** Reads 67 after PM-4 (a); 38 stay unmounted after part B.
6. **No `wb-domain` additions.** The spec's work package listed them; they would change the frozen C2 (`lib.rs`). `MemberRole`, `ActorType`, `AuditOutcome`, `UserStatus` and `Redacted` already exist; the rest lives in `wb-server`.
7. **Admin disabling themself.** Not forbidden; `wb-server admin create` recovers a locked-out installation (PM-4 (a)). Confirmed after the part A reviews (2026-12-15, section 10): the same holds for disabling the last installation admin and for an admin resetting another admin's password without that admin's current password. Exception from D-1 (approved 2026-12-15, 10.2): an account that is the last active organization-level admin of a live organization cannot be disabled (409 `conflict.last_admin`). On a local install, the one admin becomes such an account as soon as they create an organization. Consequence, in section 5: a compromised sole organization admin cannot be disabled through the API, and under PM-2 (b) the installation admin cannot add a second admin. The only API lever is reset-password, which revokes every session of that account. Recorded limit from the review of D-1 and D-2 (security medium M1, EM decision 2026-12-15): an organization admin can make any known active user that organization's last admin (grant `admin`, then leave), and that user then cannot be disabled either; containment is the same reset-password. Section 5 holds the row and the proposed follow-up, option (a).
8. **`GET /organizations/{orgId}/workspaces` for a member of one workspace only.** 404: `scope.read` is checked at the organization, and a workspace role does not reach upward.

## 7. EM actions outside `docs/`

- `.claude/README.md`: move the TS half of CI-04 and the JS half of CI-12 from M1 to WB-005; mark the paths that WB-003 creates as existing when part A is accepted (`crates/wb-acceptance/tests/support/`, the new `wb-server` and `wb-store` modules).
- After each part: run `scripts/check.sh`, hand the diffs to code-reviewer and security-reviewer, then ask the PM to accept that part.

## 8. Gates not runnable on the dev machine

- Linux run of parts A to C (WB-001 B-06 resource; arrives with the Linux CI runner).
- Hosted CI on Linux and macOS, `cargo deny`, release build in CI: WB-004.
- Compose `/healthz` and `/readyz`: WB-004 (no container runtime here).
- Cookie `Secure` on `http://127.0.0.1` in Chrome, Firefox, Safari (ĐX-58): WB-005.
- MSRV 1.88 build, if that toolchain is not installed (B-01 reports). It is the only proof for `rtoolbox` 0.0.6 (no declared MSRV) and `time` 0.3.55 (declares exactly 1.88). Assigned 2026-12-16 (PM reply "Rust 1.88: kiểm ở CI của WB-004"): a WB-004 CI job builds the workspace with Rust 1.88; not proven until that job is green.
- Whether `-D warnings` turns clippy's invalid-path warning into an error: not tested; `allow-invalid = true` makes the question moot for the `rand` and `uuid` entries (B-14).
- `cargo deny` licence check of the new crates (`rpassword` and `rtoolbox` are Apache-2.0 only; `matchit` lists `MIT AND BSD-3-Clause`; all inside PM-7 (a)): WB-004.
- Timing equality of login failures: read by the security-reviewer, not measured.

## 9. W0 result and decisions

R-01 (tech-researcher) answered the thirteen questions of 2.1 on 2026-12-15 from crates.io, docs.rs, upstream sources and the OWASP sheet, without compiling anything. The architect checked three facts in the local registry sources: `tokio_postgres::Config::get_ssl_mode` and the `SslMode` variants (0.7.19), and that `RawPathParams`, `Router::method_not_allowed_fallback` and `Router::route_layer` need no extra axum feature while `MatchedPath` needs `matched-path` and `ConnectInfo` needs `tokio` (axum 0.8.9). The `deadpool-postgres` source was not available locally. Decisions, each folded into section 2 or 3:

1. **axum 0.8.9, `default-features = false`, features `http1`, `tokio`, `matched-path` only.** Same version as `tonic`'s copy, so no second copy; the defaults would add `form`, `original-uri`, `tower-log`, `tracing`. `json` and `query` are off: 2.12 already parses bodies from raw bytes with `serde_json`, and the two query keys are parsed by hand (2.12). This keeps out `serde_path_to_error`, `serde_urlencoded`, `form_urlencoded` and `ryu` (whose `BSL-1.0` is outside the PM-7 (a) list).
2. **argon2 0.6.0, default features, PHC output, m=19456 t=2 p=1 as named constants, salt from the crate, no `parallel`.** These are the OWASP minimum ("Use Argon2id with a minimum configuration of 19 MiB of memory, an iteration count of 2, and 1 degree of parallelism.") and the crate default. Pinning them as constants keeps a later default change in the crate from changing our hashes silently. The salt comes from the crate's auto-salt through `getrandom` 0.4, not `SaltString` and `OsRng`, which the 0.6 docs no longer show. The security-reviewer signs the numbers (2.7).
3. **deadpool-postgres 0.14.2.** 0.15.0 is 13 days old, and its one breaking change (optional `dbname`) does not matter when the pool is built from a parsed `tokio_postgres::Config`. B-01 verifies that it resolves with `tokio-postgres` 0.7.19 and builds; otherwise it stops and the EM takes 0.15.0.
4. **Store transaction types are deadpool's (2.5).** `tokio_postgres::GenericClient` is sealed and not implemented by a pooled connection, and `.transaction()` on one returns `deadpool_postgres::Transaction`. So `Tx<'a>` = `deadpool_postgres::Transaction<'a>`, and `GenericClient` is re-exported from `deadpool_postgres` (sealed, `Sync` supertrait). Reads take `c: &impl GenericClient`; a caller passes `&tx`, or the pooled connection in the one form that B-01 reads from the fetched 0.14.2 source and B-04 confirms at first compile.
5. **`sslmode`: refuse `require`, treat `prefer` and absent as clear text. This changes the EM's wording, which also refused `prefer`.** tokio-postgres parses a missing `sslmode` as `Prefer`, so a parsed `Config` cannot tell "absent" from an explicit `prefer`. No URL in the tests or scripts carries `sslmode`, so refusing `Prefer` would refuse every existing URL, the harness's included. `prefer` means "TLS if available"; with no TLS at M1 it is clear text by definition, so accepting it does not fail open. `require` is the only value that asks for a guarantee, and it is refused with an error naming `sslmode`. `verify-ca` and `verify-full` are parse errors in 0.7.19 and are refused with a fixed text. `Db::connect` sets `SslMode::Disable` on the parsed config, so no SSLRequest is ever sent, and it pings once at start (2.3, 2.5, 2.10).
6. **Logging: own `tracing::Subscriber`, zero new crates (2.16).** `tracing-subscriber`'s `json` cannot emit `ts` and `msg`, and M1 has events only. Spans opened by dependencies are tolerated and ignored. `docs/p0/09` §6 is noted accordingly by A-1.
7. **Metrics: hand-written Prometheus text, zero new crates (2.16). This departs from the T-10 default (a) `prometheus` and is approved by the PM on 2026-12-16 (reply "Duyệt T-10: metric viết tay", `docs/p0/00-gaps.md` duyệt lần 10).** M1 has two series families, and the text format of two counters is about 40 lines. `prometheus` 0.14.0 would add `lazy_static` and pull `thiserror` into the `wb-server` graph. Revisit when histograms arrive (`wb_http_request_duration_seconds` of 09 §7). The `method` label is capped to seven known methods plus `OTHER`. If a later ticket moves to (a), the revert is: `prometheus = { version = "0.14.0", default-features = false }` declared by `wb-server` (adds `prometheus` and `lazy_static`), and `Metrics` wraps a `prometheus::Registry` behind the same four methods, so no caller changes.
8. **getrandom 0.4.4, `getrandom::fill`, for the 32-byte session token.** It is already in the tree and shared with `uuid` `v7` and `argon2`. `rand` and `rand_core` stay undeclared.
9. **base64 0.22.1, `URL_SAFE_NO_PAD`.** It is the copy `tonic` uses. 0.23.1 (through `postgres-protocol`) is not named.
10. **rpassword 7.5.5 for the no-echo prompt; `std::io::IsTerminal` in `main.rs` decides between prompt and stdin (B-09).** It adds two crates (`rpassword`, `rtoolbox`, both Apache-2.0), against about 20 lines of `unsafe` termios code that would need its own security review. Its behaviour on a non-terminal is undocumented, so it is never called then.
11. **Harness client: `hyper-util` legacy client with `hyper`, `http-body-util`, `http`, `bytes` as `wb-acceptance` dev-dependencies, `pool_max_idle_per_host(0)` (2.1, 2.17).** All five are already in the lock, so it adds zero crates; `ureq` would add new ones.
12. **Common-password list: SecLists `xato-net-10-million-passwords-100000.txt` at commit `c205c36a445bff37f8e58a9ec829105cd4975c58`, lower-cased, entries of 12 or more characters only (2.7).** It is the only candidate without a share-alike licence (Probable-Wordlists is CC BY-SA 4.0). The data's public-domain status is quoted second-hand (Chưa xác minh); the PM or EM decides before release whether that is enough (WB-004 PM-7). B-05 measures and records the entry count. If the count is very small, B-05 reports it and the EM may take the 1 000 000-entry file of the same source.
13. **clippy (B-14, Q-05, B-08):** `allow-invalid = true` on every `rand::*` and `uuid::*` entry, `rand::rng` instead of the non-existent `rand::thread_rng`, and CI-07's temporary crate calls only `SystemTime::now`. Clippy resolves paths against all loaded crates and `rand` is loaded in `wb-workflow`. Steps 1 to 5 of 2.10 use `Router::layer`, because `MatchedPath` is set only after routing. B-08 unit tests cover the wrong-method behaviour under `route_layer`, the `method_not_allowed_fallback` ordering, and the byte-exact `MatchedPath`.
14. **matchit: the frozen C5 paths register as they are; no mapping through `ROUTES` (2.1 question 13, 2.10 step 2).** matchit 0.8.4 normalises parameter names and conflicts only on identical normalised shapes; the researcher found none among the C5 paths. The response-extension workaround of 2.10 step 2 remains only as a fallback if B-08's test fails.

Corrections made while folding: R-01 said "twelve questions" (there are thirteen). 2.1 lacked the harness's HTTP dev-dependencies and named crates now not used. `Db::connect` was synchronous and could not ping. `Tx` and `GenericClient` named tokio-postgres types that a pooled connection cannot produce. `metrics.rs` would have named an `axum` type outside `api/` (CI-02). Clippy listed `rand::thread_rng`. B-11's upsert form and the step 2 fallback were conditional on answers now given.

Not proven by W0; each is proven by the named task: any compile on 1.88 or 1.99.0 (B-01). argon2's default parameters at the 0.6.0 tag (read on `master`; our constants make this moot). prometheus and tracing-subscriber internals (read on `master`; neither is used). The deadpool `GenericClient` implementor (B-01 source read) and the 0.14.2 builder names (B-04). The `argon2` 0.6.0 re-exports (B-01 source read). `with_graceful_shutdown` together with connect info (B-08). Whether clippy's invalid-path warning fails `-D warnings` (moot under `allow-invalid`).

## 10. Review of part A

Filled by the EM after the reviews. Each finding: id, reviewer, file and line, severity (blocker, major, minor), decision (fix now, fix in part B, accept), and the task that fixes it. A fix that changes `crates/wb-server/openapi.json` also adds a line under entry 1 of `docs/p0/contracts/change-procedure.md` with the new C5 hash.

Scope (section 5): security-reviewer reads B-04 (`append`, sessions), B-05, B-08, B-09, B-10, Q-02 (scan) and the C5 diff; code-reviewer reads every diff of `2296cbc`, `d44cbcd`, `acbf420`, `d50bf0c` and the A-2 documentation change.

Questions put to the reviewers (open until answered here):
1. Security-reviewer: the Argon2id numbers m=19456, t=2, p=1 (2.7). Signed: _pending_.
2. Security-reviewer: the C5 statuses that come from security rules (401, 403, 421, 429) and the rule of `POST /me/password` (entry 1). _pending_.
3. Security-reviewer and code-reviewer: `HEAD` mapped to `GET` and the mounted-set filter in the session layer (section 3.1 items 1 and 2). _pending_.
4. Security-reviewer: the `admin create` placeholder for `WB_PUBLIC_URL` is never used by that command beyond `Config::from_env` (section 3.1 item 6). _pending_.
5. Code-reviewer: the extra fields of `Caller` and `Arc<Db>` in `AppState` (section 3.1 item 5) need no change in a part B contract. _pending_.
6. Security-reviewer: the accepted risk of an audit row per login attempt under the one audit lock (section 5). Answered 2026-12-15: not accepted for throttled attempts (one address could append without bound); replaced by decision (b) below.

Questions 1 to 5 carry no finding in the EM's handover; the EM fills "signed" or "no finding" from the two reports.

**Reviews done 2026-12-15.** Totals as reported by the EM: security-reviewer 14 findings (high 2, medium 5, low 7); code-reviewer 11 findings (medium 4, low 7); no blocker. The ratings use the reviewers' scale (high, medium, low), not the blocker, major, minor of the template above. Recorded by the solution-architect from the EM's decisions (a) to (i); the architect did not see the two reports. So each line below is one EM decision, which may close several findings of both reviewers, and the rating of each line is for the EM to fill from the reports ("_EM_"). Files are the modules of 2.2 that own the behaviour; the fix wave's diff is the authority. Status "fix wave" means: fixed in code by the pending fix wave (backend-engineer), not yet merged or checked by `scripts/check.sh`. Status "recorded limit" means: not fixed in M1, written down here, in section 5 and where named.

| Id | Finding | Reviewer, rating | Files | Decision | Status |
|---|---|---|---|---|---|
| R-a | Login race: a password reset, change or disable that commits while a login hashes does not stop that login from creating a session with the old password. `POST /me/password` has the same race against a reset | security, _EM_ | `api/auth/handlers.rs`, `wb-store` `auth.rs` | Login transaction starts with a compare-and-set on `app_user` (hash = the one verified, status `active`); a miss is a failed login (401). `change_password` compare-and-set too: 409 when the hash changed (2.9, 2.15) | fix wave |
| R-b | Every throttled login appends an immutable audit row under the one global audit lock: one address fills the disk and starves the pool. A throttled attempt also looks up the user and hashes | security, _EM_ | `api/auth/handlers.rs`, `api/auth/throttle.rs` | Audit a throttled attempt only on the transition into the limited state; later 429s only in `wb_auth_logins_total{outcome="throttled"}`; no user lookup, no hash when throttled (2.8, 2.11) | fix wave; ratified by the PM 2026-12-15 (changes 2.11, approved text T-9) |
| R-c | Throttle check and failure count are separate steps, so N parallel guesses all pass the limit; IPv6 keyed by full address (one /64 gives unlimited keys); eviction scans the map under the mutex | security and code, _EM_ | `api/auth/throttle.rs` | `check` reserves the attempt as a provisional failure; IPv6 keyed by /64, IPv4-mapped as IPv4; purge expired first, then LRU eviction with an index (2.8) | fix wave |
| R-d | `POST /me/password` has no guess limit: a stolen session guesses the current password without bound | security, _EM_ | `api/auth/handlers.rs` | Login throttle keyed by the caller's email and socket address; throttled answers the 403 body of a wrong current password, no hash, audited on transition only; no C5 change, no 429 declared (2.8, 2.15) | fix wave |
| R-e | No timeouts: a slow body, a stuck request or a stuck drain holds a connection or the process | security and code, _EM_ | `api/serve.rs`, `api/middleware.rs`, `api/extract.rs` | Body read 10 s (400 fixed message), per request 30 s (500, log `kind` `request_timeout`), drain 30 s after SIGTERM (2.10). Header-read timeout: known ceiling, `axum::serve` gives hyper no timer | fix wave; header read: recorded limit (`docs/p0/08` §16, section 5) |
| R-f | `create_user` and `reset_user_password` hash inside the open transaction, holding a pool connection for the length of Argon2id | code, _EM_ | `api/auth/users.rs`, `api/auth/handlers.rs` (`admin create`) | Hash before the transaction opens (2.15) | fix wave |
| R-g | Failpoint code can reach a release build; nothing at start shows that failpoints are armed; `Config.failpoints` duplicates the store's own reading | security and code, _EM_ | `wb-store` `failpoint.rs`, `config.rs`, `api/serve.rs` | `compile_error!` for the `failpoints` feature when `debug_assertions` is off; `serve` logs a `warn` line listing armed failpoints; `Config.failpoints` removed; CI-11 (part C, 3C-04) still checks the release artefact (2.3) | fix wave |
| R-h | `WB_HTTP_ADDR` default `0.0.0.0:8080` exposes a native run on every interface; a short `WB_METRICS_TOKEN` is accepted | security, _EM_ | `config.rs` | Default `127.0.0.1:8080` for native runs; containers and compose set `0.0.0.0:8080` explicitly (WB-004); token at least 32 characters, else exit 1 (2.3, `docs/p0/01` §9.1) | fix wave |
| R-i1 | Anyone who knows an email keeps that account in the 900 s email delay with one failed login per delay window; on a local install the only admin is locked out until the delay lapses or the server restarts | security, _EM_ | `api/auth/throttle.rs` | Keep 3A-17 behaviour in M1. Candidate for a later ticket: key the delay on (email, address prefix) and keep a looser global cap per email | recorded limit; PM decided 2026-12-15: keep as is for M1 |
| R-i2 | Throttle key lower-cases with Rust `to_lowercase`, the database with `citext` `lower()`; they differ only on a non-C-locale UTF-8 database | _EM_ | `api/auth/throttle.rs`, `api/auth/handlers.rs` | Record; unverified | recorded limit |
| R-i3 | Cookie has no `__Host-` prefix | security, _EM_ | `api/auth/token.rs` | Needs an ADR-0010 and C5 change, and Safari on `http://` loopback (ĐX-58, WB-005) | recorded limit |
| R-i4 | Concurrent hashing capacity: 16 pool connections, hasher permits = `available_parallelism` | _EM_ | `api/state.rs`, `api/auth/password.rs` | Record (R-b and R-f remove the worst paths) | recorded limit |
| R-i5 | An admin can disable their own account or the last installation admin, and can reset any admin's password without that admin's current password | _EM_ | `api/auth/users.rs` | Decided in 6.7: recovery is `wb-server admin create` | recorded limit (by design) |
| R-i6 | Metrics token compare is SHA-256 of both sides, then XOR fold; the text of 2.1 said XOR fold over equal-length bytes | code, _EM_ | `api/ops.rs` | Keep the code; 2.1 text updated | done (docs) |

Contract text updated with these decisions on 2026-12-15: 2.1, 2.3, 2.8, 2.9, 2.10, 2.11, 2.15, section 5, 6.7; `docs/p0/08` §11, §12, §16; `docs/p0/01` §9.1; `docs/p0/10` §7.3 (covers the build of §7.1); dated notes under 3A-16, 3A-17 and 3A-25 in `WB-003.md`.

Test expectations that change (QA, with the fix wave):
- 3A-17: a run of N throttled logins (same address window or same email delay) appends exactly one `auth.login` `denied` record with reason `throttled` and no `target_id`; `wb_auth_logins_total{outcome="throttled"}` counts all N. The existing assertions (429, `Retry-After`, no session cookie, per-email and per-address cases, restart) stay. Add: an IPv6 /64 case only if the harness can bind a second IPv6 address (else B-05 unit test only).
- 3A-16: unchanged for the three cases it names (limits raised); its "one record per attempt" now excludes throttled attempts after the first.
- 3A-25: a throttled `POST /me/password` (small `WB_LOGIN_FAIL_LIMIT`) answers the same 403 body as a wrong current password, changes nothing, and appends one `user.password_changed` `denied` record per transition. A compare-and-set miss answers 409 (needs a failpoint or unit test in the fix wave to hold the race open).
- 3A-33: the harness's `WB_METRICS_TOKEN` must be at least 32 characters.
- 3A-19 and the other part A criteria: no change.

Status update (2026-12-15): the fix wave is merged as `e0624f5` (from the commit subject); the rows above whose status reads "fix wave" are fixed in that commit. The architect did not read the fix diff.

PM decisions (decided 2026-12-15). The EM proposed, verbatim: "Chấp nhận WB-003 phần A, duyệt ghi kiểm toán lần bị giới hạn chỉ khi chuyển trạng thái, khoá tài khoản giữ như hiện tại". The PM replied "ok" to that exact proposal (not the reply string earlier suggested here).
1. The change of 2.11 (approved T-9 text): ratified.
2. Email-delay lockout of a known email (R-i1): kept as is for M1. Keying the delay on (email, address prefix) stays a candidate for a later ticket.

Outcome: **part A accepted by the PM on 2026-12-15** (`docs/specs/WB-003.md`, "Approval record"). The conditions above (fix wave merged, `scripts/check.sh` green after it, the reviewers' reading of the fix diff, the QA updates) rest on the EM's report behind the proposal; the architect did not see that report.

### 10.2 Review of part B

(Everything in section 10 above this sub-heading is the review of part A; references to "section 10" in part A notes mean that text.)

Scope (section 5): security-reviewer read B-06, B-11, B-12, B-13; code-reviewer read the diffs of `b158903` (W5: B-11) and `48b54a0` (W6: B-12, B-13, Q-04). `scripts/check.sh` was green with 926 tests before the reviews (EM report). Neither review found a critical or high finding. Recorded by the solution-architect on 2026-12-15 from the EM's handover; the architect did not read the two reports or the fix diff. Finding ids and severities are as the EM passed them on ("code" = code-reviewer, "security" = security-reviewer; M medium, L low); where the EM gave none, the cell reads "_EM_". Status values: "fix wave 2026-12-15" = fixed in code by the fix wave now in progress, not yet merged or checked by `scripts/check.sh`; "done (docs)" = changed in `docs/` by this record; "recorded limit" = not fixed in M1, written down here, in section 5 and where named; "chờ PM" = a proposal that waits for the PM's reply (below). Status update (2026-12-15): the fix wave is merged as `a727b43` (from the commit subject) and `scripts/check.sh` was green there with 936 tests (EM report), so every "fix wave 2026-12-15" row is fixed in that commit; the architect did not read the fix diff. The two "chờ PM" rows were approved by the PM on 2026-12-15 (D-1, D-2 below), and part B was accepted the same day.

| Finding | Reviewer, severity | Decision | Status |
|---|---|---|---|
| `crates/wb-server/src/api/members.rs` breaks the import rule of 2.5 | code M1 | Fix in code | fix wave 2026-12-15 |
| Layering inversion: `crate::projects` imports `api::{dto, error, state, validate}`, while `docs/p0/02` §5 says `api` calls `projects` | code M2 | Not in M1. Follow-up refactor ticket (number assigned by the EM): `crate::projects` takes plain values and returns its own error enum; `api` maps DTOs and `ApiError` (section 3.1 item 14) | recorded limit; follow-up ticket |
| Test gaps | code M3, L3, L6 | Add the missing tests | fix wave 2026-12-15 |
| 3B-23 "a cursor that is not from a previous answer" is not testable as written: cursors are unsigned | code M4 | Means "not decodable as a 2.12 cursor"; signed cursors are out of M1. Dated note under 3B-23 and in 2.12 | done (docs) |
| Last-admin rule counts organization-level admin rows of disabled users, and `POST /users/{userId}/disable` ignores memberships: an organization can end with no admin who can log in | security M1, code M5 | Proposal D-1 below | approved by the PM 2026-12-15; built, reviewed and committed with its review fixes in `fcd845f` ("Review of D-1 and D-2" below) |
| Every 403 on a write route appends one permanent `denied` row under the global audit lock: any signed-in user can flood `audit_record` and starve the pool (the part A R-b class) | security M2 | Proposal D-2 below | approved by the PM 2026-12-15; built, reviewed and committed with its review fixes in `fcd845f` ("Review of D-1 and D-2" below) |
| Duplicate helpers | code M6 | Merge: `ApiError::internal_logged`, one shared RFC 3339 helper, `guard::check_scope` (counts as the handler's one guard call, 2.13 note) | fix wave 2026-12-15 |
| CI-03 writer prefixes lack `lock_`; `get_membership` is not listed in 2.5 | code L1 | `lock_` added to the 2.5 naming rule (Q-05 adds it to CI-03 in part C); `get_membership` listed in 2.5 | done (docs) |
| `dto.rs` carries a blanket lint `allow` | code L2 | Remove it; one `expect` with a reason per DTO that needs it | fix wave 2026-12-15 |
| The guard reads the caller's role before the write transaction; a concurrent demotion of the caller is not seen | security low 4, code L4 | For org-level membership changes, re-read the caller's org-level role under the organization lock (2.5, "Admin re-check under the lock"; 2.15). Workspace and project levels are not re-checked | fix wave 2026-12-15 (org level); open (EM) for the other levels |
| Section 3.1 statuses out of date | code L5 | B-11, B-12, B-13, Q-04 done; commits `b158903`, `48b54a0` | done (docs) |
| `repo_url` input rule should be stricter | security low 3 | Refuse bidi characters, an unclosed `[`, any query and any fragment at the `wb-server` layer (2.12 note; tightening of the 3B-22 input rule; `wb-domain` C2 frozen, so D29 is unchanged) | fix wave 2026-12-15; docs done |
| `ScopeChain` can be built outside `wb-store` | security low 5 | Not constructible outside `wb-store` (2.5 note) | fix wave 2026-12-15 |
| `docs/p0/08` §2 layer table says "Bên cấp: maintainer" for project memberships; the role table gives `member.manage` to `admin` only (3B-11) | security, remark | Row 3 split: memberships by the scope's `admin` (`member.manage`); project policy and repo source by `maintainer` | done (docs) |
| Why `lock_organization` uses `FOR NO KEY UPDATE` was not written down | _EM_ | Explained in 2.5 and `docs/p0/08` §2: serialises admin changes, does not block foreign-key inserts | done (docs) |
| A scope admin can enrol any user whose id they know and then sees that user's email and display name | security, _EM_ | By design; recorded in `docs/p0/08` §2 and 2.15 | recorded limit (by design) |
| `repo_url` with an IP-literal or private-range host is stored | security, _EM_ | Refused by the clone-time network check of `docs/p0/08` §9a (M2 and later), not at save time | recorded limit |
| Architect, found while recording: in the working tree on 2026-12-15 (fix wave in progress), the comment of `guard_org_change` in `crates/wb-server/src/projects.rs` says the guard "already audited the attempt" for the under-lock 403; the guard allowed, so no `denied` record exists for that 403 | architect | Follows from the approved 3B-05 (2.5 note): one `denied` record in its own transaction | follows from 3B-05; fixed by the fix wave (`a727b43`): the recheck's 403 appends its record through `projects::audit_refused_recheck`, which calls `guard::append_denied` (read in the working tree on 2026-12-15, not in the commit) |
| Architect, found while recording: `docs/p0/08` §2 layer row 1 says "Bên cấp: admin cài đặt" for organization memberships; under PM-2 (b) the organization's `admin` grants them, the installation admin only creates the organization and sets its policy ceiling | architect | Same fix as row 3 if the EM agrees; not changed by this record | open (EM) |

Contract text updated on 2026-12-15 by this record: 2.5 (naming rule, `ScopeChain`, `get_membership`, lock reason, admin re-check), 2.12 (`repo_url`, cursor), 2.13 (`check_scope`), 2.15 (members), section 3.1, section 5; `docs/specs/WB-003.md` notes under 3B-22 and 3B-23; `docs/p0/08` §2 (layer row 3, lock reason, enrolment by id) and §9a (save-time and clone-time checks).

Test expectations that change with the fix wave (QA):
- 3B-22: add the four `repo_url` cases (bidi, unclosed `[`, query, fragment): 400 with `field` `repoUrl`, no row.
- 3B-11 or 3B-13: an org-level change by a caller demoted after the guard (needs a failpoint or a store-level test to hold the window open) answers 403 and appends one `denied` record.
- 3B-23: unchanged; a well-formed cursor that no answer produced is not a 400 case.

#### Proposals D-1 and D-2 (approved by the PM on 2026-12-15)

The PM replied "duyệt hết, theo đề xuất của em và advisor" to the last EM report, which offered "Duyệt D-1: không vô hiệu hoá admin cuối của tổ chức", "Duyệt D-2: ghi kiểm toán từ chối theo cửa sổ" and "Chấp nhận WB-003 phần B". All three are approved as offered (`docs/specs/WB-003.md`, "Approval record"; `docs/p0/00-gaps.md`, duyệt lần 8). D-1 and D-2 are amendments built after the acceptance of part B. Each has its own `scripts/check.sh` run, review and EM report. The problem and proposal texts below are kept as the PM read them. The "Binding design" of each, decided by the EM with the advisor, replaces the architect's build notes and is the contract.

**D-1. Do not disable the last active admin of an organization** (security M1, code M5). Status: approved by the PM on 2026-12-15; built, QA-checked and reviewed 2026-12-15; committed with its review fixes in `fcd845f` ("Review of D-1 and D-2" below).

Problem. `count_org_admins` counts every organization-level `admin` row, rows of disabled users included, and `POST /users/{userId}/disable` does not look at memberships. So the only active admin of an organization can be disabled, or two admins can be reduced to one disabled one, and the organization keeps no admin who can log in. Recovery then needs database access: under PM-2 (b) the installation admin is not an implicit member, and `wb-server admin create` makes an installation admin with no membership, so it does not restore access to an organization (tasks 6.7 and `docs/p0/08` §16 cover the installation admin only).

Proposal (the EM's).
1. `count_org_admins` counts only organization-level `admin` rows whose user is `active`.
2. `POST /users/{userId}/disable` is refused with 409 `conflict.last_admin` when the user is the last active organization-level admin of any live organization; nothing changes. The disable transaction locks those organization rows first, in id order, before the user update.
3. `reset-password` is unaffected.

Placement (architect, follows from 2.5): `lock_organization` may be called only from `crates/wb-server/src/projects.rs` (CI-03), so the check lives in one new `crate::projects` function that takes the open transaction and is called by the disable handler of `api/auth/users.rs` before the user update; the reader that lists the user's admin organizations is a new `wb_store::projects::list_...` function.

Binding design (EM and advisor, 2026-12-15). It replaces the architect's build notes, which proposed `FOR SHARE` in the count and a second lock pass after the user update; that second pass took organization locks after the user row and could deadlock. Postgres refuses `FOR SHARE` together with an aggregate, so the count takes no row lock. Transactions run at READ COMMITTED (the Postgres default): each statement sees what has committed when it starts, and a row-locking `SELECT` that waited reads the newest committed version of the row.
1. **One lock order on every path.** `organization` rows in ascending id order, then `app_user` rows, then the audit advisory lock last. No path takes an organization lock after a user-row lock.
2. **Disable transaction** (`POST /users/{userId}/disable`). `api::auth::users` opens the transaction and calls `crate::projects::check_user_disable(&tx, user)` as its first statements:
   a. Read the user's admin set without a lock: `wb_store::projects::list_admin_org_ids`, which returns the live (not archived) organizations where the user is active and holds an organization-level `admin` row, in ascending id order.
   b. Call `lock_organization` (`FOR NO KEY UPDATE`) on each, in that order. An organization archived since the read (`false`) leaves the set.
   c. Lock the user row: `wb_store::projects::lock_user_for_update` (`SELECT ... FOR UPDATE`).
   d. Read the set again. If it holds an organization not locked in b, drop the transaction (rollback) and start again from a. After 3 attempts (`DISABLE_ATTEMPTS`) the answer is 409 `conflict.concurrent_change` and nothing is written. A set that shrank needs no retry.
   e. For each organization of the set: `count_org_admins` (active admins, the user included) of 1 or less means 409 `conflict.last_admin`. Nothing is written and the sessions stay live.
   f. Otherwise: `set_user_status`, `revoke_user_sessions`, `audit::append`, commit, as before.
   A user who is already disabled has an empty set (the reader takes active users only), so a repeated disable answers 200 as before. For an unknown user nothing is locked and the update answers 404, as before.
3. **Why `FOR UPDATE`, and why the count needs no row lock.** Every count runs under its organization lock. The disable holds the locks of every organization where the user is an admin, so a count there waits for the disable and then sees the user disabled. A plain `UPDATE app_user SET status` takes only `FOR NO KEY UPDATE`, which does not conflict with `FOR KEY SHARE`. The explicit `FOR UPDATE` conflicts with every row lock, `FOR KEY SHARE` included, so each path of rule 4 waits for the disable.
4. **Paths that give a user an organization admin row lock that user's row first.** After their organization lock, they call `wb_store::projects::lock_user_key_share` (`SELECT status = 'active' ... FOR KEY SHARE`), which waits for a disable that holds the row and then reads the committed status:
   - An organization-level `PUT .../members/{userId}` with role `admin`. This covers an insert and a role update. A role update changes no foreign-key column, so Postgres takes no lock on `app_user` by itself; the explicit lock is required. Disabled target: 404 with `field` `userId` (sub-decision below).
   - `POST /organizations`, for the creator's admin row. Architect addition, not in the EM's first text; **confirmed by the EM on 2026-12-15** (after the review of D-1 and D-2). Without it, a creator whose disable commits while the organization is created leaves a new organization whose only admin is disabled. The new organization row is visible to no other transaction, so no organization lock comes before this user lock. This is the one path that locks a user row without an organization lock first, and it locks no existing organization afterwards, so rule 1 is not broken. Disabled creator: 401 `auth.unauthenticated`, because the disable that won revoked the creator's sessions. Nothing is written.
   Effect: while the disable holds the user row, no new admin row for that user can commit. A promotion that committed before that is seen by the re-read of 2d. So the set that the disable locked is the user's whole admin set until the disable commits.
5. **Demotion and removal (T-16).** The check is `count_other_active_org_admins(org, target)` = 0, giving 409 `conflict.last_admin`. That counts the active admins who stay. An `admin` row of a disabled user never counts (3B-15 note).
6. **Deadlock: none expected; 40P01 is a safety net, not a design path.** Every path follows rule 1. `audit_record` has no foreign key (`crates/wb-store/migrations/0001_baseline.sql`), so `audit::append` takes no row lock on `app_user` after the audit lock. Foreign-key inserts take `FOR KEY SHARE` on `organization`, which does not conflict with `FOR NO KEY UPDATE`. Foreign-key inserts that name a user (`membership.user_id`, `membership.created_by`, `project.created_by`, `user_session.user_id`; 0001 lines 83, 95, 106, 111) take `FOR KEY SHARE` on that `app_user` row and so wait behind the disable's `FOR UPDATE`; none of them takes a conflicting organization lock afterwards, so they wait without a cycle. Login takes its `app_user` row lock first and no organization lock. If a deadlock still happens, Postgres rolls back one transaction and the answer is 500.
7. **Placement.** `api::auth::users` calls `crate::projects::check_user_disable`, the direction of `docs/p0/02` §5. The `lock_` functions on `app_user` are in `wb_store::projects`, which CI-03 allows only in `crate::projects` (2.5 note). The update of `app_user` stays in `wb_store::auth`, called from `api::auth`.

Sub-decision (the EM delegated it to the architect and approved it in advance, 2026-12-15): **a disabled user cannot be given the organization-level `admin` role.** An organization-level `PUT` with role `admin` for a disabled user answers 404 `not_found` with `field` `userId`, the answer for an unknown user, and writes nothing. Reasons:
- It needs no new code string and no C5 change: 404 with `userId` is already declared and used (3B-11).
- A disabled account is treated as absent for a new grant, as login treats it like an unknown email (3A-15).
- The scope is narrow. Other roles and the workspace and project levels are unchanged, so an admin can still demote or remove the rows of a disabled user.
A new code such as `conflict.user_disabled` was not chosen: it would add a code string for one case.

Tests (QA; the sweep list after D-2 also applies):
- 3A-22: disabling the last active organization admin gives 409 `conflict.last_admin`, the user stays active and the sessions stay live. With a second active admin, the disable gives 200.
- 3B-15: in an organization with two admin rows, one of them a disabled user, demoting or removing the active admin gives 409.
- 3B-11: an organization-level `PUT` with role `admin` for a disabled user gives 404 with `field` `userId` and writes no row. With role `viewer` it gives 200.
- Concurrency: a store test or acceptance test runs a disable of admin X and a demotion of admin Y of the same organization at the same time, repeated. At the end at least one active admin remains, and exactly one of the two requests gets 409.
- The retry path (2d) is proved by the unit test of `needs_retry`. A black-box race test of it needs a failpoint that holds the transaction open between 2a and 2c. None exists at M1, so it is not required.

Consequences (corrected 2026-12-15; the paragraph read "409 on `disableUser` changes `openapi.json`"). **No C5 change.** The committed `crates/wb-server/openapi.json` already declares 409 on `disableUser` ("State conflict: duplicate, last organization admin, invalid state transition, or Idempotency-Key reused with another body"), because the status matrix of 2.9 puts 409 on every method other than GET. So D-1 changes no hash, adds no line to `docs/p0/contracts/change-procedure.md`, and needs no change to Q-01. No migration. Security-reviewer and code-reviewer read the lock order on every path.

Text that lands on approval (the architect writes it after the reply; landed 2026-12-15 in each place below, with the binding design above):
- 3A-22 note: the criterion holds as written; disabling the last active organization-level admin of a live organization answers 409 `conflict.last_admin`, changes nothing and leaves the sessions live; reset-password is unaffected.
- 3B-15 note: "the only `admin`" means the only active organization-level admin; an `admin` row of a disabled user does not count.
- 2.5 (`count_org_admins`, the new reader), 2.15 (`POST /users/{userId}/disable`: 409), `docs/p0/08` §2 (last-admin bullet), and a recovery sentence in `docs/p0/08` §16 next to the 6.7 line: "Through the API no live organization is left without an active admin (D-1). A state reached outside the API is repaired in the database by the operator; `wb-server admin create` does not give access to an organization (PM-2 (b))."
- `docs/p0/00-gaps.md`: the next "Duyệt lần" entry.

Exact reply to approve: **Duyệt D-1: không vô hiệu hoá admin cuối của tổ chức**

Alternative: **D-1: ghi nhận giới hạn**. Then nothing in the code changes; a line in `docs/p0/08` §16 and the section 5 row record the limit and the database-only recovery.

**D-2. Audit refusals per window** (security M2). Status: approved by the PM on 2026-12-15; built, QA-checked and reviewed 2026-12-15; committed with its review fixes in `fcd845f` ("Review of D-1 and D-2" below).

Problem. Every 403 on a write route appends one permanent `denied` row in its own transaction under the one global audit lock (2.11, 3B-05). Any signed-in user can send 403s in a loop: the immutable table grows without bound and every audited write in the installation queues behind those appends, the same class as R-b of part A.

Proposal. The transition rule of R-b, applied per (actor id, action):
1. The first 403 of a window per (actor id, attempted action) appends the `denied` record as today; later 403s of the same actor and action inside the window append nothing. Window: 60 s, a named constant (no new environment variable at M1; one can be added later without changing the rule).
2. Every 403 on a write route, audited or not, counts in a new metric `wb_authz_denied_total{action}`, hand-written like the part A metrics (2.16); the label takes only the action names of 2.11, so its set is fixed.
3. The answer stays 403; never 429.
4. Scope: the guard's `Deny` on a write route and the under-lock 403 of 2.5. A throttled or wrong-password `POST /me/password` keeps its own rule of 2.11.
5. The window state is in memory, per process, bounded by users times the fixed action list, purged like the throttle maps (2.8); a restart audits the first 403 again. M1 runs one instance.

Consequences. Changes the approved criterion 3B-05 ("one record per 403") and contract 2.11; after approval the architect adds dated notes to 2.11, 3B-05, 2.16, `docs/p0/08` §12 and `docs/p0/09` §7, and the next "Duyệt lần" entry in `docs/p0/00-gaps.md`. No C5 change (the 403 bodies stay), no migration. QA changes 3B-05: a first 403 appends one record; a second one by the same actor and action inside the window appends none and raises the metric; a different action appends again. Security-reviewer reads the window key and the label set.

Exact reply to approve: **Duyệt D-2: ghi kiểm toán từ chối theo cửa sổ**

Alternative: **D-2: giữ như hiện tại**. Then 3B-05 holds as written and the flood is a recorded limit for M1 in `docs/p0/08` §12 and section 5.

Landed 2026-12-15: notes in 2.11, 2.14, 2.16, 3B-05 (`WB-003.md`), `docs/p0/08` §12, `docs/p0/09` §7, and `docs/p0/00-gaps.md` duyệt lần 8.

Binding design (EM and advisor, 2026-12-15):
1. **The gate is inside `guard::append_denied`.** Both `guard::check` (`Deny` with `deny_action` set) and the under-lock 403 of 2.5 (`projects::audit_refused_recheck`) pass through it, so no handler changes and no 403 on a write route escapes the rule.
2. **Key and window.** The key is (actor user id, attempted action). The window is fixed: 60 s (`DENY_WINDOW`, a named constant, no environment variable) from the audited 403. A repeat inside the window does not move it, so a steady flood is audited once per window. The key has no organization: a 403 for the same action in another organization inside the window is counted but not audited.
3. **Reserve, then append.** `reserve(user, action, now)` returns `true` only for the first 403 of a window, and the slot is taken at once (as the login throttle reserves, 2.8). The caller then appends the `denied` record in its own transaction. If the append fails, or the handler is cancelled, a drop guard gives the slot back, but only if it is still the reservation made at `now`. A failed append answers 500 and counts nothing, because it is not a 403. `false`: no append.
4. **Metric.** `wb_authz_denied_total{action}` counts every 403 that reaches `append_denied`, audited or not (2.16). Label set: `WRITE_ACTIONS`, the eight write actions of 2.11 (the constant lives in `metrics.rs`; EM decision 2026-12-15, review code L4, section 5). The series always lists all eight, zero included. An action outside the list is not counted (a programming error; the unit tests check that the list is sorted, has no duplicate and maps to a known `target_type`).
5. **Bounded map.** At most 100 000 entries (`MAX_DENY_ENTRIES`); the natural bound is users times eight actions. Each insert first purges expired windows from the front. If the map is still full, the oldest window is evicted, and that pair is audited once more: the failure mode is more audit, not less. Insertion order is expiry order, because windows never move, so no step scans the map under the mutex. Difference from the throttle's LRU: eviction is oldest-window-first. That is the same here, because a suppressed repeat does not touch its entry.
6. **Clock.** `append_denied_at(.., now: Instant)` takes the time; `append_denied` passes `Instant::now()`. Window expiry is proved by unit tests with injected instants only. No acceptance test sleeps 60 s.
7. **State.** In memory, per process, in `AppState.denied_window` (2.14). A restart audits the first 403 again. M1 runs one instance.
8. **Out of scope.** Login and `POST /me/password` keep their own rule of 2.11 (they do not call `append_denied`). Reads write no record.

Test sweep for QA (D-2 changes the 3B-05 assertions; found by reading the tests on 2026-12-15):
- Assertions that change, because they expect one more `denied` record per 403:
  - `b_tenancy.rs`, `t3b05_a_403_on_a_write_route_is_audited_as_denied_and_401_404_are_not`: one 403 per action, so it should still hold. Check that no earlier 403 of the same actor and action ran on the same server inside 60 s.
  - `b_tenancy.rs`, `t3b05_a_refused_caller_gets_403_or_404_even_when_the_body_is_invalid`: asserts +1 per request. It must assert +1 for the first 403 of each (actor, action) and +0 for a repeat, plus the metric.
  - `b_at01.rs`, `at01` and `t3b28_at01_returns_the_same_statuses_locally_and_hosted`: the viewer's 403 gives +1 per configuration. That holds only if each configuration runs on its own server, or with a different viewer or action. Otherwise the second gives +0.
  - Any helper or scene that repeats a 403 by the same actor and action on one server: `t3b03_a_member_without_the_permission_gets_403_and_nothing_is_written` (it asserts no row; check whether it counts audit records).
- Additions (no `denied` assertions there today):
  - `b_members.rs` `t3b11_*` and `t3b13_*`: the maintainer's 403 appends one `membership.set` or `membership.removed` `denied` record, and a repeat appends none.
  - `a_users.rs` `t3a24_users_routes_are_for_installation_admins_only`: a repeat of the same refused route appends none.
- New cases for 3B-05: a first 403 appends one record; a second 403 by the same actor and action inside the window appends none, and `wb_authz_denied_total{action="..."}` rises by 2; a different action, or a different actor, appends again. Expiry: unit test only (rule 6).
- Untouched: `a_sessions.rs` (3A-16) and `a_throttle.rs` (3A-17, 3A-25), which keep their own rule of 2.11.
- 3A-33: `/metrics` now also shows `wb_authz_denied_total`. The existing assertions are not affected; add the family name to the expected text if the test lists families.

#### Review of D-1 and D-2

Scope: security-reviewer and code-reviewer read the uncommitted D-1 and D-2 code in the working tree, after QA reported 89 acceptance tests and 131 store tests passing (QA report, passed on by the EM). Neither review found a critical or high finding. Recorded by the solution-architect on 2026-12-15 from the EM's handover; the architect did not read the two reports. Finding ids and severities are as the EM passed them on. These ids are local to this review: "security M1" here is not the part B "security M1" of the table above (which became D-1). Where the EM passed on no description, the cell reads "_EM_". The mapping of code M1, M2 and M3 to the three test items follows the order in which the EM listed them. Status values: "in `fcd845f`" = fixed in code by the fix wave of this review and committed in `fcd845f`, which carries every fix of this table (EM answer, 2026-12-15), checked by the green `scripts/check.sh` run of 1023 tests on `fcd845f` plus the first summary fix (EM report); "done (docs)" = changed in `docs/` by this record; "recorded limit" = not fixed in M1. (Until 2026-12-15 these rows read "fix wave 2026-12-15", in progress.)

| Finding | Reviewer, severity | Decision | Status |
|---|---|---|---|
| The D-1 key-share check in `create_organization` was an architect addition waiting for the EM (D-1 rule 4) | _EM_ | Confirmed by the EM. Wording updated in D-1 rule 4, section 1 item 5 and `docs/p0/08` §2 | done (docs) |
| An organization admin can give any known active user X the organization-level `admin` role, then leave. X cannot be disabled (409 `conflict.last_admin`) and the installation admin cannot add another admin (PM-2 (b)); the only containment is reset-password of X, which revokes all of X's sessions | security M1 (medium) | Recorded limit for M1, not fixed. QA adds, in the fix wave, a test that pins today's behaviour: `t3b15d_known_limit_an_org_admin_can_pin_a_user_as_last_admin`. Proposed follow-up (ĐX, number assigned by the EM; for a PM decision later, no reply needed now): option (a), refuse an organization-level `admin` grant to a user who has no membership in that organization. Recorded in section 5, 6.7 and `docs/p0/08` §16 | recorded limit; test: in `fcd845f`; option (a): done (docs) as a proposal |
| A 403 suppressed by the D-2 window leaves no trace of the actor | security L1 | One structured log line per suppressed 403, `kind` `authz_denied_suppressed`, with `actor_id`, `action`, `organization_id`, at `info` (2.11, 2.16; `docs/p0/08` §12, `docs/p0/09` §7). A log event, not a metric label | in `fcd845f`; docs done |
| The under-lock caller re-check reads the caller's role but not whether the caller's account is still active | security L2 | The re-check also calls `lock_user_key_share(caller)` after the organization lock and requires `Some(true)`, else 403 with its `denied` record. Lock order unchanged (2.5, "Caller must be active") | in `fcd845f`; docs done |
| Concurrency tests accept more than one 409 in a race | code M1 | Assert exactly one 409 per race (D-1 tests, "Concurrency") | in `fcd845f` |
| Concurrency tests tolerate 500 answers | code M2 | The count of 500 answers must be 0 (a 40P01 is a safety net, not a design path, D-1 rule 6) | in `fcd845f` |
| No store-level test of the key-share check | code M3 | Add a store test for the key-share check (`lock_user_key_share`) in `crates/wb-store/tests/store_projects.rs` | in `fcd845f` |
| `WRITE_ACTIONS` lives in `api::guard` and `metrics.rs` imports it, a module outside `api` depending on `api` | code L4 | Move the list into `metrics.rs`; `guard` imports it (2.16, section 5 row resolved) | in `fcd845f`; docs done |
| _EM_ | code L8 | _EM_ | in `fcd845f` |
| Sweep deviation: the QA work departs from the test sweep list above (the EM's summary; detail not passed on). The architect's reading of `git status` on 2026-12-15: `b_lastadmin.rs` is new and `b_common/mod.rs` changed, while `b_members.rs` and `a_users.rs`, both on the sweep list, are unchanged | code L9 | Record the deviation; the files as built are listed in section 1 | in `fcd845f`; docs done |

Status update (2026-12-15): D-1 and D-2 are committed as `fcd845f` (from the commit subject), with every fix of this table (EM answer), and `scripts/check.sh` was green with 1023 tests on `fcd845f` plus the first fix of the `scripts/check.sh` summary, uncommitted (EM answer). The architect did not read the diff.

### 10.3 Review of part C

Planned scope (section 5): security-reviewer reads Q-05 (CI-02, CI-03) and D-01; code-reviewer reads every diff of part C (`9123667`, W7: B-14, Q-05, the D-01 summary step). The handover says only "review of part C"; the findings also cover `clippy.toml` and the seed scan. `scripts/check.sh` was green with 1023 tests before the record, on `fcd845f` plus the first fix of the summary (EM answer; section 1, "Progress of part C"). Totals as the EM passed them on: security-reviewer no critical or high, 9 medium, 5 low; code-reviewer no critical or high, 4 medium, 7 low. Recorded by the solution-architect on 2026-12-15 from the EM's handover; the architect did not read the two reports or the diff. The EM passed on the findings grouped, without ids and without a severity per finding, so each row below is one finding group with its EM decision, and a row may close findings of both reviewers; "_EM_" marks what the handover did not give. Status values (2026-12-15, after the fix wave was committed): "in `737e0b6`" = fixed in code by the fix wave of this review and committed in `737e0b6` (from the commit subject), checked by the EM's green `scripts/check.sh` run of 1056 tests on the tree with the `737e0b6` code (EM report; the architect did not see the output), and read by the security re-review below (the EM and QA reports state the fix; before the commit the architect read the rule tables of `ci02_modules.rs`, `ci03_writers.rs`, `ci06_migrations.rs`, `ci07_clippy.rs`, `ci11_features.rs`, the needles of `support/scan.rs`, `crates/wb-workflow/clippy.toml` and the summary of `scripts/check.sh` in the working tree, not the whole diff); "done (docs)" = changed in `docs/` by this record; "recorded limit" = not fixed in M1. (Until 2026-12-15 the fixed rows read "fixed in the working tree, check.sh rerun pending".) No row is "open (EM)".

| Finding | Reviewer, severity | Decision | Status |
|---|---|---|---|
| CI-02 and CI-03 scanners evaded by aliasing: `pub use axum as ...`, `extern crate ... as ...` | _EM_ | The scanners cover both forms (Q-05 note) | in `737e0b6` |
| Scanners evaded by raw identifiers (`r#...`) | _EM_ | The scanners cover them: the lexer reads `r#axum` as `axum` (Q-05 note) | in `737e0b6` |
| Scanners evaded by `#[path]` and `include!`, which pull in text the walk does not attribute to the file | _EM_ | The scanners cover both: named, except `include!(concat!(env!("OUT_DIR"), ..))` in `crates/wb-proto/src/lib.rs` (Q-05 note; section 3.1 item 26, architect: confirmed) | in `737e0b6` |
| Scanners evaded by macros (a macro that builds the call or path) | _EM_ | Token-level detection in CI-03: a `wb_store` path that a macro builds (`wb_store::auth::$f()`, `wb_store::$m::f()`) is named, because the scan cannot read which function it calls (2.5). Limit: a macro that pastes the identifier together (`paste!`-style) is out of reach. Architect: a split-argument macro (`$m::auth::$f()` called as `m!(wb_store, insert_user)`) is likely not named either (not proven; proposed fix in 2.5). CI-02 has no macro rule. Update (security re-review of `737e0b6`): the split-argument case is the re-review's finding M-1, routed to the proposed WB-006 (rows below) | in `737e0b6`; paste-style and split-argument: known limit, WB-006 proposed |
| Char-literal bug in the shared lexer (`ci_scan`) | _EM_ | The lexer reads a char literal (`'a'`, `'\n'`, `'\u{..}'`, `'"'`) apart from a lifetime (`'a`) (EM and QA reports; the architect saw only the comment of that branch in `ci_scan/mod.rs`; Q-05 note) | in `737e0b6` |
| A directory named `tests` or `target` anywhere in a path was exempt or skipped | _EM_ | The walk skips only the top-level `crates/<crate>/target`; the test exemption is `crates/<crate>/tests/` only (Q-05 note, 2.5) | in `737e0b6` |
| The `#[cfg(test)]` exemption skipped the rest of the file after the attribute | _EM_ | Skip only the body of the test module (Q-05 note, 2.5) | in `737e0b6` |
| A store writer whose name has no writer prefix escapes CI-03 | _EM_ | Every `pub fn` of the non-infrastructure store modules, and every `pub use` of `wb-store`'s `lib.rs`, is classified writer or reader, or is on `PURE_FNS` (2.5; section 3.1 item 25, architect: confirmed) | in `737e0b6` |
| CI-03 scanned `wb-server` only | _EM_ | Every crate's `src/` outside `crates/wb-store`, for the call rule and the `use` ban together; all of `crates/wb-server/` keeps the `use` ban (2.5, "CI-03 scope, widened"; section 3.1 item 24). Architect: confirmed | in `737e0b6`; docs done |
| CI-06 down-migration name check (_EM_: detail not passed on) | _EM_ | Refuse a down word of the list (`rewind` kept) as the whole first or last word of the slug; middle words legal; ignore `.DS_Store` (Q-05 note; section 3.1 item 27, architect: confirmed) | in `737e0b6` |
| CI-07 required-entry check (_EM_: detail not passed on) | _EM_ | `REQUIRED` holds exactly the six entries of B-14; extra entries allowed (Q-05 note). The extra entries are pinned only where a mutation case exists (B-14 note) | in `737e0b6` |
| `wb-workflow` `clippy.toml` gaps: `UNIX_EPOCH.elapsed()`, `Instant::elapsed`, `RandomState`, `time::OffsetDateTime::now_utc`, `std::thread::sleep` | _EM_ | `disallowed-types` `Instant`, `SystemTime`, `RandomState`; `disallowed-methods` `time::OffsetDateTime::now_utc`, `std::thread::sleep`; after QA's mutation cases (architect remark 3) also `SystemTime::elapsed`, `SystemTime::duration_since`, `Instant::elapsed`, `HashMap::new`, `HashSet::new`; `ci07_clippy.rs` 13 tests green (QA report) (B-14 note) | in `737e0b6`; other hash-map constructors: recorded limit |
| CI-11 checked each binary for the host target only | _EM_ | `--target all` on the per-binary listing and a workspace-wide listing with the same refusal (Q-05 note; section 3.1 item 29, architect: confirmed) | in `737e0b6` |
| Seed scan looked only for the raw, JSON-escaped and `COPY`-escaped forms (Q-02 code) | _EM_ | Add base64 (standard and URL-safe, three offsets), percent-encoded and 16-character prefix needles, the prefix for seeds of 24 characters or more (2.17 note; section 3.1 item 28, architect: confirmed) | in `737e0b6` |
| `scripts/check.sh` summary did not show CI-05, CI-08, CI-10 and CI-12, and some keys were coarse | _EM_ | Keys `3B=t3b24`, `CI-08=t3b26`, `CI-08=t3b27`, `CI-10=t3c06`, `CI-05` by the `proto_check` test binary (architect remark 1); `t3c08` needs 9 passing tests (3 tests x 3 crates); informational line for CI-12 only (D-01 note) | in `737e0b6` |
| `CLIPPY_CONF_DIR` not unset, so the environment could point clippy at another `clippy.toml` | _EM_ | `unset CLIPPY_CONF_DIR` in `scripts/check.sh` (D-01 note) | in `737e0b6` |
| Usage text of `wb-daemon` and `wb-worker` differs from `wb-server` | _EM_ | Same wording as `wb-server` (2.4 note) | in `737e0b6` |
| Test-name pitfalls (_EM_: detail not passed on) | _EM_ | Recorded limit (EM decision): the summary counts passing tests by name prefix, so a test named for a criterion that asserts nothing passes the summary. Only review catches it: code-reviewer reads the assertions of every new `t3*` test (section 5) | recorded limit |
| `9123667` alone fails the `ci03` test | _EM_ | Not rewritten; recorded (section 3.1 item 23) | done (docs) |

Deviations of the build, recorded with this review (section 3.1 items 17 to 22): `ci_scan/mod.rs` added; the CI-11 command; the CI-07 scratch crate under `target/ci07`; known `frameworkId` literals `claude-code` and `codex` only (five since the fix wave); 3C-06's printed seed simulated by appending a line; `c_access_log.rs` uses the `b_common` helpers. Deviations of the fix wave, with the architect's sign-off (section 3.1 items 25 to 30): `PURE_FNS`; the `include!` allowance; the CI-06 word rule; the seed needles; the two CI-11 listings; the `ci02_modules.rs` run time of 14 to 27 s.

Answers to the architect's questions (EM, 2026-12-15):
- The green run of 1023 tests was on the tree `fcd845f` plus the first fix of the `scripts/check.sh` summary (uncommitted).
- `fcd845f` carries every fix of "Review of D-1 and D-2" (10.2).
- The `t3c08` minimum is 9 (3 tests x 3 crates), not 3.
- The CI-03 `use` ban is widened together with the call rule to every crate's `src/` outside `crates/wb-store` (2.5).
- The rows that were "open (EM)": macros and the char-literal lexer bug are fixed in the fix wave; test-name pitfalls stay a recorded limit.

Architect remarks, for the EM (none blocks the fix wave). Outcome (2026-12-15): remarks 1 and 2 fixed; remark 3 confirmed by QA and fixed for the proven cases; all three committed in `737e0b6`, with the EM's `scripts/check.sh` run green (1056 tests). Each remark ends with its outcome.
1. **CI-05 by an informational line does not show that it ran.** 3C-09 requires the output to show that CI-05 ran. A fixed line prints whether or not the `proto_check` test binary ran. The summary already reads the binary name of each `Running` line but counts it only for `ci<NN>_` binaries, so a key that counts the passing tests of the `proto_check` binary costs one awk line and one entry. CI-12 is different: the fmt and clippy `==>` lines come before the summary under `set -e`, so reaching the summary proves they passed. **Outcome: fixed in `737e0b6`.** `scripts/check.sh` keys `CI-05=ci05` by the `proto_check` test binary (read in the working tree); CI-12 keeps its informational line.
2. **`frameworkId` list.** `langgraph`, `crewai` and `openai-agents` are `AgentFrameworkId` values too (`docs/p0/00-overview.md`), and none of them is an ordinary word. Today they appear only under `tests/` and in a `#[cfg(test)]` module (`crates/wb-domain/src/values.rs`), so adding them to `KNOWN_FRAMEWORK_IDS` would not fail the current tree. `custom` and `native` stay out, because they are ordinary words. **Outcome: fixed in `737e0b6`.** `KNOWN_FRAMEWORK_IDS` holds `claude-code`, `codex`, `langgraph`, `crewai`, `openai-agents`; `custom`, `native` and `acp` are legal (read in `ci02_modules.rs`).
3. **Clock and hash-seed sources that no type path names.** `disallowed-types` lints a written type path; `std::time::UNIX_EPOCH.elapsed()` names a constant, and `HashMap::new()` takes `RandomState` as a default type parameter, so neither may be caught. Not proven (the architect has no shell). If a CI-07 mutation case shows they pass, add `std::time::SystemTime::elapsed` (and `std::collections::HashMap::new`, `HashSet::new`, or a `BTreeMap` rule) to `disallowed-methods`. **Outcome: confirmed by QA and fixed.** With the first `clippy.toml` of the fix wave, `std::time::UNIX_EPOCH.elapsed()`, `HashMap::new()` and `HashSet::new()` passed clippy (QA tests). The EM added `std::time::SystemTime::elapsed`, `SystemTime::duration_since`, `Instant::elapsed`, `std::collections::HashMap::new` and `HashSet::new` to `disallowed-methods`; `ci07_clippy.rs` has 13 tests, green (QA report), with a mutation case for each proven form. Left as a recorded limit, not blocking at M1 (no workflow logic): other hash-map and hash-set constructors (`default`, `with_capacity`, `from`, `collect()`), and the required lists of CI-07 (`REQUIRED_STD`, `REQUIRED_EXTERNAL`) pinning only the six B-14 entries. Follow-up when `wb-workflow` gets logic (B-14 note): `disallowed-types` for `std::collections::HashMap` and `HashSet`, and every entry in the required lists.

Contract text updated on 2026-12-15 by this record: section 1, 2.4, 2.5, 2.17, the B-14, Q-05 and D-01 blocks, section 3.1, section 5; notes under 3C-01, 3C-02, 3C-04, 3C-06, 3C-09 and the part C line of "Definition of Done" in `docs/specs/WB-003.md`. Updated again on 2026-12-15 with the final state of the fix wave: the same places, plus 3C-03 and 3C-05 notes in `docs/specs/WB-003.md`, section 3.1 items 25 to 30, and the D-1 and D-2 statuses of 10.2.

`docs/p0/10` §6 (CI-03, CI-07 and CI-11 rows) states each check in general terms (the 07 §4 table, `clippy` with `disallowed-methods`, the features of the release artefact); the fix wave stays inside those three rows, so no edit of them follows from it. Other `docs/p0` text was not re-read for this record. The known limits of the security re-review are recorded in `docs/p0/08` §16 (2026-12-15); no other `docs/p0` text changes.

#### Security re-review of the fix wave (`737e0b6`)

Scope: security-reviewer read the fix wave of the first table of 10.3 as committed in `737e0b6`. No critical or high finding; 3 medium (M-1 to M-3) and 6 low (L-1 to L-6), plus a list of likely M2 false positives. These counts are the re-review's own; the first security review of part C was 9 medium and 5 low (above). Ids are local to this re-review. Recorded by the solution-architect on 2026-12-15 from the EM's handover; the architect did not read the re-review report or the scanner code behind these findings, so each row records the finding as the EM worded it and does not explain the mechanism. Code-reviewer read the `737e0b6` diff too: done 2026-12-16 ("Code review of the fix wave", below).

EM decision for every row: not fixed in M1. Each is a known limit of the CI guards, collected in one follow-up ticket, **WB-006 "CI guard hardening"**: proposed, not specified; the PM decides later, no reply needed now. The CI guards catch honest mistakes (the findings touch CI-01, CI-02, CI-03, CI-07, CI-11 and `scripts/check.sh`). Deliberate evasion by an insider or by an injected agent is covered by human review, not by these scans.

| Finding | Reviewer, severity | Decision | Status |
|---|---|---|---|
| M-1: a macro that takes the crate and the function as separate arguments evades CI-03 (`m!(wb_store, insert_user)`). The architect's "likely, not proven" reading of 2.5 and of the macro row of the first table is now a reviewer finding | security re-review, medium | Known limit, WB-006 proposed (the proposed fix of 2.5 goes to WB-006) | recorded limit |
| M-2: a writer defined as a method inside an `impl` of a store module is never named at the call | security re-review, medium | Known limit, WB-006 proposed (qualifies the 2.5 classification) | recorded limit |
| M-3: raw SQL (`tx.execute("UPDATE ...")`) from any server file bypasses CI-03, because `Tx` and `GenericClient` are public | security re-review, medium | Known limit, WB-006 proposed | recorded limit |
| L-1: the `PURE_FNS` and `READER_NAMES` allowances are keyed by name only; `test-support` is not in the `FORBIDDEN` list of CI-11 | security re-review, low | Known limit, WB-006 proposed (section 3.1 items 25 and 29) | recorded limit |
| L-2: the `include!` allowance is checked per line; `use std::include as ..` is not named | security re-review, low | Known limit, WB-006 proposed (section 3.1 item 26) | recorded limit |
| L-3: repository config changes can switch gates off: a dependency rename of `axum`, `tonic`, `wb-proto` or `wb-store` is not refused by CI-01; `#![allow(clippy::disallowed_*)]` or a `.clippy.toml` in `wb-workflow` is not named by CI-07 | security re-review, low | Known limit, WB-006 proposed | recorded limit |
| L-4: an inline `pub mod` in `crates/wb-store/src/lib.rs`, and root types, escape the store classification | security re-review, low | Known limit, WB-006 proposed (2.5) | recorded limit |
| L-5: the CI-03 `use` ban covers `src/` only outside `wb-server`, while CI-02 covers more | security re-review, low | Known limit, WB-006 proposed (2.5, "CI-03 scope, widened") | recorded limit |
| L-6: `scripts/check.sh` counts the `t3c08` minimum in total across crates (already a limit in the D-01 note); `RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS` and `CLIPPY_ARGS` are not unset | security re-review, low | Known limit, WB-006 proposed | recorded limit |
| Likely M2 false positives: a server function named like a store writer; inherent `new` or `as_str` in store modules; the `disallowed-types` entries `Instant` and `SystemTime` (when `wb-workflow` gets logic); no allowed caller for a future `wb_store::workflow` writer | security re-review, no severity | Rule table edit in M2 | recorded limit (M2 rule table edit) |

#### Code review of the fix wave (`737e0b6`)

Scope: code-reviewer read the `737e0b6` diff. No critical or high finding; 2 medium (M-a, M-b) and 7 low (L-a to L-g). Ids are local to this review. Recorded by the solution-architect on 2026-12-16 from the EM's handover; the architect did not read the review report. The architect read the module headers of `ci03_writers.rs` and `ci02_modules.rs` and the `cargo tree` arguments of `ci11_features.rs` to correct section 3.1 items 24, 26 and 29.

EM decision: M-b is fixed. Every other row is a known limit or a test-quality follow-up, not fixed in M1, collected in the proposed **WB-006 "CI guard hardening"** (not specified; the PM decides later, no reply needed now). None blocks part C.

| Finding | Reviewer, severity | Decision | Status |
|---|---|---|---|
| M-a: inside `crates/wb-store/src`, CI-03 misses one module calling another module's writer by a short path (`use crate::auth; auth::insert_user(..)`, or `use super::auth::{insert_user}; insert_user(..)`) | code review, medium | Known limit, WB-006 proposed. Proposed fix: run the short-path and bare-name checks for store files too, skipping a file's own module (section 3.1 item 24) | recorded limit |
| M-b: CI-11 ran `cargo tree --offline --target all`, which can fail on a clean runner that lacks other hosts' crates | code review, medium | Fixed by the EM on 2026-12-16: `ci11_features.rs` runs `cargo tree --locked` without `--offline` (working tree, committed with this note; `ci11` 8 tests green, EM run) (section 3.1 item 29). Committed as `e5c68b7` (from the commit subject); full `scripts/check.sh` green there with 1056 tests (EM report) | fixed in `e5c68b7` |
| L-a: tests that cannot fail for the stated reason: the raw-identifier cases pass on the old lexer except the `paths()` assert; `pct()` uses the same algorithm as `percent_forms`; `LONG_SEED` (30 bytes) has no padding difference; `hits` matches raw text; the logical-or assert of `ci11` | code review, low | Test-quality follow-up, WB-006 proposed | recorded limit |
| L-b: documentation claims more than the code: section 3.1 item 26 (`OUT_DIR` in a string, the test uses a comment); the 10.3 row "every `pub use` ... is classified"; item 24 (says `src/`, the call rule covers every file outside `wb-store`, tests included); the `acp` comment (item 20); a garbled sentence in the `ci07_clippy.rs` header | code review, low | Items 24 and 26 corrected in `docs/` by this record; the code comments and the 10.3 row: follow-up, WB-006 proposed | done (docs) for items 24 and 26; rest recorded limit |
| L-c: duplicated code and `ci02` run time: `added` runs the full check twice for about 80 mutations (section 3.1 item 30); helpers duplicated between `ci02` and `ci03`; `ci07` and `ci11` each own a `root()` | code review, low | Follow-up, WB-006 proposed | recorded limit |
| L-d: the file-path field of `WRITER_MODULES` is unused | code review, low | Follow-up, WB-006 proposed | recorded limit |
| L-e: the `ci07` `no_config` control depends on clippy's search of parent directories for a config | code review, low | Follow-up, WB-006 proposed: write an empty `clippy.toml` in the scratch crate | recorded limit |
| L-f: the percent needles cover only the RFC 3986 unreserved characters | code review, low | Follow-up, WB-006 proposed: decode, then search | recorded limit |
| L-g: no test pins the wording of the `wb-daemon` and `wb-worker` usage text (2.4 note) | code review, low | Follow-up, WB-006 proposed | recorded limit |

Final state (2026-12-16): the fix wave is committed as `737e0b6` (from the commit subject); the EM's `scripts/check.sh` run on the tree with the `737e0b6` code is green with 1056 tests (EM report; the architect did not see the output), which confirms 3C-09; the security re-review is done (no critical or high; its rows are known limits, WB-006 proposed); the code review of the fix wave is done (no critical or high; M-b fixed by the EM, `ci11` 8 tests green; the other rows known limits, WB-006 proposed). The EM did not report a full `scripts/check.sh` rerun after the M-b fix. Part C is ready for PM acceptance; it is not accepted.

Update (2026-12-16): the M-b fix is committed as `e5c68b7` (from the commit subject), and the EM's full `scripts/check.sh` run at `e5c68b7` is green with 1056 tests: 3A 33/33, 3B 27/27, 3C 8/8, CI groups each with a passing test (EM report; the architect did not see the output). This closes the missing rerun above. The M-b fix is the EM's own; no review of the `e5c68b7` diff is recorded, and it is covered only by the `ci11` tests and the full run. **Part C accepted by the PM on 2026-12-16 at `e5c68b7`** (reply "duyệt hết"; `docs/specs/WB-003.md`, "Approval record"). Every "recorded limit" row of 10.3 stays a known limit; WB-006 is not opened and not approved (the PM decides later, no reply needed now).
