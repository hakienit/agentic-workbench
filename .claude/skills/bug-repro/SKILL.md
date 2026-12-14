---
name: bug-repro
description: >
  Reproduces a Workbench bug with the smallest automated test that fails because of it, and names the owner of the faulty code (WB-NNN/type:bug).
  Use when the QA engineer runs the Reproduce phase of the bugfix workflow.
---

Purpose: a failing test that proves the bug, plus the owner who must fix it. Product code stays untouched.

1. Read the bug as the EM gave it (the ticket text in the tracker, plus any dossier in `docs/specs/<ID>.md`);
   restate the bug as given, when, expected, actual.
2. Choose the lowest level that shows it:
   - Rust unit/integration test: `cargo test --package <crate> -- --nocapture` next to the code in `crates/*/src/` or `crates/*/tests/`.
   - Server route or permission rule: test route in `crates/wb-server/tests/` (every route in `docs/p0/02 §6.2` must have a rule in `08 §2`).
   - Domain logic or state machine: `crates/wb-domain/tests/` for decision functions; orchestrator in `crates/wb-workflow/tests/`.
   - Daemon or worker process: `crates/wb-daemon/tests/` or `crates/wb-worker/tests/` (integration test with compose stack).
   - Page or component UI: Playwright in `apps/web/e2e/` (chưa có: M1); helpers connect to `wb-server` on port 4396.
3. Assert the correct behaviour so the test fails on the bug, not on setup. Own data, no sleeps, wait on observable conditions. Name it after the bug: `WB-013: lease expires after three heartbeats`.
4. Run only that test and read the failure: `cargo test --package crate_name -- --nocapture`, `cargo test --test route_name`, or `cd apps/web && npm test <spec>`. The failure must be the bug's symptom. If timing is involved, run it twice. Check fence sequence in event stream.
5. Trace the cause to file:line. Name the owner from `.claude/README.md`: `crates/wb-server` and `crates/wb-{domain,proto,store,workflow}` is `backend-engineer`; `apps/web/` and `packages/ui/` is `frontend-engineer`; `Dockerfile`, `.github/workflows/`, `compose.yaml` is `devops-engineer`; `crates/wb-daemon` or `crates/wb-worker` is `backend-engineer`.
6. Report the REPRO fields of `.claude/workflows/bugfix.js`:
   - `reproduced`: true only if the test fails now because of the bug
   - `test`: file and test name that fails
   - `owner`: `backend-engineer`, `frontend-engineer` or `devops-engineer`
   - `analysis`: root cause with file:line, check every caller per `docs/p0/02 §4`, and other callers affected, as far as known

Checklist
- [ ] Test fails now, for the stated reason, and would pass with the fix.
- [ ] Smallest test; no unrelated assertions.
- [ ] Failure output seen and quoted (first assertion line).
- [ ] No product file edited; owner named.

Pitfalls
- Cannot reproduce: return `reproduced: false` with what you tried; never leave a passing test as proof.
- A failure from a typo, missing fixture, port clash, or timeout is not a repro; read the message. Timing-sensitive bugs need mục 10 §7.1 config (short heartbeat, lease, backoff).
- The fix must keep the test unchanged, so test public behaviour, not current internals. Single-writer tables (mục 02 §4): only one module writes each table; check that the fix touches the owner, not a caller.
- Fence test: check `fence` increments in event stream (mục 05 §8) and `ackedSeq` matches replay (06 §9). Secret leaks (CI-10): never print credential in test, check grep-scan after `cargo test --workspace` (mục 10 §7.6).
