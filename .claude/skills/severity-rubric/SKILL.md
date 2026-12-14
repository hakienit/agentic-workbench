---
name: severity-rubric
description: >
  Defines critical, high, medium and low for findings in the AI Agentic Testing Workbench (Rust platform),
  with examples from this product, and the finding format. Use when qa-engineer, security-reviewer or
  code-reviewer report a finding.
---

Purpose: one scale for all reviewers, so the workflow blocks on the right findings.

## Rule

`critical` and `high` block a ticket (`.claude/workflows/feature.js`): the owner fixes them in two rounds at most, then EM decides. `medium` and `low` are reported, never block.

## Scale

- **critical**: data, secrets, or access control is broken, or a trust boundary violated, with no special setup.
  Examples: a route with no permission rule that lets an external user read secrets; a secret value returned by API or logged unredacted in event/artifact; an API key stored plaintext in DB or env; a node can forge events for another node's execution or read its secrets; daemon follows a symlink outside workspace; an AI agent spawns with server credentials or reads personal node's config outside allowlist; a migration drops data; `cli-login` credential reaches the agent; relay_verified flag bypassed; sessions survive logout.
- **high**: a feature breaks or access is wrong in a common case.
  Examples: a permission role refuses something it should grant (or grants too much); a hosted-only check also runs in local mode (local must behave as before); a failing CI gate (`cargo test`, `cargo clippy`, or Playwright e2e); a new route answers 403 where project must stay hidden (404); an acceptance criterion with no working code; a race where two executions of same task both spawn; an event with wrong `fence` accepted without audit; policy revoked after snapshot frozen but not caught at dispatch (E3).
- **medium**: wrong in a rare case or costly to maintain.
  Examples: a missing edge-case test (empty input, maximum file size, duplicate envelope id); an unclear error message; a missing audit entry for sensitive action; duplicated permission check logic that will drift; redaction regex missing a base64 variant; docs not updated to reflect schema change; boundary condition off-by-one in limit check.
- **low**: no behaviour impact.
  Examples: naming; comment density; small refactor; linter misses a style issue; test could be simpler.

When unsure between two levels, take the higher one if data, secrets, boundaries, or access are involved.

## Finding format

One finding per problem, in this order:

1. **file:line** – the line where the fix goes.
2. **Problem** – what the code does wrong, one sentence.
3. **Scenario** – the failure or attack, with the user role (admin, maintainer, operator, viewer, external, personal node owner, shared node daemon) and the steps.
4. **Fix** – the smallest change that closes it.
5. **Owner** – one of: `backend-engineer` (crates/), `frontend-engineer` (apps/web, packages/ui), `devops-engineer` (Dockerfile, .github/workflows, deploy, .env, scripts), `qa-engineer` (test files only), from the table in `.claude/README.md`. A test-only fix belongs to `qa-engineer`.

Workflow schema fields: `severity`, `file`, `problem`, `fix`, `owner`. Put scenario inside `problem`.

## Checklist

- Verified by reading code or running test, not by guessing.
- Severity matches scenario, not reviewer's worry.
- No finding without a fix and an owner.
- A failing CI gate (`cargo test`, `cargo clippy`, Playwright) is a `high` owned by the engineer whose code must change.

## Pitfalls

- Inflating style issues to `high` blocks the ticket for no reason.
- Rating a missing check as `low` when data could be corrupted.
- Reporting same root cause in three files as three findings; report once with all files.
- Quoting a secret or API key value; name the place, not the value.
- Trust boundary broken "only on shared nodes" or "only without relay" is still critical – no special setup needed.
