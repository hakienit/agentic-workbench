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
| **frontend-engineer** | `apps/web/src/`, `packages/ui/` (incl. `PROVENANCE.md`), `apps/web/index.html`, `apps/web/public/`, `apps/web/vite.config.ts`; and, as WB-005 task F-01, every JS manifest and config: root and workspace `package.json`, `package-lock.json`, `.nvmrc`, `.npmrc`, `tsconfig*.json`, `eslint.config.js`, `vitest.config.ts`, `.prettierrc.json` | React UI; design system in `packages/ui` written new in this repo (not copied, WB-005 PM-15 (b)); skill `ui-screen` | CI-04 (OpenAPI/TS drift), CI-12 (JS lint, typecheck, unit tests) |
| **devops-engineer** | `Dockerfile`, `.dockerignore`, `compose.yaml`, `.env.example`, `deploy/`, `deny.toml`, `.github/workflows/`, `scripts/` (incl. the wiring of `check.sh` and `check-web.sh`, `scripts/web/*.mjs`, `scripts/web/licence-policy.json` whose approved entries the EM writes), `rust-toolchain.toml`, `adapters/` (not-Rust agents, chưa có: P1) | Container image, CI, local compose, check scripts; skills `deploy-change`, `release` | CI-05 (proto descriptor tests), CI-06 (migration), CI-11 (failpoints off in release), CI-12 (sh lint), CI-15 (Mermaid), licence check |
| **qa-engineer** | Test files only: `crates/*/tests/**` and `crates/wb-acceptance/**` (Rust; WB-001 OQ-10; WB-005 adds `crates/wb-acceptance/tests/w_*.rs` and their fixtures), `apps/web/e2e/**` (Playwright specs, `support/`, `playwright.config.ts`, global setup and teardown), `scripts/web/tests/**`; unit `*.test.ts` next to new code belongs to the engineer who writes the code | Acceptance tests, gates (cargo test, unit, e2e), bug reproduction | CI-13 (AT-01..17 on Linux process and container), CI-14 (macOS if SP-01 passes, live claude), CI-09 (contract tests for adapter) |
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
| `compose.yaml`, `.env.example` | Yes (WB-004, part A accepted 2026-12-16) | M1 | Project `wb`: `postgres` (`postgres:17.12-trixie` by digest, no published port), `wb-migrate`, `wb-server` on `127.0.0.1:${WB_HOST_PORT:-8080}`; secrets in `./secrets/` (700, files 644). The image holds the web build in `/srv/web` and compose sets `WB_WEB_DIR` (WB-007 part B, ADR-0025). Not yet: test node in compose |
| `.github/workflows/ci.yml` (CI pipeline) | Yes (WB-004, ADR-0022; hosted part C accepted 2026-12-22) | M1 | Jobs `linux`, `macos` (`scripts/check.sh`), `msrv`, `deny`, `release`, `workflow-lint` (`scripts/check-extra.sh`), `compose` (`scripts/stack-check.sh`). Runs on the private repository: push to `main`, pull requests, weekly |
| `Dockerfile`, `deploy/` (`wb-entrypoint.sh`, `postgres-init/`, `README.md`) | Yes (WB-004) | M1 | Image carries `wb-server` only, uid 10001, base images by digest (ADR-0021) |
| Check scripts beyond `check.sh` | Yes (WB-004, WB-005) | M1 | `scripts/check-extra.sh`, `pipeline-check.sh` (4A), `stack-check.sh` (4B, needs an engine; Colima on the Mac), `ci-linux-setup.sh`, `gen-secrets.sh`, `check-web.sh` and `scripts/web/*.mjs` (called by `check.sh`) |
| Migration tool (sqlx, refinery, ...?) | Yes (runner WB-001; command WB-003 part A, 2026-12-15) | M1 | Built: runner in `crates/wb-store/src/migrate.rs` on `tokio-postgres` under a session advisory lock (WB-001); `wb-server migrate` wired in `crates/wb-server/src/main.rs` by WB-003 part A (3A-04; owner role through `WB_MIGRATION_DATABASE_URL`). Earlier note: docs say `wb-server migrate` command. Tool choice (WB-001 OQ-6, PM approved 2026-12-15): minimal runner in `wb-store` on `tokio-postgres`; the `wb-server migrate` command is wired at M1. Not sqlx (Rust compile-time check too strict for schema evolution). Consider just SQL files + Postgres advisory lock. |
| Licence check | Yes (WB-004 Cargo, WB-005 npm) | M1 | Cargo: `cargo deny` with `deny.toml` (`scripts/check-extra.sh deny`). npm: `scripts/web/check-licences.mjs` on `package-lock.json` with `scripts/web/licence-policy.json`; every exception goes to the PM one by one |
| buf CLI for proto lint (CI-05) | Not a gate | M1 (re-evaluate) | `buf` was allowed as a user-level install for WB-004 (PM-9 (a)); the CI-05 gate stays the descriptor tests (WB-001 OQ-8, mục 06 §9) |
| Agent giả (`wb-fake-agent` crate) | No | M3 | Test double for adapter contract tests (AC-06, AC-07, AC-08) |
| `wb-acceptance` test harness | Yes (WB-003, 2026-12-15) | M1 | Native harness in `crates/wb-acceptance/tests/support/` (start, restart and stop `wb-server`, HTTP client, per-test log directory, secret seed scan for CI-10); failpoints as the `wb-server` cargo feature `failpoints`; server restart and Postgres stopped on a second test cluster (FJ-3, FJ-4; WB-003-tasks 3.1 item 10). No compose backend (WB-004 T4-4 (a)). Not yet: kịch bản tham chiếu tests and the other failure injections (mục 10 §7, later milestones) |
| JS toolchain and web app | Yes (WB-005, part A accepted 2026-12-17, conditional on the final review) | M1 | ADR-0023: npm workspaces (`apps/web`, `packages/ui`), Node 26.15.0 (`.nvmrc`), Vite 8, TypeScript 5.9.3, `openapi-typescript` + `openapi-fetch`, TanStack Query, React Router, Vitest. Served by `wb-server` from `WB_WEB_DIR` (ADR-0024) |
| Playwright e2e setup | Yes (WB-005) | M1 | `apps/web/e2e/` (Playwright 1.64.0): chromium for all, `@engines` on firefox and webkit, `@chrome` on the installed Chrome; chrome NOT RUN on Linux arm64 (webkit runs on Linux again since 2026-12-22, WB-003 D-3). AT-01..17 are later milestones |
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
- **CI-04** (OpenAPI/TS sync): M0 OpenAPI half (WB-001); TS half live in `scripts/check-web.sh` (WB-005, `scripts/web/check-api-types.mjs`)
- **CI-05** (proto lint): M0, descriptor-based Rust tests (WB-001 OQ-8)
- **CI-06** (migration): M0 for (a), (b), (f), (g); (c) and (e) live since WB-003; (d) later (needs a second release); two Postgres roles (owner for migrate, app for server)
- **CI-07** (orchestrator lint): M1, live in `scripts/check.sh` (WB-003 part C, `crates/wb-workflow/clippy.toml`)
- **CI-08** (route auth rules): M1, live in `scripts/check.sh` (WB-003 part B)
- **CI-09** (adapter contract test): M3
- **CI-10** (no secret seeds): M1, live in `scripts/check.sh` (WB-003)
- **CI-11** (failpoints off in release): M1, live in `scripts/check.sh` (WB-003 part C)
- **CI-12** (cargo fmt, clippy; JS lint, typecheck, unit tests): M1, Rust half in `scripts/check.sh`, JS half in `scripts/check-web.sh` (WB-005)
- **CI-13** (AT-01..17, Linux): M6
- **CI-14** (macOS, live claude): M6
- **CI-15** (Mermaid diagrams): M1, live in `scripts/check-web.sh` (WB-005, `scripts/web/check-mermaid.mjs`, parser in Playwright Chromium)

