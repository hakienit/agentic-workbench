---
name: task-split
description: >
  Splits an approved spec into tasks with one owner each and disjoint files, writes API contracts in full,
  and rates each task's tier and securityReview flag per .claude/workflows/feature.js.
  Use when the solution architect plans a build.
---

Purpose: every owner starts at once, on files nobody else touches, with the model that fits the risk.

## Steps

1. Read `docs/specs/<ID>.md` and the code it touches. List acceptance criteria by number.
2. Write API contracts first (the `contracts` field) so all owners start together.
3. Cut tasks by owner (see `.claude/README.md` table): `backend-engineer` (`crates/`, `proto/`),
   `frontend-engineer` (`apps/web/src/`, `packages/ui/src/`), `devops-engineer` (`Dockerfile`,
   `docker-compose.yaml`, `.github/workflows/`, `scripts/`, `.dockerignore`), `qa-engineer`
   (`crates/**/*.rs` test, `apps/web/e2e/`, `crates/wb-acceptance/`).
4. List exact files per task. One file per task. Unit tests of new code belong to the engineer who
   writes it; acceptance and e2e tests to `qa-engineer`. Docs (`docs/p0/`, `docs/adr/`) go to the
   architect or flag to EM.
5. In `instructions` list AC numbers the task covers, the behaviour, and existing code to reuse.
6. Rate `tier` per task and set `securityReview`. Name `risks` for security-reviewer.

## Contract format (one block per route)

```
POST /api/v1/projects/:id/example
Permission: project.write           (rule to add in docs/p0/08-security-sandbox.md §2 and check CI-08)
Body: { "name": string 1-120, "tags"?: string[] }
200: { "id": string, "name": string }
Errors: 400 required|too-long|taken {field}, 403 forbidden, 404 not-found
```

Every new route needs its rule in `docs/p0/08 §2` (8-layer model, CI-08 checks it). Say whether local
mode returns the same shape (usually yes, without policy checks).

## Tier (feature.js)

- `mechanical`: copy, config, rename, a test that follows a neighbour (haiku).
- `standard`: normal feature work (sonnet).
- `critical`: auth, permissions, secrets, Postgres migrations, concurrency, process spawn, isolation
  (opus). Workflow runs task owner at its highest tier.
- `securityReview: true` when any critical area, security rules, uploads, CI, deploy touched. Unsure: true.

## Checklist

- Each task: one owner from `backend-engineer | frontend-engineer | devops-engineer | qa-engineer`.
- Every AC is covered by a task and by a QA test.
- Postgres migration is a new `.sql` file, listed in backend task.
- Frontend task uses only contract fields; no field guessed.

## Pitfalls

- Two tasks on the same file (shared test, `policy.rs`, a barrel `mod.rs`): give it to one owner.
- Ordering tasks that don't depend on each other; workflow builds all in parallel.
- Contract without error codes or permission.
- Marking a Postgres data migration `standard`.
