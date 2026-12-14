---
name: release
description: >
  Packages and deploys a Workbench release (compose stack with wb-server, Postgres, test node): pre-flight checks, 
  local compose for development, remote deploy to self-hosted VM (chưa có: M1), smoke checks and rollback.
  Use when releasing, rolling back or hot-fixing. Anything touching production needs the PM's go-ahead first.
---

Used by devops-engineer and EM. Release checklist (mục 01 §10).

**Status (chưa có: M1):** Local `compose.yaml` defined in `docs/p0/01 §8`. Remote deploy (Dockerfile, .github/workflows/, deploy/) not yet implemented; last reference: Test Bench commit `03060ff`. This skill describes the eventual workflow once infrastructure is built.

1. **Pre-flight.** Work is accepted by PM, merged to main, and CI jobs pass: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test --workspace`, `cargo deny check`, proto lint (CI-05 tool chưa xác minh). Build artifact: Dockerfile builds image with Rust binaries (wb-server, wb-daemon, wb-worker) and Postgres init scripts. Image tagged `:commit-sha` once; semver tags reuse the same image.
2. **Local development.** Run `compose.yaml` locally: `docker compose up` starts wb-server (port 3000), Postgres (port 5432), test node (wb-daemon + wb-worker on host). Config in `.env.example`. Set `WB_INSTANCE_ID`, Postgres credentials, test node workspace. No secrets in env; use secret files or vault (mục 01 §9.1, ADR-0007).
3. **Staging (chưa có: M1).** Tag `vX.Y.Z-rc.N` on commit; CI builds and pushes image. Deploy to staging VM: pull image, `docker compose up -d`, wait for health (wb-server, Postgres, test node). PM accepts on staging, then approves production.
4. **Production (PM go-ahead, chưa có: M1).** Tag `vX.Y.Z` on same commit (no rebuild, reuse image from rc). Run `deploy-production` CI job. Same deploy flow as staging: image pull, compose up, health checks, record digest. Rollback data: keep previous `image.env` and Postgres backup (mục 01 §10).
5. **What compose does.** `docker compose up -d` starts services defined in `compose.yaml`: 
   - `wb-server` service: Rust binary, listens 0.0.0.0:3000, connects to Postgres at `postgres:5432`, reads env for secrets (mục 01 §9.1).
   - `postgres` service: image `postgres:17`, init DB from `compose/init.sql`, advisory lock for migrations (mục 02).
   - `test-node` service (chưa có: M1): `wb-daemon` and `wb-worker` on host, enroll to control plane via gRPC.
   Health check: curl `http://wb-server:3000/healthz` (expect 200 OK). Logs: `docker compose logs -f wb-server`.
6. **Smoke checks.** After deploy, run smoke tests (chưa có: M1): `GET /healthz` (200 OK, no auth), `POST /auth/login` (rate limit, then 401 or 200), UI loads, test with enrolled node. Check `GET /api/v1/openapi.json` (schema versioning). Manual checks: sign in (local account or OIDC when available), create org/workspace/project, see enrolled node online, run simple workflow with test agent. Record digest and node firmware versions.
7. **Rollback.** Keep previous `image.env` with old digest in `release.previous/`. To rollback: update `compose.yaml` or `.env` to old digest, `docker compose up -d`. If Postgres schema migration ran: restore backup before rollback (mục 01 §10, CI-06). Postgres backup strategy (chưa có: M1): `pg_dump` before migration, store in `backups/workbench_<commit>_<date>.sql.gz`.
8. **Hotfix.** `bugfix` workflow (failing test, fix, verify), merge to main, then tag `vX.Y.Z-rc.N+1` or `vX.Y.Z+1` and redeploy steps 2–6. No manual VM edits.

## Checklist

- [ ] PM approved production release; commit log and ticket say who, when, and why
- [ ] CI jobs green: cargo fmt, clippy, test, deny, proto lint (CI-05)
- [ ] Image built and tagged `:commit-sha`; same image used for staging and production
- [ ] Health check passes: `curl http://localhost:3000/healthz` returns 200
- [ ] Smoke checks pass: login, create org, enroll node, run workflow (manual or automated)
- [ ] Rollback digest (previous version) documented before deploy
- [ ] Postgres migration (if any) backed up before apply; restore tested (CI-06)
- [ ] Release notes or ticket updated with new features, fixes, known issues

## Pitfalls

- **Automated checks only:** smoke (curl /healthz, login, UI loads). Manual review (signed-in workflows, node capability) done by hand, not automated in CI. Say so; never invent steps.
- **Image tagging:** tag pattern `^v\d+\.\d+\.\d+(-rc\.\d+)?$`; production only matches without `-rc`. Hotfix: increment patch, e.g., v1.0.1 → v1.0.2.
- **Data loss:** Postgres migrations are forward-only (CI-06). Rollback with restore; reversible migrations require manual work. Never rotate `vault-passphrase` between environments.
- **Network config:** compose stack binds wb-server to `0.0.0.0:3000` (all interfaces); firewalls restrict who connects (host/VM config).
- **Secret management:** never commit secrets in `.env`; use secret files or vault. Test with fake secrets (Hashed prefix + random suffix, CLI-10).
- **Node connection:** test node must enroll before workflows run. Check daemon logs: `docker compose logs -f test-node` (or host process output if on bare metal).
- **Version mismatch:** daemon and worker must be from same commit (mục 01 §10, C-28, AP-10). CI pins both in compose image.
