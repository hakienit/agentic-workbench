# Team Files Guide: AI Agentic Testing Workbench

This repository is a **new Rust platform** (started 2026-12-14). Team files define roles, ownership, quality gates, and what is not yet implemented. The P0 architecture is in `docs/p0/`.

**Key references:**
- Repo layout and decisions: `docs/adr/0001`, `docs/adr/0006`
- Component and module boundaries: `docs/p0/02-component-module-boundary.md`
- Security and sandbox: `docs/p0/08-security-sandbox.md`
- Implementation plan and gates: `docs/p0/10-implementation-plan-acceptance-tests.md`

## Role Ownership and Paths

| Role | Owned paths | Responsibility | Quality gates (CI checks in `docs/p0/10 §6`) |
|---|---|---|---|
| **product-analyst** | `docs/specs/<ID>.md` (new specs only, outside repo) | Turn PM request into spec; user stories, AC in Given/When/Then | — (owns spec before code) |
| **solution-architect** | `docs/adr/NNNN-*.md`, `docs/p0/` changes | Design decisions with lasting consequences; task split by owner | —; architects choose when to write ADRs (new decisions only, not bugs) |
| **backend-engineer** | `crates/` (all subdirs); `proto/` (message definitions) | Rust backend: control plane (wb-server), daemon (wb-daemon), worker (wb-worker), libraries (wb-domain, wb-proto, wb-store, wb-workflow) | CI-01 (crate dependencies), CI-02 (module visibility), CI-03 (single writer), CI-07 (lint of orchestrator), CI-12 (cargo fmt, clippy, Rust tests) |
| **frontend-engineer** | `apps/web/src/`, `packages/ui/src/` | React UI; uses design system in `packages/ui` (adapted once from earlier product, maintained in-repo) | CI-04 (OpenAPI/TS drift), CI-12 (JS lint, tests) |
| **devops-engineer** | `Dockerfile` (chưa có), `compose.yaml` (chưa có: M1), `.github/workflows/` (chưa có: M1), `deploy/` (chưa có: sẽ thay thế prior art), `scripts/` (check.sh, pg-test-cluster.sh: WB-001), `rust-toolchain.toml`, `adapters/` (not-Rust agents, chưa có: P1) | Container image, CI, deploy to self-hosted, local compose for development | CI-05 (proto lint via buf; chưa xác minh), CI-06 (migration), CI-11 (failpoints off in release), CI-12 (sh lint) |
| **qa-engineer** | Test files only: `crates/*/tests/**` and `crates/wb-acceptance/**` (Rust; WB-001 OQ-10), `**/*.test.ts` (TS), `apps/web/e2e/` (Playwright) | Acceptance tests, gates (cargo test, unit, e2e), bug reproduction | CI-13 (AT-01..17 on Linux process and container), CI-14 (macOS if SP-01 passes, live claude), CI-09 (contract tests for adapter) |
| **security-reviewer** | Read-only review (never edits) | Threat model, authentication, isolation, secrets, input validation, spawn rules; audit checklist per ADR-0010, 0014..0018 | Signing-off on §12 of `docs/p0/08-security-sandbox.md` before each milestone; security checks per WS-07 |
| **code-reviewer** | Read-only review (never edits) | Correctness, races, simplicity, test coverage, consistency | — (reads diff before merge) |
| **tech-researcher** | Research only, no code or commands | Outside facts: official docs, standards, library changelogs, published skills | — (EM decides what to adopt) |

## Ticket Convention

**WB-NNN** (Workbench tickets) → `docs/specs/WB-NNN.md`. Approved by the PM on 2026-12-14. No external tracker: each ticket is its spec file, committed in the repo; status is read from the file and git (skill `status`).

## "Not Yet Implemented" Markers

Paths and tools referenced but not yet existing; noted as `chưa có: tạo ở Mx` (create at milestone Mx).

