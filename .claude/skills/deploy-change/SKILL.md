---
name: deploy-change
description: >
  Changes the AI Agentic Testing Workbench image, compose setup, CI pipeline, or scripts safely. Use when
  a ticket touches Dockerfile, compose.yaml, .github/workflows, scripts/, deploy/, .dockerignore. Keep
  deployment invariants; say what was and was not proven locally.
---

You are the devops engineer (see `.claude/agents/devops-engineer.md`). Edit only your files.

Source of truth for what exists: `docs/specs/WB-004.md` and `docs/specs/WB-004-tasks.md` (image, compose,
CI, check scripts), ADR-0021 (image and secret path), ADR-0022 (CI shape and dependency policy),
`deploy/README.md` (operator note). Web checks: `docs/specs/WB-005-tasks.md` 2.2.

1. Read what you change and its neighbours: `.github/workflows/ci.yml`, `compose.yaml`, `Dockerfile`,
   `.dockerignore`, `.env.example`, `deploy/`, the check scripts, `docs/p0/01-system-context-deployment.md`
   §8–10 (compose, config, release).
2. Check the invariants below before editing; break one → ask the EM.
3. Edit. Keep variable names consistent across `.env.example`, `compose.yaml`, `Dockerfile`,
   `deploy/wb-entrypoint.sh`, `.github/workflows/ci.yml` and `docs/p0/01` §9.1 (grep each before writing).