All "live" checks run through `scripts/check.sh` (which calls `scripts/check-web.sh`); `scripts/check-extra.sh`, `pipeline-check.sh` and `stack-check.sh` are separate (WB-004). `.github/workflows/ci.yml` calls the same scripts; it has never run hosted (no remote yet, WB-004 part C). Local proof on Linux is 4B-20: arm64 in Colima, not x86_64.

## Workflow Scripts

Three workflow scripts in `.claude/workflows/`:
- **feature.js**: Build an approved spec ticket (WB-NNN, plan → build → verify → fix). Gate: `scripts/check.sh` (Rust gates, CI checks, and through `scripts/check-web.sh` the web gates and Playwright e2e); deploy changes add `scripts/check-extra.sh workflow-lint` and `scripts/pipeline-check.sh static`. Security review per docs/p0/08 §2 and ADR-0015..0018.
- **bugfix.js**: Reproduce bug (WB-NNN), fix, verify. Same gates.
- **review.js**: Security + correctness + coverage review in parallel, verifying each finding with skeptic.

**Status**: Adapted to Workbench; use WB-NNN ticket IDs, `docs/specs/<ID>.md` paths. Gates marked `chưa có: Mx` where tools not yet chosen. Workflow runner syntax (top-level `return`, `await`) is valid; `node --check` is not applicable.

## Di sản Test Bench đã loại bỏ

The frozen TypeScript product ("Test Bench") served as source of ideas, tested building blocks, and design system (`packages/ui`). The following test-bench-specific infrastructure is not in this new Rust platform and was not migrated:

- Tracker and CI: linear-sync, `private/specs`, Azure deployment pipeline.
- Database: SQLite migrations, `db.ts` schema; replaced by Postgres with `wb-server migrate` command.
- Frontend: pnpm tooling and package structure; npm workspaces chosen by ADR-0023 (WB-005).
- Composed deploy: Azure VMs, Caddy config; local compose replaces dev/stage/prod structure.

Design system (`packages/ui`, React Aria Components, Tailwind v4, Lucide, Inter) was written new in this repo, not copied (WB-005 PM-15 (b); `packages/ui/PROVENANCE.md`). Only the stack and the token approach came from Test Bench, as ideas.

---

**Last updated**: 2026-12-17 (WB-004 image, compose, CI and check scripts; WB-005 web toolchain, app and e2e; acceptances recorded in `docs/p0/00-gaps.md` lần 14, conditional on the final review). See `CLAUDE.md` for PM/EM structure and rules.
