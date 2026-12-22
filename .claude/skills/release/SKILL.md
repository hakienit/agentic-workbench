---
name: release
description: >
  Packages and runs a Workbench release (compose stack with Postgres, wb-migrate and wb-server): pre-flight checks,
  local compose, smoke checks and rollback. Remote deploy, staging and production do not exist yet (chưa có).
  Use when releasing, rolling back or hot-fixing. Anything touching production needs the PM's go-ahead first.
---

Used by devops-engineer and EM. Release checklist: `docs/p0/01` §10. What exists: `docs/specs/WB-004.md`,
`docs/specs/WB-004-tasks.md`, ADR-0021, ADR-0022, `deploy/README.md` (operator note; it wins for operator steps).

**Status (2026-12-17):** M1 has the image (`Dockerfile`, `wb-server` only), `compose.yaml`, `.env.example`,
`deploy/` and the CI workflow `.github/workflows/ci.yml` (written and proven locally; part C, the hosted run,
waits for a remote the PM has not created). Chưa có: a registry, image push, release tags, staging, production,
a deploy job, backup and restore procedure, test node in compose (`wb-daemon`/`wb-worker`, later milestone).
The image holds the web build in `/srv/web` and `compose.yaml` sets `WB_WEB_DIR` (ADR-0025). Never invent those steps; say chưa có.

1. **Pre-flight.** Work accepted by the PM and committed. Local gates green and reported with their summary
   lines: `scripts/check.sh` (Rust and web), `scripts/check-extra.sh deny|msrv|release|workflow-lint`,
   `scripts/pipeline-check.sh static`, and with an engine `scripts/stack-check.sh preflight`, `image`,
   `stack`, then `linux` alone and last. A NOT RUN line is not a pass; say which engine or project did not run.
2. **Local stack** (`deploy/README.md` "Start"): `scripts/gen-secrets.sh` (creates `./secrets/`, mode 700,
   files 644, prints nothing); `cp .env.example .env`, set `WB_PUBLIC_URL` and `WB_HOST_PORT` to the same
   port (default 8080); `<COMPOSE> up -d --build`, where `<COMPOSE>` is `docker compose` or the standalone
   `docker-compose` (the PM's Mac has the standalone one). Project name `wb`. Services: `postgres`
   (`postgres:17.12-trixie` pinned by digest, no published port), `wb-migrate` (`migrate` once as owner
   role, then exits), `wb-server` (`serve` as app role, published on `127.0.0.1:<WB_HOST_PORT>` only).
3. **First administrator:** `<COMPOSE> exec -T wb-server wb-entrypoint admin create --email <email>
   --display-name <name> < <password file>`. Plain `docker exec` skips the entrypoint and has no database URL.
4. **Health and smoke** (automated part is `scripts/stack-check.sh stack`): the compose health check reads
   `GET /readyz` with an accepted `Host`; `GET /healthz` is 200 without a session; `POST /api/v1/auth/login`
   answers 401 or 200; `GET /api/v1/openapi.json` answers. Logs: `<COMPOSE> logs -f wb-server` (JSON; no
   secret may appear). UI smoke only once the image serves the web build (chưa có).
5. **Hosted mode:** `WB_PUBLIC_URL=https://...` and an edge proxy you run in front of
   `127.0.0.1:<port>`; the proxy terminates TLS and adds HSTS (`docs/p0/08` §11). Not part of compose.
6. **Rollback:** keep the previous image tag and its digest. Migrations are forward-only (CI-06): a rollback
   across a migration needs a Postgres dump taken before it. No tested backup or restore procedure exists at
   M1; say so to the PM before any rollback that crosses a migration.
7. **Hotfix:** `bugfix` workflow (failing test, fix, verify), PM acceptance, then steps 1–4 again. No manual
   edits on a running machine.

## Checklist

- [ ] PM accepted the work; commit names the ticket
- [ ] Local gates green with summary lines; NOT RUN lines listed as not run
- [ ] Images pinned by tag and digest; nothing `latest`
- [ ] `secrets/` is 700, files 644, nothing secret in `.env`, compose files or logs
- [ ] Health check passes; `GET /healthz` 200 on `127.0.0.1:<WB_HOST_PORT>`
- [ ] Previous image tag and digest written down; Postgres dump taken before a migration

## Pitfalls

- **Never push, create a remote, publish an image or deploy anywhere without the PM's explicit approval.**
- **Colima on the Mac:** never prune, never `colima delete`; the VM disk grows and does not shrink; keep the
  disk gates.
- **Secret regenerated** on an initialised volume: the role password no longer matches.
- **`down -v`** destroys the `wb-pg-data` volume: operator action only, after a dump, for project `wb` only.
- **Browsers on plain HTTP:** the session cookie has `Secure` over `https://` always, and never over `http://`
  loopback, where some browsers would drop it (WB-003 D-3; proxy rules in `deploy/README.md`).
- **Only rootful engines are tested** (Colima, Docker on Linux); rootless Docker, Podman, SELinux hosts are not.