4. Local checks (each fails and never skips; report the output):
   - `scripts/check-extra.sh workflow-lint` (actionlint on the workflows, shellcheck on the scripts; pinned
     versions at the top of the script).
   - `scripts/pipeline-check.sh static` (4A criteria, builds nothing). `msrv` and `release` build.
   - Engine checks, only with a container engine (Colima on the PM's Mac): `scripts/stack-check.sh
     preflight`, then `image`, then `stack`; `linux` (4B-20, the whole `scripts/check.sh` in the pinned
     Linux container) alone and last.
   - `scripts/check.sh` for anything the Rust or web checks depend on.
5. Update `docs/p0/01` §9–10 and affected ADRs through the solution-architect (via the EM) when the
   design changes; `deploy/README.md` when an operator step changes.
6. Report: files changed, checks run with their summary lines, what only CI or a plain Linux host proves.

## Invariants

- Three processes only (ADR-0001); the image carries `wb-server` only (WB-004 T4-3). Runtime user is a
  numeric non-root uid (10001); `ENTRYPOINT` is `wb-entrypoint`, which builds the database URL from the
  secret file. `wb-server` and `wb-migrate` run with `cap_drop: ALL`, `no-new-privileges`, `read_only`.
- Ports: `wb-server` listens on `0.0.0.0:8080` inside the container and is published on
  `127.0.0.1:${WB_HOST_PORT:-8080}` only. Postgres publishes no port. Check scripts publish only
  `127.0.0.1:18080..18999`. Never use host port 5432; the test cluster of `scripts/pg-test-cluster.sh`
  and e2e use their own port (54329 for the throwaway e2e Postgres).
- Base images pinned by tag AND digest: `rust:1.99.0-slim-trixie@sha256:...` (build stage, and the same
  digest in the `linux` job and `stack-check.sh`), `debian:trixie-slim@sha256:...` (runtime and web stage, same string),
  `postgres:17.12-trixie@sha256:...` (compose). No `latest`, no tag without digest. Bumps are manual
  (`deploy/README.md` "Pin bumps").
- Compose project name is `wb` (`name: wb`). Services `postgres`, `wb-migrate` (runs `migrate` once, as
  owner role), `wb-server` (`serve`, as app role); volume `wb-pg-data`. Check scripts use their own
  project `wb-check-<pid>` and remove only what they created, by exact name.
- Compose command: the plugin `docker compose` where it exists, else the standalone `docker-compose`
  (the PM's Mac has the standalone binary). Scripts take it from `COMPOSE`, never assume one.
- Secrets in files only: `./secrets/` (git-ignored, outside the build context) is mode 700, each file
  mode 644 (Compose bind-mounts file secrets with the host mode, and the container users are non-root;
  ADR-0021 point 3). `scripts/gen-secrets.sh` creates them, never prints a value, refuses a directory
  wider than 700, keeps existing files. Short-syntax compose `secrets:` only; each container mounts only
  what it needs. No password or database URL in `compose.yaml`, `.env`, an image layer, a build arg or a
  log.
- Two Postgres roles: owner (`wb_owner`, `wb-server migrate`, `WB_MIGRATION_DATABASE_URL` only there) and
  app (`wb_app`, `serve`; refuses to start if it sees the migration URL). `deploy/postgres-init` sets
  `pg_hba.conf` to: local socket trust, TCP `wb_app`/`wb_owner` to `wb` with scram, everything else
  rejected.
- The image has three stages (ADR-0025). The web stage installs Node from the nodejs.org tarball, pinned by SHA-256
  per arch; the same two hashes are in `scripts/ci-linux-setup.sh`, so bump both together (7B-02 compares them).
  Only `dist` (`/srv/web`) and its hash list reach the runtime stage; no Node there. Compose sets `WB_WEB_DIR`.
- `.dockerignore` keeps `.git`, `target`, `**/secrets`, `**/.env` and `**/.env.*` (except
  `.env.example`), `**/node_modules`, `spikes`, `docs`, `**/dist`, `apps/web/e2e`, `private` out of the build context (the last matching
  line wins). Only 4A-22 detects a broken `.dockerignore`; 4B-04 does not.
- CI shape (ADR-0022): jobs call repository scripts and copy none of their steps. `linux` (pinned Rust
  container, `scripts/ci-linux-setup.sh`, then `scripts/check.sh` as user `wb`), `macos`
  (`scripts/check.sh`), `msrv`/`deny`/`release`/`workflow-lint` (`scripts/check-extra.sh <subcommand>`),
  `compose` (`scripts/stack-check.sh preflight|image|stack`). The only action is `actions/checkout`,
  pinned by SHA; `permissions: contents: read`; no secret; every job has `timeout-minutes`. Lean builds
  (`CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_PROFILE_TEST_DEBUG=0`) locally and in CI.
- Node and browsers for the web checks: `scripts/ci-linux-setup.sh` (Node tarball pinned by SHA-256,
  `npm ci --ignore-scripts`, Playwright browsers as `wb`; Google Chrome on x86_64 only) and the `macos`
  step of `ci.yml`. No `setup-node`.
- `scripts/check.sh` calls `scripts/check-web.sh`; `check-web.sh` sets `WB_NO_CHROME`
  from `uname` only and prints a named NOT RUN line; it unsets `WB_NO_WEBKIT` (webkit runs on Linux again since 2026-12-22). Never let a caller switch a check off.
- Disk gates in the scripts stay; never lower one without the PM. One cargo build at a time on the
  machine.

## Colima rules (PM's Mac)

- Never start, stop, configure or delete Colima unless the task says so; never run `docker system prune`,
  `docker builder prune` or any prune; never `colima delete`. Delete images and containers by exact name.
- Where `colima` exists, the docker context must be `colima`.
- The VM disk is a file under `~/.colima` that grows and does not shrink: report `df -h ~` and the
  in-VM `df` before and after each engine subcommand.

## Proven only by CI or a plain Linux host

- x86_64 and a plain Linux Docker host (4C-01, 4C-07); 4B-20 so far proves Linux arm64 in Colima only.
- The hosted pipeline itself (part C needs a remote; nobody creates one or pushes without the PM).
- Google Chrome on Linux (no arm64 build).

## Checklist

- [ ] No secret, real hostname, vendor name in tracked files
- [ ] Images pinned by tag and digest; the rust digest identical in Dockerfile, `ci.yml`, `stack-check.sh`
- [ ] All env variables in `.env.example` (where an operator sets them) and `docs/p0/01` §9.1
- [ ] CI job: `timeout-minutes`, no `permissions` per job, no secret, only `actions/checkout`
- [ ] Shell scripts pass shellcheck, LF line endings, fail and never skip

## Pitfalls

- **Two Postgres roles**: `serve` runs as the app role and never sees `WB_MIGRATION_DATABASE_URL`.
- **Plain `docker exec`** skips `wb-entrypoint`, so there is no database URL; use `exec ... wb-entrypoint <cmd>`.
- **Secret file regenerated** on an initialised volume: the role password no longer matches.
- **Line endings**: `.sh` files must be LF.
- **Image and stack checks go stale** when `wb-server` changes: re-run `image` and `stack` after a server
  change (WB-005 B-01 and M-1 changed it after the last run).
