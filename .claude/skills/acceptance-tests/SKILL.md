---
name: acceptance-tests
description: >
  Turns the acceptance criteria of docs/specs/<ID>.md into automated tests, one per criterion (AT-xx), with a coverage table,
  and runs the gates (CI-12, CI-13, CI-14). Use when the QA engineer verifies a ticket or writes tests while engineers build.
---

Purpose: show, criterion by criterion, which test proves it and whether it passes.

1. Read `docs/specs/<ID>.md` and the architect's API contracts. Number the criteria (AC1, AC2, ...). A criterion no test can prove goes back to the EM as a spec defect.
2. Pick the lowest level that proves it:
   - Integration via API and UI: `apps/web/e2e/*.spec.ts` using Playwright (chưa có: M1). Helpers in `e2e/helpers.ts` connect to `wb-server` on port 4396 (compose stack).
   - Server route or permission rule (CI-08): `crates/*/tests/` using `cargo test --test <name>` per route (verify route exists in `docs/p0/02 §6.2`, check permission rule in `08 §2`).
   - Rust unit and integration tests: `cargo test --package <crate>` or `cargo test --workspace`. Each test fails without the change.
   - Domain logic and state machine: `crates/wb-domain/tests/` for decision functions; orchestrator in `crates/wb-workflow/tests/`.
3. Design cases: boundary values (limit, limit plus one, empty), equivalence classes (one case per class), state transitions (each allowed one and one forbidden), refused paths (401 login-required, 403 forbidden, 404 not found, 409 state conflict).
4. Write tests from the API contracts while engineers build; run them when the code lands. A test must fail without the change; check that.
5. Name tests with the criterion: `AC3: external account cannot read roles` or `AT-03: heartbeat and reconnect`.
6. No `sleep`. Wait on observable conditions (`expect(locator).toBeVisible()`, `expect.poll` in Playwright; condition checks in Rust polls). Each test creates its own data with unique names and does not rely on another test's leftovers.
7. Run single files first: `cargo test --package crate_name -- --nocapture`, `cargo test --test route_name`, then `cd apps/web && npm test <spec>` (chưa có: M1). Then the gates: `cargo fmt --check && cargo clippy -D warnings && cargo test --workspace` (mục 10 §6, CI-12).
8. Report the table, then each failure with the first failing assertion and file:line.

| Criterion | Test (file: name) | Result |
| --------- | ----------------- | ------ |

Reading failures
- `cargo test --workspace` output: Rust test failures print the panic line and backtrace; `--nocapture` to see println! output. First failure is the cause.
- Playwright (`list` reporter) prints the failing step and locator; a locator timeout usually means a wrong role or label. If it passes alone and fails only in the full gate, it is load: fix the wait (below), do not rerun until green.
- Lease and timing tests (mục 7.1, C-xx): configure short heartbeat, lease, backoff per test. Failpoints (FJ-5) may need to be built in with feature `failpoints` (tắt trong bản phát hành, CI-11).
- Route permission rule test (SEC-23, CI-08): route has no rule in `docs/p0/08-security-sandbox.md §2`; owner is the backend engineer.

Checklist
- [ ] Every criterion has a test and a table row; skipped ones are marked skipped with the reason.
- [ ] Refused paths covered (401, 403, 404, 409), not only the happy path.
- [ ] No sleeps, no shared data, no product code changed.
- [ ] Gates run and their real output reported (cargo test, cargo fmt, cargo clippy).

Pitfalls
- Never edit product code to make a test pass; report the bug and its owner.
- Do not weaken an assertion to go green; a flaky test is a defect to fix or report.
- Timing tests (C-xx, FI-xx) are fragile under system load: run mục 10 §7.1 config, never hardcode sleeps, use failpoints and test timeouts from docs/p0/10 §7.1. Secret seeds in evidence must not be leaked: CI-10 grep-scans after test run.
- Fence and lease tests require precise sequence: check `fence` counter in event stream and `ackedSeq` in replay (mục 05 §8, 06 §9).
- Sandbox escape attempts (SEC-31..33): worker never accepts symlinks or hardlinks in evidence; daemon enforces with `openat2` RESOLVE_NO_SYMLINKS. No `setuid`, no fork bomb, no `ptrace` of daemon allowed.