| Item | Exists? | Create at | Notes |
|---|---|---|---|
| `docs/specs/` folder | Yes | WB-001 | Specs are committed in the repo (PM approved 2026-12-15 via WB-001) |
| Cargo workspace (`Cargo.toml`, crates) | Yes (WB-001, 2026-12-15) | M0 | ADR-0006: three product binaries (wb-server, wb-daemon, wb-worker) + `wb-fake-agent` + four shared libs + `wb-acceptance` in `crates/` |
| `.proto` files (`proto/workbench/node/v1/`) | Yes (WB-001, 2026-12-15) | M0 (G1) | gRPC and IPC messages; descriptor tests for CI-05 (WB-001 OQ-8; `buf` re-evaluated at M1) |
| Postgres migrations (`0001.sql`, ...) | Yes (WB-001, 2026-12-15) | M0 (G1) | `wb-server migrate` command; mutable by owner role only (CI-06) |
| `compose.yaml`, `.env.example` | No | M1 | Local dev: control plane, Postgres, test node; deploy/ replaces prior art |
| `.github/workflows/` (CI pipeline) | No | M1 | cargo test, clippy, fmt; proto lint; Postgres migrate; e2e (Playwright, agent-giả); on Linux and macOS |
| `Dockerfile`, `deploy/`, `entrypoint.sh` | No | M1 | Rust binaries (3 instead of 2). No vendor-specific paths. |
| Migration tool (sqlx, refinery, ...?) | Yes (runner WB-001; command WB-003 part A, 2026-12-15) | M1 | Built: runner in `crates/wb-store/src/migrate.rs` on `tokio-postgres` under a session advisory lock (WB-001); `wb-server migrate` wired in `crates/wb-server/src/main.rs` by WB-003 part A (3A-04; owner role through `WB_MIGRATION_DATABASE_URL`). Earlier note: docs say `wb-server migrate` command. Tool choice (WB-001 OQ-6, PM approved 2026-12-15): minimal runner in `wb-store` on `tokio-postgres`; the `wb-server migrate` command is wired at M1. Not sqlx (Rust compile-time check too strict for schema evolution). Consider just SQL files + Postgres advisory lock. |
| Licence check (`cargo deny` or other) | No | M1? | Docs don't name one. If needed: `cargo deny`, `cargo-license`, or scan in CI. **EM decides if needed.** |
| buf CLI for proto lint (CI-05) | No | M1 (re-evaluate; M0 uses descriptor tests) | Research says **Chưa xác minh**; spike may choose tool. Fallback: descriptor diff test (mục 06 §9, CI-05). |
| Agent giả (`wb-fake-agent` crate) | No | M3 | Test double for adapter contract tests (AC-06, AC-07, AC-08) |
| `wb-acceptance` test harness | Yes (WB-003, 2026-12-15) | M1 | Native harness in `crates/wb-acceptance/tests/support/` (start, restart and stop `wb-server`, HTTP client, per-test log directory, secret seed scan for CI-10); failpoints as the `wb-server` cargo feature `failpoints`; server restart and Postgres stopped on a second test cluster (FJ-3, FJ-4; WB-003-tasks 3.1 item 10). Not yet: compose backend of the harness (WB-004), kịch bản tham chiếu tests and the other failure injections (mục 10 §7, later milestones) |
| Playwright e2e setup | No | M1 | For AT-01..17; ADR-0006 point 5 says JS tooling not chosen yet, so no npm/yarn/Playwright as fact—verify when M1 task written |
| apps/desktop (Tauri) | No | After DoD | ADR-0012, spike SP-07; not in P0 delivery (ĐX-62) |
| `adapters/` (non-Rust agents) | No | P1 | P0 ships only `wb-worker::adapter` for `claude-code` and spike for `acp`; LangGraph etc. go here later |
| Credential relay (ADR-0016 §6) | No | M5–M6 | Feature flag `WB_API_KEY_RELAY_VERIFIED` (default false); on hold pending SP-02 results |
| Audit hash chain (ADR-0010, ĐX-62) | No | After DoD | Per-hour export of hash chain head; `WB_AUDIT_KEY_FILE` (outer DB). The interim unkeyed chain of ADR-0020 (`chain_seq`, `prev_hash`, `hash`) exists since WB-003 part A, in `crates/wb-store/src/audit.rs`; it is not the keyed HMAC chain |

## Gate Names and Contracts (Frozen at Milestones)

Different from old "Gate 1/2" approval gates. These are contract freezes:

