---
name: deploy-change
description: >
  Changes the AI Agentic Testing Workbench image, compose setup, CI pipeline, or scripts safely. Use when
  a ticket touches Dockerfile, docker-compose.yaml, .github/workflows, scripts/, .dockerignore. Keep
  deployment invariants; say what was and was not proven locally.
---

You are the devops engineer (see `.claude/agents/devops-engineer.md`). Edit only your files.

1. Read what you change and its neighbours: `.github/workflows/ci.yml` or new workflows, `compose.yaml`,
   `Dockerfile`, `.env.example`, `docs/p0/01-system-context-deployment.md` §9–10 (config, compose).
2. Check invariants below before editing; break one → ask EM.
3. Edit. Keep variable names consistent: `.env.example`, `compose.yaml`, `Dockerfile`, `.github/workflows/`,
   `docs/p0/01-system-context-deployment.md` §9 (grep each before writing).
4. Local checks:
   - Shell lint: `sh -n script.sh` or `shellcheck` if installed.
   - YAML parse: `python3 -c "import yaml,sys; yaml.safe_load(open(sys.argv[1]))" .github/workflows/ci.yml compose.yaml` if Python exists.
   - Compose syntax: `docker compose config` (needs Docker).
   - Build simulation: copy repo to clean temp, run Dockerfile `RUN` steps by hand (no Docker), verify binaries link.
5. Run `cargo test --workspace` and other tests changed scripts depend on.
6. Update `docs/p0/01-system-context-deployment.md` §9–10 (config, compose changes) and affected
   ADRs. Ask solution-architect via EM if design changes.
7. Report: files changed, local checks run + output, what CI/VM must verify.

## Invariants

- Control plane on loopback `127.0.0.1:4319` (HTTP) and `127.0.0.1:4320` (gRPC; chưa có: M1). TLS on
  gRPC (mTLS node ↔ control plane). HTTP on loopback only.
- Postgres on loopback `127.0.0.1:5432`. Never Internet-facing in P0.
- Secrets in files only (`--env-file`, not `-e`; compose `secrets:`). Never in image layer, build arg, or
  committed value. `.dockerignore` keeps `.env*`, `crates/`, `docs/`, `proto/` out of image (no source
  shipped).
- One image per commit (tagged by commit SHA), built once, promoted unchanged. No per-environment build.
- `/app/wb-data/` owned by UID 1000 (wb-server, control plane) with mode 700. `/var/lib/postgresql/`
  owned by UID 999 (postgres) per official image. `compose.yaml` names volumes by milestone (e.g.,
  `wb-data-m1`, `postgres-m1`).
- Compose project name fixed: `name: agentic-workbench` (so `down -v` doesn't clobber other stacks).
- Base images pinned: `rust:1.XX-bookworm` (build stage), `debian:bookworm-slim` (runtime), `postgres:15`,
  `node:24-bookworm-slim` (for adapter CLI if needed, chưa có: P1). No `latest`.
- CI: `cargo test`, `cargo fmt --check`, `cargo clippy -D warnings`, proto lint (tool **chưa có: M0**),
  migration test, build image, e2e (Playwright, **chưa có: M1**).
- Two Postgres roles: owner (for `wb-server migrate` command), app (for running server).
  `WB_MIGRATION_DATABASE_URL` only for migrate, not in server env.

## Local checks

- Shell: `sh -n`, `shellcheck`
- YAML: `python3` or `docker compose config`
- Cargo: `cargo build`, `cargo test`
- Compose: `docker compose config`, `docker compose up` (needs Docker + Postgres)

**Proven only by CI or VM:**
- Image build (layer cache, `apt-get`)
- Role separation in Postgres
- mTLS between node and control plane
- TLS certificate generation
- Compose volumes persist correctly
- Full compose stack up, health checks, service readiness

## Checklist

- [ ] No secret, real hostname, vendor name in tracked files
- [ ] `.dockerignore` excludes `.env*`, build artifacts, source code
- [ ] All env variables in `.env.example` and docs
- [ ] CI job: `if:` condition, `timeout-minutes`, no write secret
- [ ] Variables consistent across config, scripts, workflows

## Pitfalls

- **Two Postgres roles**: server process runs as app role, cannot see `WB_MIGRATION_DATABASE_URL`. `wb-server migrate` runs once at boot under owner role (advisory lock in Postgres ensures one runner).
- **Windows line endings**: `.sh` files must be LF, not CRLF (Edit/Write defaults to LF).
- **Tool choice**: `wb-server` expects a `migrate` subcommand. How migrations run (sqlx, refinery, plain SQL) **chưa có: M0 decision**. This skill assumes tool will be chosen; placeholder for now.