| Gate | When | Contracts frozen | Notes |
|---|---|---|---|
| **G1** | End M0 | C1–C6: proto, domain types, policy snapshot schema, event schema, OpenAPI routes, migration 0001 | descriptor tests (`buf` at M1), drift checks enable; changes after G1 need owner review |
| **G2** | After spike SP-05 (acp adapter) | C7: `AgentFrameworkAdapter` trait | Adapter abstraction verified; `acp` adapter passed contract test |
| **G3** | After spike SP-06 (Temporal) | C8: `WorkflowBackend` trait | Orchestration backend trait verified; Temporal would pass tests without code change |

## PM Approvals and "ĐX" Decisions

P0 baseline approved 2026-12-14. See `docs/p0/00-gaps.md` for full list. When spike results change a decision, EM reopens that ticket.

## CI Checks (Turned On at Milestones)

From `docs/p0/10-implementation-plan-acceptance-tests.md` §6:

- **CI-01** (crate dependency matrix): M0 (WB-001)
- **CI-02** (intra-crate modules): M1, live in `scripts/check.sh` (WB-003 part C)
- **CI-03** (single writer of tables): M1, live in `scripts/check.sh` (WB-003 part C; known limits in `docs/p0/08` §16)
- **CI-04** (OpenAPI/TS sync): M0 OpenAPI half (WB-001); TS half moves to WB-005 (`apps/web`)
- **CI-05** (proto lint): M0, descriptor-based Rust tests (WB-001 OQ-8)
- **CI-06** (migration): M0 for (a), (b), (f), (g); (c) and (e) live since WB-003; (d) later (needs a second release); two Postgres roles (owner for migrate, app for server)
- **CI-07** (orchestrator lint): M1, live in `scripts/check.sh` (WB-003 part C, `crates/wb-workflow/clippy.toml`)
- **CI-08** (route auth rules): M1, live in `scripts/check.sh` (WB-003 part B)
- **CI-09** (adapter contract test): M3
- **CI-10** (no secret seeds): M1, live in `scripts/check.sh` (WB-003)
- **CI-11** (failpoints off in release): M1, live in `scripts/check.sh` (WB-003 part C)
- **CI-12** (cargo fmt, clippy; JS lint moves to WB-005): M1 (Rust half live in `scripts/check.sh`)
- **CI-13** (AT-01..17, Linux): M6
- **CI-14** (macOS, live claude): M6
- **CI-15** (Mermaid diagrams): M1 (not built; WB-005)

All "live" checks run only locally through `scripts/check.sh`; no hosted pipeline exists yet (`.github/workflows/`, WB-004).

## Workflow Scripts

Three workflow scripts in `.claude/workflows/`:
- **feature.js**: Build an approved spec ticket (WB-NNN, plan → build → verify → fix). Gates: `cargo fmt`, `cargo clippy`, `cargo test`, plus Playwright e2e (chưa có: M1). Security review per docs/p0/08 §2 and ADR-0015..0018.
- **bugfix.js**: Reproduce bug (WB-NNN), fix, verify. Same gates.
- **review.js**: Security + correctness + coverage review in parallel, verifying each finding with skeptic.

**Status**: Adapted to Workbench; use WB-NNN ticket IDs, `docs/specs/<ID>.md` paths. Gates marked `chưa có: Mx` where tools not yet chosen. Workflow runner syntax (top-level `return`, `await`) is valid; `node --check` is not applicable.

## Di sản Test Bench đã loại bỏ

The frozen TypeScript product ("Test Bench") served as source of ideas, tested building blocks, and design system (`packages/ui`). The following test-bench-specific infrastructure is not in this new Rust platform and was not migrated:

- Tracker and CI: linear-sync, `private/specs`, Azure deployment pipeline.
- Database: SQLite migrations, `db.ts` schema; replaced by Postgres with `wb-server migrate` command.
- Frontend: pnpm tooling and package structure; npm is chosen at M1 (ADR-0006 point 5).
- Composed deploy: Azure VMs, Caddy config; local compose replaces dev/stage/prod structure.

Shared design system (`packages/ui`, React Aria Components, Tailwind, Lucide, Inter) is maintained in-repo and tracked in ADR-0006 for provenance.

---

**Last updated**: 2026-12-16 (WB-003 accepted: migration tool, harness, M1 CI checks in `scripts/check.sh`). See `CLAUDE.md` for PM/EM structure and rules.
